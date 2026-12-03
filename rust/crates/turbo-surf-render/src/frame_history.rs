//! Native request provenance belongs to the committed child document.
use super::*;

#[derive(Clone)]
pub(super) struct Request {
    pub url: String,
    method: String,
    headers: std::collections::BTreeMap<String, String>,
    body: Option<Vec<u8>>,
}

impl Request {
    pub fn from_response(response: &turbo_surf_core::net::ResponseObservation) -> Self {
        // Browser headers and credentials are recomputed by the normal request
        // path. Only the form entity header belongs to the replayed payload.
        let headers = response
            .request_headers
            .iter()
            .filter(|(name, _)| {
                response.request_body.is_some() && name.eq_ignore_ascii_case("content-type")
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        Self {
            url: response.url.clone(),
            method: response.method.clone(),
            headers,
            body: response.request_body.clone(),
        }
    }

    pub fn json(&self) -> String {
        serde_json::json!({"method": self.method, "headers": self.headers,
            "body_bytes": self.body, "cache": "reload"})
        .to_string()
    }
}

pub(super) fn committed(context: v8::Local<v8::Context>, document: Option<&FrameDocument>) {
    if let Some(request) = document.and_then(|document| document.request.clone()) {
        context.set_slot(Rc::new(request));
    }
}

#[derive(Clone)]
pub(super) struct LocalDocument {
    pub location: String,
    pub units: Vec<u16>,
}

pub(super) fn retire(context: v8::Local<v8::Context>) {
    context.remove_slot::<HistorySlot>();
    context.remove_slot::<Request>();
}

const MAX_ENTRIES: usize = 32;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct History {
    entries: Vec<Rc<FrameDocument>>,
    cursor: usize,
    bytes: usize,
}
struct HistorySlot(Rc<RefCell<History>>);
struct Action {
    source: v8::Weak<v8::Context>,
    history: Rc<RefCell<History>>,
    position: usize,
    snapshot: Option<Rc<FrameDocument>>,
    direction: i32,
}
#[derive(Default)]
struct Actions(Rc<RefCell<std::collections::BTreeMap<u64, Action>>>);
static NEXT_ACTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub(super) struct Receipt {
    key: u64,
    actions: std::rc::Weak<RefCell<std::collections::BTreeMap<u64, Action>>>,
}
impl Drop for Receipt {
    fn drop(&mut self) {
        if let Some(actions) = self.actions.upgrade() {
            actions.borrow_mut().remove(&self.key);
        }
    }
}

fn document_bytes(document: &FrameDocument) -> usize {
    document
        .history_state
        .as_ref()
        .map_or(0, |state| state.size_bytes())
        + document.html.len()
        + document
            .local
            .as_ref()
            .map_or(0, |local| local.units.len() * 2 + local.location.len())
        + document.url.len()
        + document
            .headers
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum::<usize>()
        + document
            .request
            .as_ref()
            .and_then(|request| request.body.as_ref())
            .map_or(0, Vec::len)
}

impl History {
    fn commit(&mut self, document: FrameDocument, replace: Option<usize>) {
        let size = document_bytes(&document);
        if size > MAX_BYTES {
            self.entries.clear();
            self.cursor = 0;
            self.bytes = 0;
            return;
        }
        if let Some(position) = replace {
            self.bytes -= document_bytes(&self.entries[position]);
            self.entries[position] = Rc::new(document);
            self.cursor = position;
        } else {
            self.entries.truncate(self.cursor.saturating_add(1));
            self.bytes = self.entries.iter().map(|entry| document_bytes(entry)).sum();
            self.entries.push(Rc::new(document));
            self.cursor = self.entries.len() - 1;
        }
        self.bytes += size;
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let removed = if self.cursor > 0 {
                self.cursor -= 1;
                self.entries.remove(0)
            } else {
                self.entries.pop().unwrap()
            };
            self.bytes -= document_bytes(&removed);
        }
    }
}

pub(super) struct Commit {
    history: Rc<RefCell<History>>,
    position: Option<usize>,
    pub direction: i32,
    pub state: Option<Rc<crate::crypto_clone::CloneSnapshot>>,
}

pub(super) fn prepare_commit(
    scope: &mut v8::PinScope,
    previous: v8::Local<v8::Context>,
    action: Option<u64>,
) -> Result<Commit, JsErrorBox> {
    if let Some(action) = action {
        let actions = JsRuntime::op_state_from(scope)
            .borrow()
            .try_borrow::<Actions>()
            .map(|actions| actions.0.clone())
            .ok_or_else(|| JsErrorBox::generic("Frame history action expired"))?;
        let action = actions
            .borrow_mut()
            .remove(&action)
            .ok_or_else(|| JsErrorBox::generic("Frame history action expired"))?;
        if action.source.to_local(scope) != Some(previous) {
            return Err(JsErrorBox::generic("Frame history source document changed"));
        }
        let state = action.history.borrow().entries[action.position]
            .history_state
            .clone();
        return Ok(Commit {
            state,
            history: action.history,
            position: Some(action.position),
            direction: action.direction,
        });
    }
    Ok(Commit {
        history: previous
            .get_slot::<HistorySlot>()
            .map(|slot| slot.0.clone())
            .unwrap_or_default(),
        position: None,
        direction: 0,
        state: None,
    })
}

pub(super) fn finish_commit(
    context: v8::Local<v8::Context>,
    commit: Commit,
    document: Option<&FrameDocument>,
) {
    if let Some(document) = document {
        let mut document = document.clone();
        document.history_action = None;
        commit
            .history
            .borrow_mut()
            .commit(document, commit.position);
        context.set_slot(Rc::new(HistorySlot(commit.history)));
    }
}

pub(super) struct Navigation {
    pub url: String,
    pub request: String,
    pub response: Option<String>,
    pub receipt: Receipt,
}

pub(super) fn navigate(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    delta: i32,
) -> Result<Navigation, String> {
    let history = context
        .get_slot::<HistorySlot>()
        .ok_or("Frame has no retained response history")?
        .0
        .clone();
    let retained = history.borrow();
    let position = retained
        .cursor
        .checked_add_signed(delta as isize)
        .filter(|position| *position < retained.entries.len())
        .ok_or("Frame history has no entry in that direction")?;
    let document = retained.entries[position].clone();
    drop(retained);
    let state = JsRuntime::op_state_from(scope);
    let actions = {
        let mut state = state.borrow_mut();
        if !state.has::<Actions>() {
            state.put(Actions::default());
        }
        state.borrow::<Actions>().0.clone()
    };
    if actions.borrow().len() >= 32 {
        return Err("At most 32 frame history actions may be pending".into());
    }
    let key = NEXT_ACTION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    actions.borrow_mut().insert(
        key,
        Action {
            source: v8::Weak::new(scope, context),
            history,
            position,
            snapshot: (delta != 0 || document.request.is_none()).then(|| document.clone()),
            direction: delta,
        },
    );
    let receipt = Receipt {
        key,
        actions: Rc::downgrade(&actions),
    };
    if let (0, Some(request)) = (delta, document.request.as_ref()) {
        let request = request_for_entry(scope, context, request)?;
        let mut init: serde_json::Value = serde_json::from_str(&request.json()).unwrap();
        init["frame_history_action"] = key.into();
        return Ok(Navigation {
            url: request.url.clone(),
            request: init.to_string(),
            response: None,
            receipt,
        });
    }
    let response = serde_json::json!({"status":document.response_metadata.status,"body":"","frame_history_action":key,"final_url":document.url}).to_string();
    Ok(Navigation {
        url: document.url.clone(),
        request: "{}".into(),
        response: Some(response),
        receipt,
    })
}

pub(super) fn restore(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    key: u64,
) -> Result<FrameDocument, JsErrorBox> {
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    let actions = state
        .try_borrow::<Actions>()
        .ok_or_else(|| JsErrorBox::generic("Frame history action expired"))?
        .0
        .borrow();
    let action = actions
        .get(&key)
        .ok_or_else(|| JsErrorBox::generic("Frame history action expired"))?;
    if action.source.to_local(scope) != Some(context) {
        return Err(JsErrorBox::generic("Frame history source document changed"));
    }
    let mut document = action
        .snapshot
        .as_ref()
        .ok_or_else(|| JsErrorBox::generic("Frame history has no restore response"))?
        .as_ref()
        .clone();
    document.history_action = Some(key);
    drop(actions);
    drop(state);
    admit_cached_response(scope, context, &document)?;
    Ok(document)
}

fn admit_cached_response(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    document: &FrameDocument,
) -> Result<(), JsErrorBox> {
    // Local documents keep the normal inherited-source admission path. A
    // retained network response must not bypass a newly tightened parent CSP.
    if document.local.is_some() {
        return Ok(());
    }
    let parent = context
        .get_slot::<FrameParent>()
        .and_then(|parent| parent.0.to_local(scope))
        .ok_or_else(|| JsErrorBox::generic("Frame history parent has retired"))?;
    let allowed = parent.get_slot::<CspHandle>().is_none_or(|handle| {
        handle
            .policy
            .borrow()
            .active
            .allows_request("frame-src", &document.url, "", false)
    });
    if !allowed {
        return Err(JsErrorBox::generic(
            "Cached frame history response blocked by parent frame-src policy",
        ));
    }
    Ok(())
}

pub(super) fn reload_fallback(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
) -> Result<Option<(String, String)>, String> {
    if context
        .get_slot::<HistorySlot>()
        .is_some_and(|history| !history.0.borrow().entries.is_empty())
    {
        return Ok(None);
    }
    if let Some(request) = context.get_slot::<Request>() {
        let request = request_for_entry(scope, context, &request)?;
        return Ok(Some((request.url.clone(), request.json())));
    }
    Ok(context
        .get_slot::<FrameDocumentLocation>()
        .filter(|location| location.0 == "about:blank")
        .map(|location| (location.0.clone(), "{}".into())))
}

pub(super) fn capture_local(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    truncate: bool,
) -> Result<(), JsErrorBox> {
    let Some(history) = context.get_slot::<HistorySlot>() else {
        return Ok(());
    };
    if history.0.borrow().entries.is_empty() {
        return Ok(());
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let callback = host_capability(scope, context, "historyExportLocal")
        .ok_or_else(|| JsErrorBox::generic("Native frame history export unavailable"))?;
    let receiver = v8::undefined(scope);
    let truncate = v8::Boolean::new(scope, truncate);
    let value = callback
        .call(scope, receiver.into(), &[truncate.into()])
        .ok_or_else(|| JsErrorBox::generic("Native frame history export failed"))?;
    let snapshot = Rc::new(crate::crypto_clone::serialize_history_state(
        scope,
        value,
        MAX_BYTES,
        "Frame history: ",
    )?);
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("Frame retired while exporting history"));
    }
    let mut history = history.0.borrow_mut();
    let cursor = history.cursor;
    let old = history.entries[cursor]
        .history_state
        .as_ref()
        .map_or(0, |state| state.size_bytes());
    let bytes = history.bytes - old + snapshot.size_bytes();
    if bytes > MAX_BYTES {
        return Err(JsErrorBox::generic(
            "Frame history state exceeds retention bound",
        ));
    }
    Rc::make_mut(&mut history.entries[cursor]).history_state = Some(snapshot);
    history.bytes = bytes;
    Ok(())
}

pub(super) fn import_local(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    snapshot: Option<&crate::crypto_clone::CloneSnapshot>,
    direction: i32,
) -> Result<(), JsErrorBox> {
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let value = crate::crypto_clone::deserialize(scope, snapshot)?;
    let callback = host_capability(scope, context, "historyImportLocal")
        .ok_or_else(|| JsErrorBox::generic("Native frame history import unavailable"))?;
    let receiver = v8::undefined(scope);
    let direction = v8::Integer::new(scope, direction);
    if !callback
        .call(scope, receiver.into(), &[value, direction.into()])
        .is_some_and(|result| result.is_true())
    {
        return Err(JsErrorBox::generic("Native frame history import failed"));
    }
    Ok(())
}

pub(super) struct Prepared {
    pub document: Option<FrameDocument>,
    pub state: Option<Rc<crate::crypto_clone::CloneSnapshot>>,
    pub commit: Commit,
    pub units: Vec<u16>,
}

pub(super) fn prepare(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    metadata: &mut serde_json::Value,
    response_id: u32,
    supplied_units: Vec<u16>,
) -> Result<Prepared, JsErrorBox> {
    let document = if let Some(action) = metadata
        .get("frame_history_action")
        .and_then(serde_json::Value::as_u64)
    {
        Some(restore(scope, context, action)?)
    } else if response_id != 0 {
        Some(
            JsRuntime::op_state_from(scope)
                .borrow_mut()
                .borrow_mut::<FrameContexts>()
                .documents
                .remove(&response_id)
                .ok_or_else(|| JsErrorBox::generic("frame response unavailable"))?,
        )
    } else {
        None
    };
    capture_local(
        scope,
        context,
        document
            .as_ref()
            .is_none_or(|document| document.history_action.is_none()),
    )?;
    let history_commit = prepare_commit(
        scope,
        context,
        document
            .as_ref()
            .and_then(|document| document.history_action),
    )?;
    let document = document.map(|mut document| {
        if history_commit.state.is_some() {
            document.history_state = history_commit.state.clone();
        }
        document
    });
    let state = document
        .as_ref()
        .and_then(|document| document.history_state.clone());
    let (document, units) = split_local(document, metadata, supplied_units);
    Ok(Prepared {
        document,
        state,
        commit: history_commit,
        units,
    })
}

fn split_local(
    mut document: Option<FrameDocument>,
    metadata: &mut serde_json::Value,
    units: Vec<u16>,
) -> (Option<FrameDocument>, Vec<u16>) {
    if let Some(local) = document.as_mut().and_then(|document| document.local.take()) {
        metadata["location"] = local.location.into();
        return (None, local.units);
    }
    (document, units)
}

pub(super) struct Installed<'s, 'a> {
    pub context: v8::Local<'s, v8::Context>,
    pub commit: Commit,
    pub document: Option<&'a FrameDocument>,
    pub state: Option<Rc<crate::crypto_clone::CloneSnapshot>>,
    pub metadata: &'a serde_json::Value,
    pub units: Vec<u16>,
    pub response_metadata: crate::DocumentResponseMetadata,
    pub url: String,
}

pub(super) fn finish(installed: Installed<'_, '_>) {
    let local = FrameDocument {
        history_state: installed.state,
        local: Some(LocalDocument {
            location: installed
                .metadata
                .get("location")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("about:blank")
                .to_owned(),
            units: installed.units,
        }),
        history_action: None,
        request: None,
        response_metadata: installed.response_metadata,
        partition: None,
        url: installed.url,
        html: String::new(),
        headers: Vec::new(),
    };
    let document = installed.document.unwrap_or(&local);
    committed(installed.context, Some(document));
    finish_commit(installed.context, installed.commit, Some(document));
}

pub(super) fn finish_result<'s>(
    result: Result<v8::Local<'s, v8::Object>, JsErrorBox>,
    installed: Installed<'s, '_>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let window = result?;
    finish(installed);
    Ok(window)
}

fn request_for_entry(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    original: &Request,
) -> Result<Request, String> {
    let scope = &mut v8::ContextScope::new(scope, context);
    let callback = host_capability(scope, context, "historyReloadRequest")
        .ok_or("Native frame reload entry unavailable")?;
    let receiver = v8::undefined(scope);
    let value = callback
        .call(scope, receiver.into(), &[])
        .ok_or("Native frame reload entry lookup failed")?;
    let encoded = v8::json::stringify(scope, value)
        .ok_or("Native frame reload entry encoding failed")?
        .to_rust_string_lossy(scope);
    let entry: serde_json::Value =
        serde_json::from_str(&encoded).map_err(|error| error.to_string())?;
    let url = entry["url"]
        .as_str()
        .ok_or("Native frame reload entry has no URL")?
        .to_owned();
    if entry["get"] == true {
        return Ok(Request {
            url,
            method: "GET".into(),
            headers: Default::default(),
            body: None,
        });
    }
    let mut request = original.clone();
    request.url = url;
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> FrameDocument {
        FrameDocument {
            history_action: None,
            history_state: None,
            local: None,
            request: None,
            response_metadata: crate::DocumentResponseMetadata {
                status: 200,
                referrer: String::new(),
            },
            partition: None,
            url: format!("https://example.test/{text}"),
            html: text.into(),
            headers: Vec::new(),
        }
    }

    #[test]
    fn history_replaces_current_response_without_erasing_forward_entries() {
        let mut history = History::default();
        history.commit(document("one"), None);
        history.commit(document("two"), None);
        history.commit(document("three"), None);
        history.commit(document("two-reloaded"), Some(1));
        assert_eq!(history.cursor, 1);
        assert_eq!(history.entries.len(), 3);
        assert_eq!(history.entries[1].html, "two-reloaded");
        assert_eq!(history.entries[2].html, "three");
        history.commit(document("new"), None);
        assert_eq!(
            history
                .entries
                .iter()
                .map(|entry| entry.html.as_str())
                .collect::<Vec<_>>(),
            ["one", "two-reloaded", "new"]
        );
        assert_eq!(history.cursor, 2);
        assert_eq!(
            history.bytes,
            history
                .entries
                .iter()
                .map(|entry| document_bytes(entry))
                .sum::<usize>()
        );
    }

    #[test]
    fn history_bounds_drop_old_responses_and_keep_the_current_entry() {
        let mut history = History::default();
        for index in 0..MAX_ENTRIES + 3 {
            history.commit(document(&index.to_string()), None);
        }
        assert_eq!(history.entries.len(), MAX_ENTRIES);
        assert_eq!(history.entries[0].html, "3");
        assert_eq!(history.cursor, MAX_ENTRIES - 1);
        let mut large = document("large");
        large.html = "x".repeat(MAX_BYTES - 64);
        history.commit(large, Some(0));
        assert_eq!(history.cursor, 0);
        assert!(history.bytes <= MAX_BYTES);
        assert!(history.entries[0].html.starts_with('x'));
        let mut oversized = document("oversized");
        oversized.html = "x".repeat(MAX_BYTES);
        history.commit(oversized, None);
        assert!(history.entries.is_empty());
        assert_eq!((history.cursor, history.bytes), (0, 0));
        history.commit(document("recovered"), None);
        assert_eq!(history.entries[0].html, "recovered");
    }
}

#[cfg(test)]
#[path = "frame_history_contract_tests.rs"]
mod contract_tests;

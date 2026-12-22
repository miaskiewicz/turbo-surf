//! Native frame ownership matching; no guest Window getters or DOM mutation.
use super::*;
use turbo_dom_browser_env::host_internals as host;

#[derive(Clone, Debug)]
pub enum FrameLookup {
    Selector(String),
    Handle(u32),
    Name(String),
    Url(String),
}

fn check(
    deadline: std::time::Instant,
    canceled: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    if canceled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Frame resolution canceled".into());
    }
    if std::time::Instant::now() >= deadline {
        return Err("Frame resolution timed out".into());
    }
    Ok(())
}
fn validate(query: &FrameLookup) -> Result<(), String> {
    let text = match query {
        FrameLookup::Handle(id) => {
            return if *id == 0 {
                Err("Invalid frame element handle".into())
            } else {
                Ok(())
            }
        }
        FrameLookup::Selector(text) | FrameLookup::Name(text) | FrameLookup::Url(text) => text,
    };
    if text.is_empty() || text.len() > 8192 {
        return Err("Frame query must contain 1 to 8192 bytes".into());
    }
    Ok(())
}
fn handle_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    id: u32,
) -> Result<v8::Local<'s, v8::Object>, String> {
    let namespace =
        crate::browser_env::engine_namespace(scope).ok_or("Frame namespace unavailable")?;
    let key = v8::String::new(scope, "remoteHandleGet").ok_or("Frame name allocation failed")?;
    let function = namespace
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or("Frame handle service unavailable")?;
    let id = v8::Integer::new_from_unsigned(scope, id);
    let owner = context.global(scope);
    function
        .call(scope, namespace.into(), &[id.into(), owner.into()])
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
        .ok_or("Frame element handle is foreign, stale or unavailable".into())
}
fn selected_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    query: &FrameLookup,
) -> Result<Option<(u64, u32)>, String> {
    let document = context
        .get_slot::<ActiveDocument>()
        .and_then(|document| document.0.to_local(scope))
        .ok_or("Frame parent document unavailable")?;
    let document_id = host::document_id_of(scope, document);
    let _document = host::enter_document_of(scope, document);
    let raw = match query {
        FrameLookup::Selector(selector) => host::with_tree(|tree| {
            if tree.node_count() > 65536 {
                return Err("Frame selector exceeds65536native DOM nodes".into());
            }
            let found = tree
                .query_selector_all_checked(selector)
                .map_err(|error| format!("Invalid frame selector: {error}"))?;
            let rows = found.iter().copied().take(2).collect::<Vec<_>>();
            if rows.len() != 1 {
                return Err("Frame selector must match exactly one element".to_string());
            }
            let node = rows[0];
            if !tree
                .tag_name(node)
                .is_some_and(|name| name.eq_ignore_ascii_case("iframe"))
            {
                return Err("Frame selector did not match an iframe".into());
            }
            Ok(node.raw())
        })
        .ok_or("Frame parent document retired")??,
        FrameLookup::Handle(id) => {
            let node = handle_node(scope, context, *id)?;
            if host::document_id_of(scope, node) != document_id {
                return Err("Frame element belongs to another document".into());
            }
            host::handle_of(scope, node)
                .ok_or("Frame element is unavailable")?
                .raw()
        }
        _ => return Ok(None),
    };
    Ok(Some((document_id, raw)))
}
fn matches_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    document: &input_documents::DocumentHandle,
    query: &FrameLookup,
    node: Option<(u64, u32)>,
) -> bool {
    let Some(frame) = context
        .get_slot::<FrameHost>()
        .and_then(|host| host.0.to_local(scope))
    else {
        return false;
    };
    match query {
        FrameLookup::Name(name) => {
            crate::browser_env::node_attribute(scope, frame, "name").as_deref() == Some(name)
        }
        FrameLookup::Url(url) => document.url() == Some(url),
        _ => node.is_some_and(|(owner, raw)| {
            host::document_id_of(scope, frame) == owner
                && host::handle_of(scope, frame).is_some_and(|handle| handle.raw() == raw)
        }),
    }
}
impl PageSession {
    /// This operation bounds context enumeration before cloning or describing it.
    pub fn check_frame_resolution_capacity(&self) -> Result<(), String> {
        if self
            .rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .len()
            > 1024
        {
            return Err("Frame resolution exceeds1024host contexts".into());
        }
        Ok(())
    }
    /// Name/URL match within one Page; selector/handle match an authenticated parent document.
    pub fn resolve_frame_document(
        &mut self,
        parent: &input_documents::DocumentHandle,
        query: &FrameLookup,
        deadline: std::time::Instant,
    ) -> Result<input_documents::DocumentHandle, String> {
        validate(query)?;
        self.check_frame_resolution_capacity()?;
        let canceled = input_runs::command_cancel_flag(&self.rt.op_state().borrow());
        check(deadline, &canceled)?;
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, parent)?;
        let node = {
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, selected);
            let scope = &mut v8::ContextScope::new(scope, context);
            v8::tc_scope!(let scope,scope);
            selected_node(scope, context, query)?
        };
        let documents = self.documents(parent.page_id())?;
        let mut matched = None;
        for document in documents
            .into_iter()
            .filter(|document| !document.is_main_frame())
        {
            check(deadline, &canceled)?;
            let selected = input_documents::resolve(&mut self.rt, &document)?;
            let found = {
                deno_core::scope!(scope, self.rt);
                let context = v8::Local::new(scope, selected);
                matches_frame(scope, context, &document, query, node)
            };
            if found {
                if matched.is_some() {
                    return Err("Frame query is ambiguous".into());
                }
                matched = Some(document);
            }
        }
        check(deadline, &canceled)?;
        matched.ok_or("No current owned frame matches the query".into())
    }
}

#[cfg(test)]
#[path = "frame_resolution_tests.rs"]
mod tests;

//! Host document scopes collected during one outward tool call.
use crate::{output_policy::Origin, Session};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(crate) struct Sources(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    epoch: u64,
    exhausted: bool,
    origins: BTreeSet<String>,
    incomplete: bool,
}
impl Sources {
    pub(crate) fn clear(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.origins.clear();
            state.incomplete = false;
            match state.epoch.checked_add(1) {
                Some(epoch) if !state.exhausted => state.epoch = epoch,
                _ => {
                    state.exhausted = true;
                    state.incomplete = true;
                }
            }
        }
    }
    pub(crate) fn epoch(&self) -> Option<u64> {
        self.0
            .lock()
            .ok()
            .and_then(|state| (!state.exhausted).then_some(state.epoch))
    }
    pub(crate) fn note(&self, epoch: Option<u64>, origin: Option<&str>) {
        if let Ok(mut state) = self.0.lock() {
            if state.exhausted || epoch != Some(state.epoch) {
                return;
            }
            match origin {
                Some(origin) if origin.len() <= 1024 => {
                    if state.origins.contains(origin) || state.origins.len() < 8 {
                        state.origins.insert(origin.into());
                    } else {
                        state.incomplete = true;
                    }
                }
                _ => state.incomplete = true,
            }
        }
    }
    fn origin(&self) -> Origin {
        let Ok(state) = self.0.lock() else {
            return unknown("Native source collection unavailable");
        };
        if state.incomplete {
            return unknown("Native source set includes opaque or unavailable origins");
        }
        match state.origins.len() {
            0 => unknown("No authenticated document source was observed"),
            1 => Origin::Known(state.origins.first().unwrap().clone()),
            _ => Origin::Multiple(state.origins.iter().cloned().collect()),
        }
    }
}
fn unknown(reason: &str) -> Origin {
    Origin::Unavailable(reason.into())
}
fn selected<'a>(session: &'a Session, args: &serde_json::Value) -> Option<&'a Session> {
    match args.get("session_name") {
        None => Some(session),
        Some(value) => session.named_sessions.get(value.as_str()?),
    }
}
pub(crate) fn begin(session: &Session, args: &serde_json::Value) {
    if let Some(actor) = selected(session, args).and_then(|session| session.live.as_ref()) {
        actor.sources.clear();
    }
}
// This allowlist controls attribution only. Every tool, including unknown future
// tools and errors, still passes the same boundary and byte-limit formatter.
fn document_output(name: &str) -> bool {
    [
        "text",
        "html",
        "latest_dom",
        "markdown",
        "links",
        "interactive_elements",
        "snapshot",
        "snapshot_shape",
        "snapshot_hints",
        "aria_snapshot",
        "accessibility_tree",
        "query",
        "get_by",
        "find_text",
        "extract",
        "extract_links",
        "get_attribute",
        "text_content",
        "inner_html",
        "input_value",
        "count",
        "aria_role",
        "accessible_name",
        "accessible_description",
        "is_visible",
        "is_checked",
        "is_enabled",
        "is_editable",
        "is_empty",
        "is_focused",
        "hydration_state",
        "detect",
        "detect_js",
        "element_inspect",
        "scan_affordances",
        "element_handlers",
        "storage_get",
        "storage_set",
        "storage_clear",
        "storage_export",
        "storage_import",
        "indexeddb_get",
        "indexeddb_set",
        "indexeddb_clear",
        "eval_js",
        "evaluate",
        "screenshot",
        "set_of_mark_screenshot",
    ]
    .contains(&name)
}
pub(crate) fn finish(session: &Session, name: &str, args: &serde_json::Value) -> Origin {
    if !document_output(name) {
        return unknown("Output may contain multiple or historical page sources");
    }
    let Some(session) = selected(session, args) else {
        return unknown("Selected session is unavailable");
    };
    if (name == "screenshot" && args.get("snapshot").is_some())
        || (name == "latest_dom" && session.live.is_none())
    {
        return unknown("Historical output has no authenticated source-origin record");
    }
    if let Some(actor) = &session.live {
        return actor.sources.origin();
    }
    if session.tree.is_none() || args.get("frame").is_some() || args.get("target").is_some() {
        return unknown("No authenticated static document source");
    }
    match url::Url::parse(&session.url).map(|url| url.origin().ascii_serialization()) {
        Ok(origin) if origin != "null" => Origin::Known(origin),
        _ => unknown("Static document origin is opaque or unavailable"),
    }
}

#[cfg(test)]
#[path = "output_sources_tests.rs"]
mod tests;

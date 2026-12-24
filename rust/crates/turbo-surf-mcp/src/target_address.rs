//! Session-owned aliases and fail-closed physical frame selection.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
#[derive(Clone, Default)]
pub(crate) struct AddressState(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    labels: BTreeMap<String, String>,
    frame: Option<Selection>,
}
#[derive(Clone)]
struct Selection {
    target: String,
    frame: String,
    generation: u64,
}
impl AddressState {
    fn state(&self) -> Result<MutexGuard<'_, State>, String> {
        self.0
            .lock()
            .map_err(|_| "Target address state unavailable".into())
    }
    pub(crate) fn validate_label(&self, args: &Value) -> Result<Option<String>, String> {
        let Some(label) = args.get("label") else {
            return Ok(None);
        };
        let label = label.as_str().ok_or("label must be a string")?;
        if label.trim().is_empty()
            || label.len() > 128
            || label.starts_with("page-")
            || label.starts_with("frame-")
        {
            return Err(
                "label must contain1..128bytes and not use a reserved target namespace".into(),
            );
        }
        let state = self.state()?;
        if state.labels.len() >= 64 || state.labels.contains_key(label) {
            return Err("Target label is already reserved or label limit64 reached".into());
        }
        Ok(Some(label.into()))
    }
    pub(crate) fn attach(&self, label: Option<&str>, target: &str) -> Result<(), String> {
        let Some(label) = label else { return Ok(()) };
        let validated = self
            .validate_label(&json!({"label":label}))?
            .ok_or("Missing label")?;
        let mut state = self.state()?;
        if state.labels.contains_key(&validated) || state.labels.len() >= 64 {
            return Err("Target label is already reserved".into());
        }
        state.labels.insert(validated, target.into());
        Ok(())
    }
    pub(crate) fn resolve_id(&self, id: &str) -> Result<String, String> {
        if id.is_empty() || id.len() > 1024 {
            return Err("Target identity must contain1..1024bytes".into());
        }
        Ok(self
            .state()?
            .labels
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.into()))
    }
    pub(crate) fn clear(&self) -> Result<(), String> {
        *self.state()? = State::default();
        Ok(())
    }
    pub(crate) fn clear_frame(&self) -> Result<(), String> {
        self.state()?.frame = None;
        Ok(())
    }
    /// A closed label remains bound to its old ID and cannot silently select a replacement.
    pub(crate) fn retire(&self, target: &str) -> Result<(), String> {
        let mut state = self.state()?;
        if state
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
        {
            state.frame = None;
        }
        Ok(())
    }
    pub(crate) fn decorate(&self, value: &mut Value) -> Result<(), String> {
        let state = self.state()?;
        if let Some(targets) = value.get_mut("targets").and_then(Value::as_array_mut) {
            for target in targets {
                let labels = state
                    .labels
                    .iter()
                    .filter(|(_, id)| Some(id.as_str()) == target["id"].as_str())
                    .map(|(label, _)| label.clone())
                    .collect::<Vec<_>>();
                target["labels"] = json!(labels);
            }
        }
        Ok(())
    }
    fn select(&self, result: &Value, main: bool) -> Result<(), String> {
        let target = result["target"]
            .as_str()
            .ok_or("Frame selection omitted Page ID")?
            .to_owned();
        let frame = result["frame"]
            .as_str()
            .ok_or("Frame selection omitted frame ID")?
            .to_owned();
        let generation = result["document_generation"]
            .as_u64()
            .ok_or("Frame selection omitted document generation")?;
        self.state()?.frame = if main {
            None
        } else {
            Some(Selection {
                target,
                frame,
                generation,
            })
        };
        Ok(())
    }
}

fn document_tool(name: &str) -> bool {
    const TOOLS: &[&str] = &[
        "goto",
        "reload",
        "go_back",
        "go_forward",
        "eval_js",
        "evaluate",
        "inject_js",
        "render",
        "html",
        "text",
        "markdown",
        "links",
        "interactive_elements",
        "accessibility_tree",
        "aria_snapshot",
        "hydration_state",
        "detect",
        "detect_js",
        "query",
        "get_by",
        "find_text",
        "extract",
        "extract_contract",
        "extract_links",
        "snapshot",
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
        "list_scripts",
        "screenshot",
        "latest_dom",
        "click",
        "click_selector",
        "fill",
        "fill_selector",
        "fill_many",
        "check",
        "uncheck",
        "select_option",
        "submit",
        "keyboard_press",
        "human_interact",
        "mouse",
        "mouse_actions",
        "drag",
        "keyboard",
        "gestures",
        "dispatch_event",
        "scroll",
        "scroll_into_view",
        "tap",
        "dblclick",
        "clipboard",
        "wait_for_function",
        "wait_for_selector",
        "wait_for_text",
        "wait_for_element_stable",
        "wait_for_url",
        "wait_for_load_state",
        "frame_map",
        "collect",
        "ad_refresh_watch",
        "scan_affordances",
        "element_handlers",
        "set_of_mark_screenshot",
        "storage_inspect",
        "get_box",
        "layer_stack",
        "get_styles",
        "element_inspect",
        "performance",
        "a11y_audit",
        "target_history",
        "network_read",
        "network_detail",
        "network_body",
        "network_state",
        "screenshot_diff",
        "form_plan",
        "form_commit",
        "workflow",
        "frame_select",
        "capture_assets",
        "set_content",
        "continue_hydration",
    ];
    TOOLS.contains(&name) || crate::storage_tools::handles(name)
}
fn alias_field(state: &AddressState, args: &mut Value, key: &str) -> Result<(), String> {
    if let Some(value) = args.get(key) {
        args[key] = json!(state.resolve_id(
            value
                .as_str()
                .ok_or_else(|| format!("{key} must be a string"))?
        )?);
    }
    Ok(())
}
fn normalize_aliases(state: &AddressState, name: &str, result: &mut Value) -> Result<(), String> {
    alias_field(state, result, "target")?;
    if ["select_target", "close_target", "adopt_target"].contains(&name) {
        alias_field(state, result, "id")?;
    }
    if name != "wait_for_popup" {
        return Ok(());
    }
    alias_field(state, result, "opener")?;
    if let Some(exclude) = result.get_mut("exclude") {
        let ids = exclude.as_array_mut().ok_or("exclude must be an array")?;
        if ids.len() > 128 {
            return Err("exclude exceeds128targets".into());
        }
        for id in ids {
            *id = json!(state.resolve_id(id.as_str().ok_or("exclude entries must be strings")?)?);
        }
    }
    Ok(())
}
fn inherit_frame(session: &Session, name: &str, result: &mut Value) -> Result<(), String> {
    let page_query = name == "frame_select"
        && ["id", "name", "url"]
            .iter()
            .any(|key| result.get(*key).is_some());
    if page_query
        || !document_tool(name)
        || ["frame", "ref", "document_generation"]
            .iter()
            .any(|key| result.get(*key).is_some())
    {
        return Ok(());
    }
    let selected = session.live.as_ref().map(|actor| actor.selected.as_str());
    let effective = result.get("target").and_then(Value::as_str).or(selected);
    let saved = session.target_address.state()?.frame.clone();
    if let Some(frame) = saved.filter(|frame| Some(frame.target.as_str()) == effective) {
        result["target"] = json!(frame.target);
        result["frame"] = json!(frame.frame);
        result["document_generation"] = json!(frame.generation);
    }
    Ok(())
}
pub(super) fn normalize(session: &Session, name: &str, args: &Value) -> Result<Value, String> {
    let mut result = args.clone();
    if !result.is_object() {
        return Err("Tool arguments must be an object".into());
    }
    normalize_aliases(&session.target_address, name, &mut result)?;
    inherit_frame(session, name, &mut result)?;
    Ok(result)
}

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "frame_select" | "frame_main")
}
fn query(name: &str, args: &Value) -> Result<crate::retained::frame_address::Query, String> {
    use crate::retained::frame_address::Query;
    if name == "frame_main" {
        if [
            "frame",
            "document_generation",
            "selector",
            "name",
            "url",
            "ref",
            "handle",
            "id",
        ]
        .iter()
        .any(|key| args.get(key).is_some())
        {
            return Err("frame_main accepts only Page target selection".into());
        }
        return Ok(Query::Main);
    }
    let choices = ["selector", "name", "url", "handle", "id"]
        .iter()
        .filter(|key| args.get(**key).is_some())
        .copied()
        .collect::<Vec<_>>();
    if choices.len() != 1 {
        return Err("Choose exactly one frame selector, name, URL, ID or scoped ref".into());
    }
    let key = choices[0];
    if key == "id" && args.get("frame").is_some() {
        return Err("Frame id cannot be combined with a parent frame address".into());
    }
    if key == "handle" {
        return args[key]
            .as_u64()
            .filter(|id| *id > 0 && *id <= u32::MAX as u64)
            .map(|id| Query::Lookup(turbo_surf_render::FrameLookup::Handle(id as u32)))
            .ok_or("Invalid frame element handle".into());
    }
    let value = args[key]
        .as_str()
        .filter(|value| !value.is_empty() && value.len() <= 8192)
        .ok_or("Frame query must contain1..8192bytes")?
        .to_owned();
    let lookup = match key {
        "selector" => turbo_surf_render::FrameLookup::Selector(value),
        "name" => turbo_surf_render::FrameLookup::Name(value),
        "url" => turbo_surf_render::FrameLookup::Url(value),
        _ => return Ok(Query::Id(value)),
    };
    Ok(Query::Lookup(lookup))
}
pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let fields = [
        "selector",
        "name",
        "url",
        "handle",
        "id",
        "ref",
        "target",
        "frame",
        "document_generation",
        "timeout_ms",
        "session_name",
    ];
    let object = args
        .as_object()
        .ok_or("Frame arguments must be an object")?;
    for key in object.keys() {
        if !fields.contains(&key.as_str()) {
            return Err(format!("Unknown frame argument: {key}"));
        }
    }
    let command = query(name, args)?;
    let result = session
        .live_command(args, LiveCommand::ResolveFrame(command))
        .await?;
    let target = result["target"]
        .as_str()
        .ok_or("Frame selection omitted target")?
        .to_owned();
    session
        .target_address
        .select(&result, name == "frame_main")?;
    session
        .live
        .as_mut()
        .ok_or("Retained Page closed")?
        .selected = target;
    Ok(result)
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name,description,fields) in [
        ("frame_select","Select a current native frame by unique parent-document selector/ref or Page-wide exact name/URL, or opaque frame id. Selection is physical-document scoped; stale selection fails closed until frame_main or re-selection.",json!({"selector":{"type":"string","minLength":1,"maxLength":8192},"ref":{"type":"string"},"id":{"type":"string"},"name":{"type":"string","minLength":1,"maxLength":8192},"url":{"type":"string","minLength":1,"maxLength":8192},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1}})),
        ("frame_main","Return to the selected Page main frame without navigating. Explicit target may be a canonical Page ID or label. Recovers a stale frame selection.",json!({})),
    ] {
        let mut properties=json!({"session_name":{"type":"string"},"target":{"type":"string"},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}});
        properties.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties}}));
    }
}
#[cfg(test)]
#[path = "target_address_tests.rs"]
mod tests;

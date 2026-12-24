//! Native layer evidence. Output never substitutes rectangle overlap for hits.
use crate::retained::{LiveCommand, ReadCommand};
use crate::Session;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use turbo_surf_render::LayerCaptureOptions;

const ADDRESS_FIELDS: [&str; 6] = [
    "target",
    "frame",
    "document_generation",
    "session_name",
    "timeout_ms",
    "ref",
];

fn validate_address(args: &Value) -> Result<(), String> {
    for field in ["target", "frame", "session_name", "ref"] {
        if let Some(value) = args.get(field) {
            let max = if field == "session_name" { 128 } else { 1024 };
            let text = value
                .as_str()
                .ok_or_else(|| format!("{field} must be a string"))?;
            if text.is_empty() || text.len() > max {
                return Err(format!("{field} must contain 1 to {max} bytes"));
            }
        }
    }
    if args
        .get("document_generation")
        .is_some_and(|value| value.as_u64().is_none())
    {
        return Err("document_generation must be an unsigned integer".into());
    }
    if let Some(timeout) = args.get("timeout_ms") {
        if !timeout
            .as_u64()
            .is_some_and(|value| (1..=30_000).contains(&value))
        {
            return Err("timeout_ms must be between 1 and 30000".into());
        }
    }
    Ok(())
}

pub(super) fn validate(args: &Value) -> Result<LayerCaptureOptions, String> {
    let mut options = args
        .as_object()
        .ok_or("layer_stack arguments must be an object")?
        .clone();
    validate_address(args)?;
    for field in ADDRESS_FIELDS {
        options.remove(field);
    }
    let options: LayerCaptureOptions = serde_json::from_value(Value::Object(options))
        .map_err(|error| format!("Invalid layer_stack options: {error}"))?;
    options.validate()?;
    Ok(options)
}

fn remaining_args(args: &Value, deadline: Instant) -> Result<Value, String> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or("layer_stack timed out")?;
    let mut args = args.clone();
    args["timeout_ms"] = json!(remaining.as_millis().max(1) as u64);
    Ok(args)
}

async fn capture(
    session: &mut Session,
    args: &Value,
    options: LayerCaptureOptions,
    deadline: Instant,
) -> Result<Value, String> {
    let resolved = crate::resolve_tool_reference(session, args).await?;
    let target_handle = resolved
        .get("handle")
        .map(|value| {
            value
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .ok_or("Invalid native layer target handle")
        })
        .transpose()?;
    let resolved = remaining_args(&resolved, deadline)?;
    let max_bytes = options.max_bytes;
    let mut result = session
        .live_command(
            &resolved,
            LiveCommand::NativeRead(ReadCommand::LayerStack(options, target_handle)),
        )
        .await?;
    if let Some(reference) = args.get("ref") {
        attach_reference(&mut result, reference)?;
    }
    finish(result, max_bytes, deadline)
}

fn target_fragments(result: &Value) -> Result<Vec<Value>, String> {
    let source = result["target_source_id"]
        .as_str()
        .filter(|id| id.parse::<u64>().is_ok())
        .ok_or("Native layer target is missing its validated source identity")?;
    let selected = result["selected_frame_id"]
        .as_str()
        .ok_or("Native layer target has no selected frame")?;
    let frame = result["frames"]
        .as_array()
        .and_then(|frames| {
            frames
                .iter()
                .find(|frame| frame["frame_id"].as_str() == Some(selected))
        })
        .ok_or("Native layer target frame is absent")?;
    let items = frame["layers"]["items"]
        .as_array()
        .ok_or("Native layer target frame has no layer items")?;
    items
        .iter()
        .filter(|item| item["source_id"].as_str() == Some(source))
        .map(|item| {
            item["fragment_id"]
                .as_str()
                .map(|id| json!(id))
                .ok_or_else(|| "Native layer target fragment identity is invalid".to_owned())
        })
        .collect()
}

fn attach_reference(result: &mut Value, reference: &Value) -> Result<(), String> {
    let fragments = target_fragments(result)?;
    if result["target_fragment_ids"].as_array() != Some(&fragments) {
        return Err("Native layer target fragment/source join differs".into());
    }
    let expected = if fragments.is_empty() {
        "no_layout"
    } else {
        "captured"
    };
    if result["target_layout_status"] != expected {
        return Err("Native layer target layout status differs from its fragments".into());
    }
    result["target_ref"] = reference.clone();
    Ok(())
}

fn finish(result: Value, max_bytes: usize, deadline: Instant) -> Result<Value, String> {
    if result.to_string().len() > max_bytes {
        return Err("layer_stack final structured response exceeds max_bytes".into());
    }
    if Instant::now() >= deadline {
        return Err("layer_stack timed out".into());
    }
    Ok(result)
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let options = validate(args)?;
    if session.live.is_none() {
        return Err("layer_stack requires create_page native retained mode; static HTML has no native layer geometry".into());
    }
    let timeout = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(5000);
    let deadline = Instant::now() + Duration::from_millis(timeout);
    tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        capture(session, args, options, deadline),
    )
    .await
    .map_err(|_| "layer_stack timed out".to_owned())?
}

/// Keep native physical IDs while exposing the exact existing MCP selectors.
pub(crate) fn decorate_scope(
    capture: &mut Value,
    target: &str,
    prefix: &str,
) -> Result<(), String> {
    let selected = capture["selected_frame_id"]
        .as_str()
        .ok_or("Native layer capture omitted selected frame identity")?
        .to_owned();
    let frames = capture["frames"]
        .as_array_mut()
        .ok_or("Native layer capture omitted frame records")?;
    let mut selected_scope = None;
    for frame in frames {
        let token = frame["frame_id"]
            .as_str()
            .and_then(|id| id.parse::<u64>().ok())
            .ok_or("Native layer frame identity is invalid")?;
        let generation = frame["document_generation"]
            .as_str()
            .and_then(|id| id.parse::<u64>().ok())
            .ok_or("Native layer document generation is invalid")?;
        let scope = json!({"target":target,"frame":format!("frame-{prefix}{token}"),"document_generation":generation});
        if frame["frame_id"] == selected {
            selected_scope = Some(scope.clone());
        }
        frame["scope"] = scope;
    }
    capture["scope"] = selected_scope.ok_or("Native layer selected frame is absent")?;
    Ok(())
}

pub(super) fn schema() -> Value {
    json!({
        "name":"layer_stack",
        "description":"Inspect native paint order, stacking contexts and bounded content without input. Default: selected root document and its frames; use frame/document_generation for a nested frame and include_descendant_frames:false for only that document. Point evidence is point-specific; unsupported native hits are explicit, never inferred from overlap. Graph limits fail atomically rather than returning dangling links. Optional ref joins an existing scoped snapshot/locator target.",
        "inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "include_descendant_frames":{"type":"boolean","default":true},
            "detail":{"type":"string","enum":["structural","geometry","content"],"default":"geometry"},
            "max_items":{"type":"integer","minimum":1,"maximum":10000,"default":2048},
            "max_content_units":{"type":"integer","minimum":0,"maximum":65536,"default":16384},
            "max_bytes":{"type":"integer","minimum":1,"maximum":16777216,"default":4194304},
            "point":{"type":"object","additionalProperties":false,"required":["x","y"],"properties":{
                "x":{"type":"number"},"y":{"type":"number"},
                "coordinate_space":{"type":"string","enum":["frame_viewport","root_viewport","root_document"],"default":"root_viewport"}}},
            "target":{"type":"string","minLength":1,"maxLength":1024},
            "frame":{"type":"string","minLength":1,"maxLength":1024},
            "document_generation":{"type":"integer","minimum":0},
            "session_name":{"type":"string","minLength":1,"maxLength":128},
            "timeout_ms":{"type":"integer","minimum":1,"maximum":30000,"default":5000},
            "ref":{"type":"string","minLength":1,"maxLength":1024}
        }}
    })
}

#[cfg(test)]
#[path = "layer_stack_tools_tests.rs"]
mod tests;

//! First-class input admission. Raw dispatch is deliberately untrusted.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "dispatch_event" | "scroll" | "scroll_into_view" | "tap" | "dblclick"
    )
}
fn locator(args: &Value, required: bool) -> Result<Value, String> {
    match (args.get("selector"), args.get("handle")) {
        (Some(Value::String(selector)), None) if !selector.is_empty() && selector.len() <= 8192 => {
            Ok(json!(selector))
        }
        (None, Some(handle))
            if handle
                .as_u64()
                .is_some_and(|v| v > 0 && v <= u32::MAX as u64) =>
        {
            Ok(json!({"handle":handle}))
        }
        (None, None) if !required && args.get("ref").is_none() => Ok(Value::Null),
        _ => Err("Supply one nonempty selector or a resolved scoped ref".into()),
    }
}
fn coordinate(args: &Value, key: &str) -> Result<f64, String> {
    args[key]
        .as_f64()
        .filter(|v| v.is_finite() && (0.0..=10000000.0).contains(v))
        .ok_or_else(|| format!("{key} must be a finite nonnegative coordinate within 10000000"))
}
fn dispatch(args: &Value) -> Result<Value, String> {
    let kind = args["type"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 256)
        .ok_or("Event type must contain 1 to 256 bytes")?;
    let class = match args.get("event_class") {
        None => "Event",
        Some(v) => v.as_str().ok_or("event_class must be a string")?,
    };
    if ![
        "Event",
        "CustomEvent",
        "MouseEvent",
        "KeyboardEvent",
        "PointerEvent",
        "InputEvent",
        "FocusEvent",
        "WheelEvent",
        "DragEvent",
        "TouchEvent",
        "ProgressEvent",
        "UIEvent",
        "ErrorEvent",
    ]
    .contains(&class)
    {
        return Err("Unsupported event_class".into());
    }
    let init = args.get("init").cloned().unwrap_or(json!({}));
    if !init.is_object() || init.to_string().len() > 8192 {
        return Err("Event init must be an object of at most 8192 bytes".into());
    }
    if init.get("isTrusted").is_some() {
        return Err("Raw event dispatch cannot set isTrusted".into());
    }
    for flag in ["bubbles", "cancelable", "composed"] {
        if init.get(flag).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("Event {flag} must be boolean"));
        }
    }
    Ok(
        json!({"operation":"dispatch_event","locator":locator(args,true)?,"type":kind,"event_class":class,"init":init}),
    )
}
fn scroll(args: &Value) -> Result<Value, String> {
    let amount = args
        .get("px")
        .map_or(Some(600.0), Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1000000.0)
        .ok_or("px must be finite, nonnegative and at most 1000000")?;
    let direction = args
        .get("direction")
        .map_or(Some("down"), Value::as_str)
        .ok_or("direction must be a string")?;
    let (x, y) = match direction {
        "down" => (0.0, amount),
        "up" => (0.0, -amount),
        "left" => (-amount, 0.0),
        "right" => (amount, 0.0),
        _ => return Err("direction must be up/down/left/right".into()),
    };
    Ok(json!({"operation":"scroll","locator":locator(args,false)?,"x":x,"y":y}))
}
fn validate_fields(name: &str, args: &Value) -> Result<(), String> {
    let fields: &[&str] = match name {
        "dispatch_event" => &["selector", "ref", "handle", "type", "event_class", "init"],
        "scroll" => &["selector", "ref", "handle", "direction", "px"],
        "scroll_into_view" => &["selector", "ref", "handle"],
        "tap" | "dblclick" => &["x", "y"],
        _ => return Err("Unknown input tool".into()),
    };
    let object = args
        .as_object()
        .ok_or("Input arguments must be an object")?;
    let common = [
        "session_name",
        "target",
        "frame",
        "document_generation",
        "timeout_ms",
    ];
    for key in object.keys() {
        if !fields.contains(&key.as_str()) && !common.contains(&key.as_str()) {
            return Err(format!("Unknown {name} argument: {key}"));
        }
    }
    Ok(())
}
fn admitted(name: &str, args: &Value) -> Result<LiveCommand, String> {
    validate_fields(name, args)?;
    match name {
        "tap" => Ok(LiveCommand::Input(
            json!([{"touch":{"x":coordinate(args,"x")?,"y":coordinate(args,"y")?}}]),
        )),
        "dblclick" => Ok(LiveCommand::Mouse(crate::retained_mouse::single(
            &json!({"action":"click","x":coordinate(args,"x")?,"y":coordinate(args,"y")?,"click_count":2}),
        )?)),
        "dispatch_event" => Ok(LiveCommand::Input(json!([{"rawDispatch":dispatch(args)?}]))),
        "scroll" => Ok(LiveCommand::Input(json!([{"surfaceScroll":scroll(args)?}]))),
        "scroll_into_view" => Ok(LiveCommand::Input(
            json!([{"surfaceIntoView":locator(args,true)?}]),
        )),
        _ => Err("Unknown input tool".into()),
    }
}
pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let command = admitted(name, args)?;
    let snapshot = session.live_command(args, command).await?;
    session.accept_live_snapshot(&snapshot)?;
    Ok(crate::retained_tools::public_snapshot(snapshot))
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name,description,fields,required) in [
        ("dispatch_event","Dispatch an untrusted DOM event via captured native constructors and dispatchEvent; Cancellation follows DOM dispatch semantics. No trusted-input claim.",json!({"selector":{"type":"string","minLength":1,"maxLength":8192},"ref":{"type":"string"},"type":{"type":"string","minLength":1,"maxLength":256},"event_class":{"type":"string","default":"Event"},"init":{"type":"object"}}),json!(["type"])),
        ("scroll","Send a native wheel at the current pointer or selected element center. direction defaults down, px defaults600. Optional selector or scoped ref.",json!({"direction":{"enum":["up","down","left","right"]},"px":{"type":"number","minimum":0,"maximum":1000000},"selector":{"type":"string","minLength":1,"maxLength":8192},"ref":{"type":"string"}}),json!([])),
        ("scroll_into_view","Bring a selected node into view through native scrollIntoView, centered with instant behavior.",json!({"selector":{"type":"string","minLength":1,"maxLength":8192},"ref":{"type":"string"}}),json!([])),
        ("tap","Send one trusted native touch tap at top-level CSS pixel coordinates. No device/mobile emulation is implied.",json!({"x":{"type":"number","minimum":0,"maximum":10000000},"y":{"type":"number","minimum":0,"maximum":10000000}}),json!(["x","y"])),
        ("dblclick","Send two native down/up/click sequences followed by one trusted dblclick. Coordinates are top-level CSS pixels.",json!({"x":{"type":"number","minimum":0,"maximum":10000000},"y":{"type":"number","minimum":0,"maximum":10000000}}),json!(["x","y"])),
    ] {
        let mut properties=json!({"session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}});
        properties.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}));
    }
}
#[cfg(test)]
#[path = "input_tools_tests.rs"]
mod tests;

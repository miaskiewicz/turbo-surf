//! Live geometry and computed CSS reads over the retained document.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "get_box" | "get_styles")
}

fn locator(args: &Value) -> Result<Value, String> {
    match (args.get("selector"), args.get("handle")) {
        (Some(Value::String(selector)), None) if !selector.is_empty() => {
            Ok(json!({"selector":selector}))
        }
        (None, Some(handle))
            if handle
                .as_u64()
                .is_some_and(|id| id > 0 && id <= u32::MAX as u64) =>
        {
            Ok(json!({"handle":handle}))
        }
        _ => Err("Supply one nonempty selector or a scoped snapshot ref".into()),
    }
}

fn properties(args: &Value) -> Result<Value, String> {
    let Some(value) = args.get("properties") else {
        return Ok(Value::Null);
    };
    let values = value.as_array().ok_or("properties must be an array")?;
    if values.len() > 128 {
        return Err("properties accepts at most 128 names".into());
    }
    for value in values {
        let property = value.as_str().ok_or("CSS property names must be strings")?;
        if property.is_empty() || property.len() > 256 {
            return Err("CSS property names must contain 1 to 256 bytes".into());
        }
    }
    Ok(value.clone())
}

fn source(name: &str, args: &Value) -> Result<String, String> {
    let locator = locator(args)?;
    let properties = if name == "get_styles" {
        properties(args)?
    } else {
        Value::Null
    };
    Ok(format!(
        "return __tsNs.mcp.inspect({},{},{});",
        locator,
        json!(name),
        properties
    ))
}

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let source = source(name, args)?;
    session.live_command(args, LiveCommand::Read(source)).await
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name, description) in [
        ("get_box", "Read a live element's viewport CSS-pixel rectangle (x,y,width,height,top,right,bottom,left). Missing elements return null; layout errors reject. Requires create_page."),
        ("get_styles", "Read resolved computed CSS values. properties selects CSS property names (including custom properties); omission enumerates the computed declaration. CSS text is bounded to 65536 UTF-16 units; excess rejects. Missing elements return null. Requires create_page."),
    ] {
        let mut properties = json!({
            "session_name":{"type":"string"},"target":{"type":"string"},
            "frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},
            "timeout_ms":{"type":"integer","minimum":1,"maximum":30000},
            "selector":{"type":"string","minLength":1},"ref":{"type":"string"}
        });
        if name == "get_styles" {
            properties["properties"] = json!({"type":"array","maxItems":128,"items":{"type":"string","minLength":1,"maxLength":256}});
        }
        list.push(json!({"name":name,"description":description,"inputSchema":{
            "type":"object","properties":properties,"additionalProperties":false,
            "oneOf":[{"required":["selector"]},{"required":["ref"]}]
        }}));
    }
}

#[cfg(test)]
#[path = "element_inspect_tests.rs"]
mod tests;

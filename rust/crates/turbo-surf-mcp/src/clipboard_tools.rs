//! Per-document clipboard text; no operating-system clipboard or guest API calls.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};

pub(super) fn handles(name: &str) -> bool {
    name == "clipboard"
}
fn source(args: &Value) -> Result<String, String> {
    let object = args
        .as_object()
        .ok_or("clipboard arguments must be an object")?;
    if let Some(key) = object.keys().find(|key| {
        !matches!(
            key.as_str(),
            "action"
                | "text"
                | "session_name"
                | "target"
                | "frame"
                | "document_generation"
                | "timeout_ms"
        )
    }) {
        return Err(format!("Unknown clipboard field: {key}"));
    }
    let action = args["action"]
        .as_str()
        .ok_or("clipboard action must be get or set")?;
    match action {
        "get" if args.get("text").is_none() => Ok("return __tsNs.clipboardAccess('get');".into()),
        "set" => {
            let text = args["text"]
                .as_str()
                .ok_or("clipboard set requires string text")?;
            if text.len() > 262144 || text.encode_utf16().count() > 65536 {
                return Err("Clipboard text exceeds 65536 UTF-16 units or 256 KiB UTF-8".into());
            }
            Ok(format!(
                "return __tsNs.clipboardAccess('set',{});",
                json!(text)
            ))
        }
        _ => Err("clipboard action must be get without text, or set with string text".into()),
    }
}
pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let source = source(args)?;
    session.live_command(args, LiveCommand::Read(source)).await
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    list.push(json!({"name":"clipboard","description":"Get/set text in the selected retained document's own in-memory clipboard. Shared with navigator.clipboard; native Permissions Policy applies. No OS clipboard. Lone UTF-16 surrogates reject on host read. Requires create_page.","inputSchema":{"type":"object","additionalProperties":false,"required":["action"],"properties":{"action":{"enum":["get","set"]},"text":{"type":"string","maxLength":65536},"session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}}}}));
}
#[cfg(test)]
#[path = "clipboard_tools_tests.rs"]
mod tests;

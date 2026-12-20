//! Owned, bounded session diagnostics. Native queues are drained only by shared fanout.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};

const MAX_ROW_BYTES: usize = 16 * 1024;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "events_read" | "events_clear")
}

pub(super) fn project(event: &Value) -> Option<(String, Option<String>, Value)> {
    let kind = event.get("event").and_then(Value::as_str)?;
    if kind == "responsebody" || kind.len() > 64 {
        return None;
    }
    let mut body = event.clone();
    redact(&mut body);
    if kind == "console" {
        body["level"] = event
            .get("type")
            .or_else(|| event.get("level"))
            .cloned()
            .unwrap_or(json!("log"));
        body["args"] = event.get("ownedArgs").cloned().unwrap_or(json!([]));
        body["argsUnavailable"] = json!(event.get("ownedArgs").is_none());
        body["argsTruncated"] = json!(event["args"].as_array().is_some_and(|args| args.len() > 32));
        body.as_object_mut().unwrap().remove("ownedArgs");
    }
    if body.to_string().len() > MAX_ROW_BYTES {
        body = json!({"event":kind,"truncated":true,"reason":"diagnostic row exceeds16KiB"});
    }
    let target = event
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((kind.to_owned(), target, body))
}

pub(super) fn capture_row(session: &mut Session, event: &Value) {
    if let Some((kind, target, body)) = project(event) {
        let target = target.or_else(|| session.root_target.clone());
        session.record_event(&kind, target, Some(body));
    }
}

fn secret(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cookie" | "set-cookie" | "authorization" | "proxy-authorization"
    )
}
fn redact_headers(headers: &mut Value) {
    match headers {
        Value::Object(fields) => {
            for (name, value) in fields {
                if secret(name) {
                    *value = json!("<redacted>");
                }
            }
        }
        Value::Array(pairs) => {
            for pair in pairs {
                let Some(pair) = pair.as_array_mut() else {
                    continue;
                };
                if pair.first().and_then(Value::as_str).is_some_and(secret) {
                    if let Some(value) = pair.get_mut(1) {
                        *value = json!("<redacted>");
                    }
                }
            }
        }
        _ => {}
    }
}
fn redact_fields(event: &mut Value) {
    for field in ["headers", "requestHeaders", "responseHeaders"] {
        if let Some(headers) = event.get_mut(field) {
            redact_headers(headers);
        }
    }
    for field in ["body", "bodyBytes", "requestBody"] {
        if let Some(fields) = event.as_object_mut() {
            if fields.remove(field).is_some() {
                fields.insert(format!("{field}Dropped"), json!(true));
            }
        }
    }
}
fn redact(event: &mut Value) {
    redact_fields(event);
    for field in ["request", "response"] {
        if let Some(child) = event.get_mut(field) {
            redact_fields(child);
        }
    }
}

pub(super) async fn collect(session: &mut Session, args: &Value) -> Result<(), String> {
    if session.live.is_some() {
        session
            .live_command(args, LiveCommand::NetworkEvents)
            .await?;
    }
    Ok(())
}

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let after = match args.get("after") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .ok_or("events_read: 'after' must be a non-negative integer")?,
        ),
    };
    for field in ["target", "frame", "document_generation"] {
        if args.get(field).is_some() {
            return Err("Event reads are session-wide; do not pass a document address".into());
        }
    }
    collect(session, args).await?;
    if name == "events_clear" {
        session.events_clear();
        return Ok(json!({"ok":true}));
    }
    Ok(session.event_hub.response(after))
}

#[cfg(test)]
#[path = "event_tools_tests.rs"]
mod tests;

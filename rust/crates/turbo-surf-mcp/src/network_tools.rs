//! Bounded nondestructive request observations; bodies require an explicit read.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};
use std::collections::VecDeque;

const ROWS: usize = 256;
const BODY_LIMIT: usize = 1024 * 1024;
const BODY_TOTAL: usize = 8 * BODY_LIMIT;
const META_LIMIT: usize = 16 * 1024;

#[derive(Default)]
pub(super) struct Capture {
    rows: VecDeque<Record>,
    next: u64,
    bytes: usize,
    lost: bool,
}
struct Record {
    cursor: u64,
    native: u64,
    target: String,
    context: u64,
    metadata: Value,
    body: Option<Vec<u8>>,
    unavailable: Option<String>,
}
impl Capture {
    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.bytes = 0;
        self.lost = false;
    }
    pub(super) fn observe(&mut self, event: &Value) {
        if event["event"] == "networkoverflow" {
            self.lost = true;
            return;
        }
        if event["event"] == "responsebody" {
            self.terminal(event);
            return;
        }
        if !matches!(event["event"].as_str(), Some("request" | "response")) {
            return;
        }
        let Some(native) = event["id"].as_u64() else {
            return;
        };
        let Some(target) = event["target"].as_str() else {
            return;
        };
        let Some(context) = event
            .pointer("/context/frame/contextId")
            .and_then(Value::as_u64)
        else {
            return;
        };
        if self.rows.len() == ROWS {
            self.bytes -= self
                .rows
                .pop_front()
                .unwrap()
                .body
                .map_or(0, |body| body.len());
            self.lost = true;
        }
        self.next += 1;
        self.rows.push_back(Record {
            cursor: self.next,
            native,
            target: target.into(),
            context,
            metadata: metadata(event),
            body: None,
            unavailable: None,
        });
        if event["event"] == "response" {
            self.terminal(event);
        }
    }
    fn terminal(&mut self, event: &Value) {
        let Some(id) = event["id"].as_u64() else {
            return;
        };
        let Some(row) = self
            .rows
            .iter_mut()
            .rev()
            .find(|row| row.native == id && row.metadata["event"] == "response")
        else {
            return;
        };
        for key in ["bodyPending", "bodyIncomplete", "bodyUnavailable", "error"] {
            if let Some(value) = event.get(key) {
                row.metadata[key] = value.clone();
            }
        }
        if event["event"] == "responsebody" {
            row.metadata["bodyPending"] = false.into();
        }
        row.metadata = metadata(&row.metadata);
        if event["bodyPending"] == true {
            return;
        }
        if event["bodyUnavailable"] == true || event["status"] == 0 || row.metadata["status"] == 0 {
            if let Some(body) = row.body.take() {
                self.bytes -= body.len();
            }
            row.unavailable = Some("Native response body unavailable".into());
            return;
        }
        if row.body.is_some() {
            return;
        }
        let Some(bytes) = event.get("bodyBytes") else {
            return;
        };
        match body_bytes(bytes, BODY_TOTAL.saturating_sub(self.bytes)) {
            Ok(body) => {
                self.bytes += body.len();
                row.body = Some(body);
            }
            Err(error) => row.unavailable = Some(error),
        }
    }
    fn visible<'a>(&'a self, scope: &Value) -> impl Iterator<Item = &'a Record> {
        let target = scope["target"].as_str().unwrap_or("").to_owned();
        let context = scope["request_context_id"].as_u64();
        self.rows
            .iter()
            .filter(move |row| row.target == target && Some(row.context) == context)
    }
    fn lookup(&self, scope: &Value, id: u64) -> Result<&Record, String> {
        self.visible(scope)
            .find(|row| row.cursor == id)
            .ok_or_else(|| "Unknown or out-of-scope network record".into())
    }
    fn read(&self, scope: &Value, args: &Value) -> Result<Value, String> {
        let limit = integer(args, "limit", 100, 100)?;
        let after = integer(args, "after", 0, u64::MAX)?;
        let records: Vec<_> = self
            .visible(scope)
            .filter(|row| row.cursor > after)
            .collect();
        let output: Vec<_> = records
            .iter()
            .take(limit as usize)
            .map(|row| detail(row))
            .collect();
        let cursor = output
            .last()
            .and_then(|row| row["cursor"].as_u64())
            .unwrap_or(after);
        Ok(
            json!({"scope":scope,"records":output,"nextCursor":cursor,"more":records.len()>limit as usize,"history_lost":self.lost}),
        )
    }
}
fn body_bytes(value: &Value, budget: usize) -> Result<Vec<u8>, String> {
    let bytes = value.as_array().ok_or("Response body bytes unavailable")?;
    if bytes.len() > BODY_LIMIT || bytes.len() > budget {
        return Err("Response body exceeded retention budget".into());
    }
    bytes
        .iter()
        .map(|byte| {
            byte.as_u64()
                .and_then(|byte| u8::try_from(byte).ok())
                .ok_or_else(|| "Invalid native response body byte".into())
        })
        .collect()
}
fn sensitive(name: &str) -> bool {
    [
        "cookie",
        "set-cookie",
        "authorization",
        "proxy-authorization",
    ]
    .iter()
    .any(|key| name.eq_ignore_ascii_case(key))
}
fn redact_headers(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        for (key, value) in fields {
            if sensitive(key) {
                *value = "<redacted>".into();
            }
        }
    }
    if let Some(fields) = value.as_array_mut() {
        for field in fields {
            if field[0].as_str().is_some_and(sensitive) {
                if let Some(pair) = field.as_array_mut() {
                    if pair.len() > 1 {
                        pair[1] = "<redacted>".into();
                    }
                }
            }
        }
    }
}
fn metadata_fields(event: &Value) -> Value {
    let fields = event
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "body" | "bodyBytes" | "requestBody"));
    Value::Object(
        fields
            .map(|(key, value)| {
                let value = if key == "request" && value.is_object() {
                    metadata_fields(value)
                } else {
                    value.clone()
                };
                (key.clone(), value)
            })
            .collect(),
    )
}
fn metadata(event: &Value) -> Value {
    let mut output = metadata_fields(event);
    let fields = output.as_object_mut().unwrap();
    for key in ["headers", "requestHeaders", "responseHeaders"] {
        if let Some(headers) = fields.get_mut(key) {
            redact_headers(headers);
        }
    }
    if let Some(request) = fields.get_mut("request").and_then(Value::as_object_mut) {
        if let Some(headers) = request.get_mut("headers") {
            redact_headers(headers);
        }
    }
    if output.to_string().len() > META_LIMIT {
        return json!({"event":event["event"],"metadata_unavailable":"Metadata exceeds 16KiB budget"});
    }
    output
}
fn detail(row: &Record) -> Value {
    json!({"id":format!("network-{}",row.cursor),"cursor":row.cursor,"entry":row.metadata,"body_available":row.body.is_some(),"body_unavailable":row.unavailable})
}
fn integer(args: &Value, key: &str, default: u64, max: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|v| *v <= max)
            .ok_or_else(|| format!("{key} must be an integer from 0 to {max}")),
    }
}
fn record_id(args: &Value) -> Result<u64, String> {
    args["id"]
        .as_str()
        .and_then(|id| id.strip_prefix("network-"))
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| "id must be a network record ID".into())
}
pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "network_read" | "network_detail" | "network_body" | "network_state"
    )
}
pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    integer(args, "limit", 100, 100)?;
    integer(args, "after", 0, u64::MAX)?;
    let max = integer(args, "max_bytes", 65536, BODY_LIMIT as u64)? as usize;
    let id = if matches!(name, "network_detail" | "network_body") {
        Some(record_id(args)?)
    } else {
        None
    };
    let scope = session
        .live_command(args, LiveCommand::NetworkScope)
        .await?;
    session
        .live_command(args, LiveCommand::NetworkEvents)
        .await?;
    if name == "network_state" {
        return Ok(json!({"scope":scope,"network":scope["network"]}));
    }
    if name == "network_read" {
        return session.network_capture.read(&scope, args);
    }
    let row = session.network_capture.lookup(&scope, id.unwrap())?;
    if name == "network_detail" {
        return Ok(json!({"scope":scope,"record":detail(row)}));
    }
    let body = row.body.as_ref().ok_or_else(|| {
        row.unavailable
            .clone()
            .unwrap_or_else(|| "Response body unavailable or pending".into())
    })?;
    if body.len() > max {
        return Err(format!("Response body exceeds max_bytes ({max})"));
    }
    use base64::Engine;
    Ok(
        json!({"scope":scope,"id":args["id"],"encoding":"base64","data":base64::engine::general_purpose::STANDARD.encode(body),"bytes":body.len(),"bodyIncomplete":row.metadata["bodyIncomplete"],"error":row.metadata["error"]}),
    )
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for name in [
        "network_read",
        "network_detail",
        "network_body",
        "network_state",
    ] {
        list.push(json!({"name":name,"description":"Read bounded retained native network observations. Metadata redacts credentials and omits bodies; network_body explicitly returns bounded base64 bytes. Records are document-context scoped and reads are nondestructive. Native event capture may evict old history; no traffic interception control.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},"id":{"type":"string"},"limit":{"type":"integer","minimum":0,"maximum":100},"after":{"type":"integer","minimum":0},"max_bytes":{"type":"integer","minimum":0,"maximum":1048576}}}}));
    }
}
#[cfg(test)]
#[path = "network_tools_tests.rs"]
mod tests;

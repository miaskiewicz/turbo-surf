//! Host diagnostic reads can bypass a pending page action without entering V8.
use crate::event_hub::EventHub;
use serde_json::{json, Value};
use std::collections::BTreeMap;
#[derive(Clone)]
pub struct EventAccess {
    root: EventHub,
    named: BTreeMap<String, EventHub>,
}
impl EventAccess {
    pub fn new(root: EventHub, named: BTreeMap<String, EventHub>) -> Self {
        Self { root, named }
    }
    fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        crate::network_config::validate_tool(name, args)?;
        for field in ["target", "frame", "document_generation"] {
            if args.get(field).is_some() {
                return Err("Event reads are session-wide; do not pass a document address".into());
            }
        }
        let hub = match args.get("session_name") {
            None => &self.root,
            Some(value) => self
                .named
                .get(value.as_str().ok_or("session_name must be a string")?)
                .ok_or("unknown session")?,
        };
        let after = match args.get("after") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .ok_or("events_read: 'after' must be a non-negative integer")?,
            ),
        };
        if name == "events_clear" {
            hub.clear();
            return Ok(json!({"ok":true}));
        }
        Ok(hub.response(after))
    }
    pub fn rpc(&self, request: &Value) -> Option<Value> {
        let id = request.get("id")?;
        if request["method"] != "tools/call" {
            return None;
        }
        let name = request["params"]["name"].as_str()?;
        if !crate::event_tools::handles(name) {
            return None;
        }
        let empty = json!({});
        let args = match request["params"].get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(value @ Value::Object(_)) => value,
            Some(_) => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"tools/call: 'arguments' must be an object"}}),
                )
            }
        };
        let result = crate::output_policy::tool_result(
            self.call(name, args),
            crate::output_policy::Origin::Unavailable(
                "Busy control output may include multiple or historical origins".into(),
            ),
        );
        let result = match result {
            Ok(result) => result,
            Err(error) => return Some(crate::err(id.clone(), -32603, &error)),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

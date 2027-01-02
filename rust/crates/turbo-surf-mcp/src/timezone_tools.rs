//! Session-wide timezone control; native ICU validates the identifier.
use crate::Session;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// The owner commits configuration before replying, including a lost reply.
#[derive(Clone, Default)]
pub(crate) struct Selection(Arc<Mutex<Option<String>>>);

impl Selection {
    pub(crate) fn get(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    pub(crate) fn set(&self, timezone: Option<String>) {
        *self.0.lock().unwrap() = timezone;
    }
}

const MAX_ZONE_BYTES: usize = 256;

pub(super) fn validate(args: &Value) -> Result<Option<String>, String> {
    let object = args
        .as_object()
        .ok_or("set_timezone arguments must be an object")?;
    if let Some(field) = object
        .keys()
        .find(|field| !matches!(field.as_str(), "timezone" | "session_name"))
    {
        return Err(format!(
            "set_timezone does not accept {field}; timezone scope is the whole session isolate"
        ));
    }
    if let Some(name) = object.get("session_name") {
        let name = name.as_str().ok_or("session_name must be a string")?;
        if name.is_empty() || name.len() > 128 {
            return Err("session_name must contain 1 to 128 bytes".into());
        }
    }
    let value = object
        .get("timezone")
        .ok_or("set_timezone requires timezone (IANA identifier or null to reset)")?;
    if value.is_null() {
        return Ok(None);
    }
    let zone = value
        .as_str()
        .ok_or("timezone must be an IANA identifier string or null")?;
    if zone.is_empty() || zone.len() > MAX_ZONE_BYTES {
        return Err("Timezone identifier must contain 1 to 256 bytes".into());
    }
    if zone.contains('\0') {
        return Err("Timezone identifier must not contain NUL".into());
    }
    Ok(Some(zone.to_owned()))
}

pub(super) async fn call(session: &mut Session, args: &Value) -> Result<Value, String> {
    let zone = validate(args)?;
    session.apply_timezone(zone).await
}

pub(super) fn schema() -> Value {
    json!({
        "name":"set_timezone",
        "description":"Set the native default timezone for this session isolate, including its Window and Worker realms. Date and new Intl formatters share the setting. Pass null to restore TURBO_SURF_TZ or the host default. Existing Intl formatter instances retain their captured zone.",
        "inputSchema":{
            "type":"object",
            "properties":{
                "timezone":{"type":["string","null"],"minLength":1,"maxLength":256,"description":"Native ICU timezone identifier, for example Asia/Kolkata. Input is limited to 256 UTF-8 bytes; invalid identifiers fail without changing the current zone."},
                "session_name":{"type":"string","minLength":1,"maxLength":128}
            },
            "required":["timezone"],
            "additionalProperties":false
        }
    })
}

#[cfg(test)]
#[path = "timezone_tools_tests.rs"]
mod tests;

//! Bounded storage-tool admission; native owners perform the actual transactions.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;

pub(super) const NAMES: &[&str] = &[
    "storage_export",
    "storage_import",
    "storage_get",
    "storage_set",
    "storage_clear",
    "indexeddb_get",
    "indexeddb_set",
    "indexeddb_clear",
];
const SCALAR_UNITS: usize = 65_536;
const IMPORT_UNITS: usize = 131_072;
const ENTRIES: usize = 256;
const COMMAND_BYTES: usize = 1_048_576;
const JSON_BYTES: usize = 262_144;
const JSON_NODES: usize = 4096;
const JSON_DEPTH: usize = 32;
const SAFE_NUMBER: f64 = 9_007_199_254_740_991.0;

pub(super) fn handles(name: &str) -> bool {
    NAMES.contains(&name)
}

struct ByteLimit {
    used: usize,
    limit: usize,
}
impl Write for ByteLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let next = self.used.saturating_add(bytes.len());
        if next > self.limit {
            return Err(std::io::Error::other("storage JSON exceeds byte limit"));
        }
        self.used = next;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn bounded(value: &Value, limit: usize) -> Result<(), String> {
    serde_json::to_writer(ByteLimit { used: 0, limit }, value)
        .map_err(|_| format!("Storage JSON exceeds {limit} bytes"))
}
fn fields(name: &str) -> Result<&'static [&'static str], String> {
    match name {
        "storage_get" => Ok(&["area", "key"]),
        "storage_set" => Ok(&["area", "key", "value"]),
        "storage_clear" | "storage_export" => Ok(&["area"]),
        "storage_import" => Ok(&["area", "entries", "mode"]),
        "indexeddb_get" => Ok(&["database", "store", "key"]),
        "indexeddb_set" => Ok(&["database", "store", "key", "value"]),
        "indexeddb_clear" => Ok(&["database", "store"]),
        _ => Err("Unknown storage tool".into()),
    }
}
fn address(args: &Value) -> Result<(), String> {
    for field in ["session_name", "target", "frame"] {
        if let Some(value) = args.get(field) {
            if !value
                .as_str()
                .is_some_and(|v| !v.is_empty() && v.len() <= 128)
            {
                return Err(format!("{field} must contain 1 to 128 bytes"));
            }
        }
    }
    if args
        .get("document_generation")
        .is_some_and(|v| !v.as_u64().is_some_and(|v| v > 0))
    {
        return Err("document_generation must be a positive integer".into());
    }
    if args
        .get("timeout_ms")
        .is_some_and(|v| !v.as_u64().is_some_and(|v| (1..=30_000).contains(&v)))
    {
        return Err("timeout_ms must be between 1 and 30000".into());
    }
    Ok(())
}
fn admit(name: &str, args: &Value) -> Result<(), String> {
    let allowed = fields(name)?;
    let object = args
        .as_object()
        .ok_or("Storage arguments must be an object")?;
    bounded(args, COMMAND_BYTES)?;
    let common = [
        "session_name",
        "target",
        "frame",
        "document_generation",
        "timeout_ms",
        "max_bytes",
    ];
    if object
        .keys()
        .any(|key| !allowed.contains(&key.as_str()) && !common.contains(&key.as_str()))
    {
        return Err(format!("Unknown {name} argument"));
    }
    address(args)
}
fn max_bytes(args: &Value) -> Result<usize, String> {
    args.get("max_bytes").map_or(Ok(32768), |value| {
        value
            .as_u64()
            .filter(|value| (512..=COMMAND_BYTES as u64).contains(value))
            .map(|value| value as usize)
            .ok_or("max_bytes must be between 512 and 1048576".into())
    })
}
fn unit_array(value: &Value, limit: usize) -> Result<Vec<u16>, String> {
    let values = value
        .as_array()
        .filter(|values| values.len() <= limit)
        .ok_or_else(|| format!("UTF-16 data must contain at most {limit} units"))?;
    values
        .iter()
        .map(|value| {
            value
                .as_u64()
                .filter(|value| *value <= u16::MAX as u64)
                .map(|value| value as u16)
                .ok_or("UTF-16 units must be integers between 0 and 65535".into())
        })
        .collect()
}
fn units(value: &Value) -> Result<Vec<u16>, String> {
    if let Some(text) = value.as_str() {
        let units: Vec<_> = text.encode_utf16().take(SCALAR_UNITS + 1).collect();
        if units.len() > SCALAR_UNITS {
            return Err("Storage scalar exceeds 65536 UTF-16 units".into());
        }
        return Ok(units);
    }
    let object = value
        .as_object()
        .filter(|object| object.len() == 1 && object.contains_key("utf16"))
        .ok_or("Storage scalar must be a string or {utf16:[units]}")?;
    unit_array(&object["utf16"], SCALAR_UNITS)
}
fn required<'a>(args: &'a Value, name: &str) -> Result<&'a Value, String> {
    args.get(name)
        .ok_or_else(|| format!("Missing storage argument: {name}"))
}
fn wire_scalar(value: &Value) -> Result<Value, String> {
    Ok(json!({"units":units(value)?}))
}
fn import(args: &Value) -> Result<Value, String> {
    let entries = required(args, "entries")?
        .as_array()
        .filter(|rows| rows.len() <= ENTRIES)
        .ok_or("entries must be an array with at most 256 entries")?;
    let mut keys = BTreeSet::new();
    let mut total = 0;
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let entry = entry
            .as_object()
            .filter(|entry| {
                entry.len() == 2 && entry.contains_key("key") && entry.contains_key("value")
            })
            .ok_or("Each storage entry must contain exactly key and value")?;
        let key = units(&entry["key"])?;
        let value = units(&entry["value"])?;
        total += key.len() + value.len();
        if total > IMPORT_UNITS {
            return Err("Storage import exceeds 131072 total UTF-16 units".into());
        }
        if !keys.insert(key.clone()) {
            return Err("Storage import contains duplicate keys".into());
        }
        rows.push(json!({"key":{"units":key},"value":{"units":value}}));
    }
    Ok(json!(rows))
}
fn mode(args: &Value) -> Result<&str, String> {
    let mode = args
        .get("mode")
        .map_or(Some("merge"), Value::as_str)
        .ok_or("Storage import mode must be merge or replace")?;
    if !["merge", "replace"].contains(&mode) {
        return Err("Storage import mode must be merge or replace".into());
    }
    Ok(mode)
}
fn web(name: &str, args: &Value, command: &mut Value) -> Result<(), String> {
    let area = required(args, "area")?
        .as_str()
        .filter(|area| ["local", "session"].contains(area))
        .ok_or("Storage area must be local or session")?;
    command["area"] = json!(area);
    match name {
        "storage_get" | "storage_set" => {
            command["key"] = wire_scalar(required(args, "key")?)?;
            if name == "storage_set" {
                command["value"] = wire_scalar(required(args, "value")?)?;
            }
        }
        "storage_import" => {
            command["entries"] = import(args)?;
            command["mode"] = json!(mode(args)?);
        }
        _ => {}
    }
    Ok(())
}
fn number(value: &serde_json::Number) -> Result<(), String> {
    if !value
        .as_f64()
        .is_some_and(|value| value.is_finite() && value.abs() <= SAFE_NUMBER)
    {
        return Err(
            "IndexedDB JSON numbers must be finite and within JavaScript's safe numeric range"
                .into(),
        );
    }
    Ok(())
}
fn walk_json(value: &Value, depth: usize, count: &mut usize, key: bool) -> Result<(), String> {
    *count += 1;
    if depth > JSON_DEPTH || *count > JSON_NODES {
        return Err("IndexedDB JSON exceeds depth32 or 4096 nodes".into());
    }
    match value {
        Value::String(_) => Ok(()),
        Value::Number(value) => number(value),
        Value::Array(values) => {
            for value in values {
                walk_json(value, depth + 1, count, key)?;
            }
            Ok(())
        }
        Value::Object(values) if !key => {
            for value in values.values() {
                walk_json(value, depth + 1, count, false)?;
            }
            Ok(())
        }
        Value::Bool(_) | Value::Null if !key => Ok(()),
        _ => Err("IndexedDB key must be a string, safe finite number or array of keys".into()),
    }
}
fn json_value(value: &Value, key: bool) -> Result<Value, String> {
    bounded(value, JSON_BYTES)?;
    walk_json(value, 0, &mut 0, key)?;
    Ok(value.clone())
}
fn database(args: &Value, field: &str) -> Result<Value, String> {
    let text = required(args, field)?
        .as_str()
        .ok_or_else(|| format!("{field} must be a string"))?;
    if text.encode_utf16().count() > 1024 {
        return Err(format!("{field} exceeds 1024 UTF-16 units"));
    }
    Ok(json!(text))
}
fn idb(name: &str, args: &Value, command: &mut Value) -> Result<(), String> {
    for field in ["database", "store"] {
        command[field] = database(args, field)?;
    }
    match name {
        "indexeddb_get" => command["key"] = json_value(required(args, "key")?, true)?,
        "indexeddb_set" => {
            command["value"] = json_value(required(args, "value")?, false)?;
            if let Some(key) = args.get("key") {
                command["key"] = json_value(key, true)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Produce only a fixed native command. Address/deadline remain actor-owned.
pub(super) fn command(name: &str, args: &Value) -> Result<Value, String> {
    admit(name, args)?;
    let mut command = json!({"op":name,"max_bytes":max_bytes(args)?});
    if name.starts_with("storage_") {
        web(name, args, &mut command)?;
    } else {
        idb(name, args, &mut command)?;
    }
    bounded(&command, COMMAND_BYTES)?;
    Ok(command)
}
fn readable(value: &Value) -> Result<Value, String> {
    let object = value
        .as_object()
        .filter(|object| object.len() == 1 && object.contains_key("units"))
        .ok_or("Invalid native UTF-16 scalar")?;
    let units = unit_array(&object["units"], SCALAR_UNITS)?;
    Ok(String::from_utf16(&units).map_or_else(|_| json!({"utf16":units}), |text| json!(text)))
}
fn found(value: &Value) -> Result<bool, String> {
    value["found"]
        .as_bool()
        .ok_or("Native storage reply has no boolean found field".into())
}
fn project_get(name: &str, value: &Value, out: &mut Value) -> Result<(), String> {
    if found(value)? {
        let result = required(value, "value")?;
        out["value"] = if name == "storage_get" {
            readable(result)?
        } else {
            json_value(result, false)?
        };
    } else if value.get("value").is_some() {
        return Err("Missing storage key must omit value".into());
    }
    Ok(())
}
fn project_export(value: &Value, out: &mut Value) -> Result<(), String> {
    let entries = value["entries"]
        .as_array()
        .filter(|rows| rows.len() <= ENTRIES)
        .ok_or("Invalid native storage entries")?;
    let mut result = Vec::with_capacity(entries.len());
    for entry in entries {
        result.push(json!({"key":readable(required(entry,"key")?)?,"value":readable(required(entry,"value")?)?}));
    }
    out["entries"] = json!(result);
    Ok(())
}
/// Preserve normal Unicode as text and lone UTF-16 surrogates without replacement.
pub(super) fn project(name: &str, value: &Value, limit: usize) -> Result<Value, String> {
    fields(name)?;
    bounded(value, COMMAND_BYTES)?;
    if !value.is_object()
        || !value["origin"]
            .as_str()
            .is_some_and(|origin| !origin.is_empty() && origin.len() <= 8192)
    {
        return Err("Native storage reply lacks its origin".into());
    }
    let mut out = value.clone();
    match name {
        "storage_get" | "indexeddb_get" => project_get(name, value, &mut out)?,
        "storage_export" => project_export(value, &mut out)?,
        _ => {
            if value["committed"] != true {
                return Err("Native storage write has not committed".into());
            }
            if name.starts_with("storage_") {
                // Web writes acknowledge commit, not a second key representation.
                out.as_object_mut().unwrap().remove("key");
            } else if let Some(key) = value.get("key") {
                out["key"] = json_value(key, true)?;
            }
        }
    }
    bounded(&out, limit)?;
    Ok(out)
}
fn scalar_schema() -> Value {
    json!({"oneOf":[{"type":"string","maxLength":65536},{"type":"object","additionalProperties":false,"required":["utf16"],"properties":{"utf16":{"type":"array","maxItems":65536,"items":{"type":"integer","minimum":0,"maximum":65535}}}}]})
}
fn specification(name: &str) -> (Value, Value) {
    match name {
        "storage_import" => (
            json!({"area":{"enum":["local","session"]},"mode":{"enum":["merge","replace"],"default":"merge"},"entries":{"type":"array","maxItems":256,"items":{"type":"object","additionalProperties":false,"required":["key","value"],"properties":{"key":scalar_schema(),"value":scalar_schema()}}}}),
            json!(["area", "entries"]),
        ),
        "storage_get" => (
            json!({"area":{"enum":["local","session"]},"key":scalar_schema()}),
            json!(["area", "key"]),
        ),
        "storage_set" => (
            json!({"area":{"enum":["local","session"]},"key":scalar_schema(),"value":scalar_schema()}),
            json!(["area", "key", "value"]),
        ),
        "storage_clear" | "storage_export" => (
            json!({"area":{"enum":["local","session"]}}),
            json!(["area"]),
        ),
        "indexeddb_get" => (
            json!({"database":{"type":"string","maxLength":1024},"store":{"type":"string","maxLength":1024},"key":{}}),
            json!(["database", "store", "key"]),
        ),
        "indexeddb_set" => (
            json!({"database":{"type":"string","maxLength":1024},"store":{"type":"string","maxLength":1024},"key":{},"value":{}}),
            json!(["database", "store", "value"]),
        ),
        _ => (
            json!({"database":{"type":"string","maxLength":1024},"store":{"type":"string","maxLength":1024}}),
            json!(["database", "store"]),
        ),
    }
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for name in NAMES {
        let (extra, required) = specification(name);
        let mut properties = json!({"session_name":{"type":"string","minLength":1,"maxLength":128},"target":{"type":"string","minLength":1,"maxLength":128},"frame":{"type":"string","minLength":1,"maxLength":128},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},"max_bytes":{"type":"integer","minimum":512,"maximum":1048576,"default":32768}});
        properties
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let description = if name.starts_with("storage_") {
            "Read/write/export/import the addressed live document's own local/session storage. Text or {utf16:[units]} preserves DOMStrings. Import is atomic merge/replace, bounded256entries/131072units; scalars65536units. Requires create_page; native eligibility/quota/peer events apply."
        } else {
            "Use an existing IndexedDB database/store in the addressed live document. JSON-subset keys/values only: safe finite numbers, strings, arrays (including empty keys); values may also be objects/bool/null. Bounds depth32/nodes4096/256KiB. Writes report only actual transaction commit. No schema creation. Requires create_page."
        };
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}));
    }
}
#[cfg(test)]
#[path = "storage_tools_tests.rs"]
mod tests;

//! Bounded host commands; no caller-supplied script enters the private helper.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Units {
    pub units: Vec<u16>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub key: Units,
    pub value: Units,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Command {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub key: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Entry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    #[serde(default = "default_output")]
    pub max_bytes: usize,
}
fn default_output() -> usize {
    32768
}
fn present_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}
fn units(value: &Value) -> Result<Vec<u16>, String> {
    let value: Units = serde_json::from_value(value.clone())
        .map_err(|_| "Storage string requires {units:[u16]}")?;
    scalar(&value.units)?;
    Ok(value.units)
}
fn scalar(value: &[u16]) -> Result<(), String> {
    if value.len() > 65536 {
        return Err("Storage string exceeds 65536 UTF-16 units".into());
    }
    Ok(())
}
impl Command {
    pub(super) fn parse(source: &str) -> Result<Self, String> {
        if source.len() > 1048576 {
            return Err("Storage command exceeds 1 MiB".into());
        }
        let command: Self = serde_json::from_str(source)
            .map_err(|error| format!("Invalid storage command: {error}"))?;
        if !(512..=1048576).contains(&command.max_bytes) {
            return Err("Storage max_bytes must be 512..1048576".into());
        }
        match command.op.as_str() {
            "storage_get" | "storage_set" | "storage_clear" | "storage_export"
            | "storage_import" => command.validate_web()?,
            "indexeddb_get" | "indexeddb_set" | "indexeddb_clear" => command.validate_idb()?,
            _ => return Err("Unknown storage operation".into()),
        }
        Ok(command)
    }
    pub(super) fn web(&self) -> bool {
        self.op.starts_with("storage_")
    }
    pub(super) fn key_units(&self) -> Result<Vec<u16>, String> {
        units(self.key.as_ref().ok_or("Storage key is required")?)
    }
    pub(super) fn value_units(&self) -> Result<Vec<u16>, String> {
        units(self.value.as_ref().ok_or("Storage value is required")?)
    }
    fn validate_web(&self) -> Result<(), String> {
        if !matches!(self.area.as_deref(), Some("local" | "session")) {
            return Err("Storage area must be local or session".into());
        }
        if self.database.is_some() || self.store.is_some() {
            return Err("Web Storage does not accept database/store".into());
        }
        self.validate_web_action()?;
        let keyed = matches!(self.op.as_str(), "storage_get" | "storage_set");
        if !keyed && (self.key.is_some() || self.value.is_some()) {
            return Err("Storage operation does not accept key/value".into());
        }
        if self.op != "storage_import" && (self.entries.is_some() || self.mode.is_some()) {
            return Err("Only storage_import accepts entries/mode".into());
        }
        Ok(())
    }
    fn validate_web_action(&self) -> Result<(), String> {
        match self.op.as_str() {
            "storage_get" => {
                self.key_units()?;
                if self.value.is_some() {
                    return Err("storage_get does not accept value".into());
                }
            }
            "storage_set" => {
                self.key_units()?;
                self.value_units()?;
            }
            "storage_import" => self.validate_import()?,
            _ => {}
        }
        Ok(())
    }
    fn validate_import(&self) -> Result<(), String> {
        if !matches!(self.mode.as_deref(), None | Some("merge" | "replace")) {
            return Err("Storage mode must be merge or replace".into());
        }
        let entries = self
            .entries
            .as_ref()
            .ok_or("Storage import entries are required")?;
        if entries.len() > 256 {
            return Err("Storage import exceeds 256 entries".into());
        }
        let mut keys = std::collections::BTreeSet::new();
        let mut total = 0;
        for entry in entries {
            scalar(&entry.key.units)?;
            scalar(&entry.value.units)?;
            if !keys.insert(&entry.key.units) {
                return Err("Storage import has duplicate keys".into());
            }
            total += entry.key.units.len() + entry.value.units.len();
        }
        if total > 131072 {
            return Err("Storage import exceeds 131072 UTF-16 units".into());
        }
        Ok(())
    }
    fn validate_idb(&self) -> Result<(), String> {
        if self.area.is_some() || self.entries.is_some() || self.mode.is_some() {
            return Err("IndexedDB does not accept area/entries/mode".into());
        }
        for name in [&self.database, &self.store] {
            if name
                .as_ref()
                .ok_or("IndexedDB database and store are required")?
                .encode_utf16()
                .count()
                > 1024
            {
                return Err("IndexedDB name exceeds 1024 UTF-16 units".into());
            }
        }
        self.validate_idb_action()?;
        for value in [&self.key, &self.value].into_iter().flatten() {
            if value.to_string().len() > 262144 {
                return Err("IndexedDB JSON exceeds 262144 bytes".into());
            }
        }
        Ok(())
    }
    fn validate_idb_action(&self) -> Result<(), String> {
        match self.op.as_str() {
            "indexeddb_get" => {
                validate_key(
                    self.key.as_ref().ok_or("IndexedDB key is required")?,
                    0,
                    &mut 0,
                )?;
                if self.value.is_some() {
                    return Err("indexeddb_get does not accept value".into());
                }
            }
            "indexeddb_set" => {
                if let Some(key) = &self.key {
                    validate_key(key, 0, &mut 0)?;
                }
                validate_json(
                    self.value.as_ref().ok_or("IndexedDB value is required")?,
                    0,
                    &mut 0,
                )?;
            }
            _ => {
                if self.key.is_some() || self.value.is_some() {
                    return Err("indexeddb_clear does not accept key/value".into());
                }
            }
        }
        Ok(())
    }
}
fn count(depth: usize, nodes: &mut usize) -> Result<(), String> {
    *nodes += 1;
    if depth > 32 || *nodes > 4096 {
        return Err("IndexedDB JSON exceeds depth/node limits".into());
    }
    Ok(())
}
fn number(value: &serde_json::Number) -> Result<(), String> {
    if value
        .as_f64()
        .is_none_or(|value| !value.is_finite() || value.abs() > 9007199254740991.0)
        || value
            .as_i64()
            .is_some_and(|n| n.unsigned_abs() > 9007199254740991)
        || value.as_u64().is_some_and(|n| n > 9007199254740991)
    {
        return Err("IndexedDB number must be finite and integers exact".into());
    }
    Ok(())
}
fn validate_key(value: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
    count(depth, nodes)?;
    match value {
        Value::String(_) => Ok(()),
        Value::Number(n) => number(n),
        Value::Array(values) => {
            for value in values {
                validate_key(value, depth + 1, nodes)?;
            }
            Ok(())
        }
        _ => Err("IndexedDB key requires finite number, string or array".into()),
    }
}
fn validate_json(value: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
    count(depth, nodes)?;
    match value {
        Value::Number(n) => number(n),
        Value::Array(values) => {
            for value in values {
                validate_json(value, depth + 1, nodes)?;
            }
            Ok(())
        }
        Value::Object(values) => {
            for value in values.values() {
                validate_json(value, depth + 1, nodes)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "storage_bridge_command_tests.rs"]
mod tests;

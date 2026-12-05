//! `storage_inspect` (#566): read the live page's client storage.
//!
//! Returns `{ cookies, localStorage, sessionStorage, indexedDB_summary }`.
//! Cookies come straight from the session jar (so the no-JS tier still reports
//! them). `localStorage` / `sessionStorage` / `indexedDB_summary` are captured
//! at the end of the last render — `null` when no JS render has run for the
//! current page. The capture reads only; it never advances page JS.

use super::Session;
use serde_json::Value;

/// Dump `localStorage` and `sessionStorage` for the rendered realm. Each store
/// is read through the Storage interface the page sees; a store whose access
/// throws (e.g. an opaque origin) reports `null` rather than failing the read.
const WEB_STORAGE_READER: &str = "\
const dump = (storage) => {\
  const out = {};\
  const count = storage.length;\
  for (let i = 0; i < count; i++) {\
    const key = storage.key(i);\
    out[key] = storage.getItem(key);\
  }\
  return out;\
};\
const read = (name) => {\
  try { return dump(globalThis[name]); } catch (_) { return null; }\
};\
return { localStorage: read('localStorage'), sessionStorage: read('sessionStorage') };";

/// Snapshot the three JS client stores from a live render isolate. Returns
/// `None` when the realm read fails or its result is not the expected shape, so
/// a failed capture leaves the tool reporting `null` rather than stale data.
pub(super) fn capture(page: &mut turbo_surf_render::PageSession) -> Option<Value> {
    let web = page.read_engine(WEB_STORAGE_READER).ok()?;
    let web: Value = serde_json::from_str(&web).ok()?;
    let indexed = page.indexeddb_summary();
    Some(serde_json::json!({
        "localStorage": field(&web, "localStorage"),
        "sessionStorage": field(&web, "sessionStorage"),
        "indexedDB_summary": indexed,
    }))
}

fn field(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

/// The `storage_inspect` tool body: live cookies plus the captured JS stores.
pub(super) fn inspect(session: &mut Session) -> Result<Value, String> {
    let cookies: Value =
        serde_json::from_str(&session.jar.storage_state()).map_err(|error| error.to_string())?;
    let capture = session.storage_capture.as_ref();
    Ok(serde_json::json!({
        "cookies": cookies,
        "localStorage": capture.map_or(Value::Null, |v| field(v, "localStorage")),
        "sessionStorage": capture.map_or(Value::Null, |v| field(v, "sessionStorage")),
        "indexedDB_summary": capture.map_or(Value::Null, |v| field(v, "indexedDB_summary")),
    }))
}

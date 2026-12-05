//! `storage_inspect` (#566): read the live page's client storage.
//!
//! Returns `{ cookies, localStorage, sessionStorage, indexedDB_summary }`.
//! Cookies come straight from the session jar (so the no-JS tier still reports
//! them). `localStorage` / `sessionStorage` / `indexedDB_summary` are captured
//! at the end of the last render — `null` when no JS render has run for the
//! current page. The capture reads only; it never advances page JS.
//!
//! #578: on a retained Page the read runs live, so an optional `frame` arg
//! addresses a child document (via #564's frame→document resolver) and reports
//! that frame's `localStorage` / `sessionStorage` from its own origin storage
//! area, instead of the top realm's. The read reuses the same resolver every
//! other frame-addressed read uses, so it is exactly as honest: a frame the
//! engine holds no document for (detached, unknown, or a cross-origin document
//! it never rendered) rejects rather than fabricating a read, and a frame on an
//! opaque origin reports `null` because Web Storage is unreachable there.
//! `indexedDB_summary` is a static-render surface only; the live per-realm read
//! covers the Web Storage areas the frame can see.

use super::Session;
use crate::retained::LiveCommand;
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

/// Advertise the optional retained-Page addressing args (#578). `frame` selects
/// a same-origin child document; `target` / `document_generation` are the shared
/// retained addressing fields the resolver honors. All are additive and optional,
/// so the static (no-JS) top-realm read keeps working with no args.
pub(super) fn schemas(list: &mut [Value]) {
    let properties = serde_json::json!({
        "frame": {"type":"string","description":"Opaque frame id (from list_targets / a retained snapshot) of a child document; reads that frame's own-origin localStorage/sessionStorage instead of the top realm. Requires create_page retained mode; a frame the engine holds no document for rejects, same as other frame-addressed reads."},
        "target": {"type":"string","description":"Opaque retained Page id; defaults to the selected Page."},
        "document_generation": {"type":"integer","minimum":0,"description":"Pin the addressed document generation; a stale value rejects rather than reading a replaced frame."}
    });
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "storage_inspect")
    {
        tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("storage_inspect properties")
            .extend(properties.as_object().expect("schema properties").clone());
    }
}

/// The `storage_inspect` tool body: live cookies plus the captured JS stores.
///
/// On a retained Page (`session.live`) the JS stores are read live from the
/// addressed realm — the selected page's top realm, or, when `frame` is present,
/// the child document #564 resolves. Off a retained Page the stores come from
/// the last render's capture, exactly as before (a `frame` arg never reaches
/// here: static addressing is rejected upstream).
pub(super) async fn inspect(session: &mut Session, args: &Value) -> Result<Value, String> {
    let cookies: Value =
        serde_json::from_str(&session.jar.storage_state()).map_err(|error| error.to_string())?;
    if session.live.is_some() {
        return live(session, args, cookies).await;
    }
    let capture = session.storage_capture.as_ref();
    Ok(serde_json::json!({
        "cookies": cookies,
        "localStorage": capture.map_or(Value::Null, |v| field(v, "localStorage")),
        "sessionStorage": capture.map_or(Value::Null, |v| field(v, "sessionStorage")),
        "indexedDB_summary": capture.map_or(Value::Null, |v| field(v, "indexedDB_summary")),
    }))
}

/// Run `WEB_STORAGE_READER` in the addressed live realm and shape the result.
/// `indexedDB_summary` is a static-render surface, so the live read reports it
/// `null` rather than implying a per-realm IndexedDB capture it did not run.
async fn live(session: &mut Session, args: &Value, cookies: Value) -> Result<Value, String> {
    let web = session
        .live_command(args, LiveCommand::Read(WEB_STORAGE_READER.to_owned()))
        .await?;
    Ok(serde_json::json!({
        "cookies": cookies,
        "localStorage": field(&web, "localStorage"),
        "sessionStorage": field(&web, "sessionStorage"),
        "indexedDB_summary": Value::Null,
    }))
}

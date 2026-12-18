//! Opt-in native debugger inventory. It observes compiled sources without JS wrappers.
use deno_core::{
    v8, InspectorMsg, InspectorSessionKind, JsRuntime, JsRuntimeInspector, LocalInspectorSession,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

const SCRIPT_LIMIT: usize = 10_000;
const SOURCE_LIMIT: usize = 64 * 1024 * 1024;
static NEXT: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct Records {
    scripts: BTreeMap<String, Value>,
    /// Script ids whose compile event was `Debugger.scriptFailedToParse` — the
    /// errored set the public read accessor reports (#562). Kept out of the
    /// on-disk `scripts` payload so disk evidence is unchanged.
    failed: BTreeSet<String>,
    requested: BTreeSet<String>,
    requests: BTreeMap<i32, String>,
    failures: Vec<String>,
    dropped: usize,
    bytes: usize,
    sequence: i32,
    profile_request: Option<i32>,
    profile_saved: bool,
    profile_setup: BTreeMap<i32, (String, bool)>,
    coverage_requested: bool,
    coverage_setup: BTreeMap<i32, (String, bool)>,
    coverage_request: Option<i32>,
    coverage_saved: bool,
}

fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

fn record(message: InspectorMsg, records: &RefCell<Records>, directory: &Path) {
    record_bounded(message, records, directory, SOURCE_LIMIT);
}

fn record_bounded(
    message: InspectorMsg,
    records: &RefCell<Records>,
    directory: &Path,
    limit: usize,
) {
    if reject_oversize(&message.content, records, directory, limit) {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(&message.content) else {
        return;
    };
    let mut records = records.borrow_mut();
    if is_script_event(&value) {
        record_script_event(&mut records, &value);
    } else if let Some(id) = value["id"].as_i64() {
        record_response(&mut records, id as i32, &value, directory);
    }
}

fn incomplete_receipt(
    directory: &Path,
    error: &str,
    rejected_bytes: Option<usize>,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(&json!({"backend":"native V8 Inspector", "complete":false,
        "error":error,"rejectedBytes":rejected_bytes}))
    .map_err(|error| error.to_string())?;
    save(&directory.join("precise-coverage.json"), &bytes).map_err(|error| error.to_string())
}

fn reject_oversize(
    message: &str,
    records: &RefCell<Records>,
    directory: &Path,
    limit: usize,
) -> bool {
    if !records.borrow().coverage_requested || message.len() <= limit {
        return false;
    }
    let error = "Inspector message byte budget exceeded before parsing";
    let mut records = records.borrow_mut();
    records.failures.push(error.into());
    records.dropped += 1;
    records.coverage_saved = false;
    if let Err(error) = incomplete_receipt(directory, error, Some(message.len())) {
        records.failures.push(error);
    }
    true
}

fn is_script_event(value: &Value) -> bool {
    matches!(
        value["method"].as_str(),
        Some("Debugger.scriptParsed" | "Debugger.scriptFailedToParse")
    )
}

fn record_script_event(records: &mut Records, value: &Value) {
    let params = &value["params"];
    let Some(id) = params["scriptId"].as_str() else {
        return;
    };
    if records.scripts.len() < SCRIPT_LIMIT {
        if value["method"] == "Debugger.scriptFailedToParse" {
            records.failed.insert(id.to_owned());
        }
        records.scripts.insert(id.to_owned(), params.clone());
    } else {
        records.dropped += 1;
    }
}

/// Structured per-script execution evidence (#562): the public read over what
/// the inspector observed, independent of the on-disk payload. `executed` is an
/// honest `null` — a `scriptParsed` event proves the program was compiled
/// (`loaded`) but not that it ran to completion; a `scriptFailedToParse` event
/// is reported as `errored`.
fn captured_scripts(records: &Records) -> Value {
    let scripts: Vec<Value> = records
        .scripts
        .iter()
        .map(|(id, params)| {
            let errored = records.failed.contains(id);
            json!({
                "scriptId": id,
                "url": params.get("url").cloned().unwrap_or(Value::Null),
                "isModule": params.get("isModule").cloned().unwrap_or(Value::Null),
                "loaded": !errored,
                "errored": errored,
                "executed": Value::Null,
                "sourceHash": params.get("sourceHash").cloned().unwrap_or(Value::Null),
                "sourceBytes": params.get("sourceBytes").cloned().unwrap_or(Value::Null),
                "sourceError": params.get("sourceError").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    json!({
        "backend": "native V8 Inspector",
        "scripts": scripts,
        "dropped": records.dropped,
        "pendingSources": records.requests.len(),
    })
}

fn record_response(records: &mut Records, id: i32, value: &Value, directory: &Path) {
    if apply_coverage_response(records, id, value, directory) {
        return;
    }
    if apply_profile_setup_ack(records, id, value) {
        return;
    }
    if apply_profile_result(records, id, value, directory) {
        return;
    }
    if let Some(script_id) = records.requests.remove(&id) {
        apply_script_source(records, script_id, value, directory);
    }
}

fn apply_profile_setup_ack(records: &mut Records, id: i32, value: &Value) -> bool {
    let Some((method, acknowledged)) = records.profile_setup.get_mut(&id) else {
        return false;
    };
    *acknowledged = value.get("result").is_some();
    if !*acknowledged {
        let method = method.clone();
        records
            .failures
            .push(format!("{method} failed: {}", value["error"]));
    }
    true
}

fn apply_profile_result(records: &mut Records, id: i32, value: &Value, directory: &Path) -> bool {
    if records.profile_request != Some(id) {
        return false;
    }
    records.profile_request = None;
    if !value["result"]["profile"].is_object() {
        records
            .failures
            .push(format!("CPU profile failed: {}", value["error"]));
        return true;
    }
    let bytes = serde_json::to_vec(&value["result"]["profile"]).unwrap();
    if bytes.len() > SOURCE_LIMIT {
        records
            .failures
            .push("CPU profile byte budget exceeded".into());
    } else if let Err(error) = save(&directory.join("cpu-profile.json"), &bytes) {
        records.failures.push(error.to_string());
    } else {
        records.profile_saved = true;
    }
    true
}

fn apply_script_source(records: &mut Records, script_id: String, value: &Value, directory: &Path) {
    let Some(source) = value["result"]["scriptSource"].as_str() else {
        records.scripts.get_mut(&script_id).unwrap()["sourceError"] = value["error"].clone();
        return;
    };
    let hash = format!("{:x}", Sha256::digest(source.as_bytes()));
    if records.bytes + source.len() > SOURCE_LIMIT {
        records.dropped += 1;
        records.scripts.get_mut(&script_id).unwrap()["sourceError"] =
            json!("source byte budget exceeded");
        return;
    }
    let name = format!("script-{hash}.js");
    match save(&directory.join(&name), source.as_bytes()) {
        Ok(()) => {
            records.bytes += source.len();
            let coverage_requested = records.coverage_requested;
            let row = records.scripts.get_mut(&script_id).unwrap();
            row["sourceFile"] = json!(name);
            row["sourceHash"] = json!(hash);
            row["sourceBytes"] = json!(source.len());
            if coverage_requested {
                row["sourceUtf16Length"] = json!(source.encode_utf16().count());
            }
        }
        Err(error) => records.failures.push(error.to_string()),
    }
}

// Coverage is validation evidence. Refuse partial source joins or invalid counters.
fn coverage_sources(records: &Records, value: &Value) -> Result<Value, String> {
    if records.coverage_setup.values().any(|(_, ack)| !ack) {
        return Err("Precise coverage setup not acknowledged".into());
    }
    let rows = value["result"]["result"]
        .as_array()
        .ok_or("Missing precise coverage result")?;
    if rows.len() > SCRIPT_LIMIT || records.dropped != 0 || !records.requests.is_empty() {
        return Err("Incomplete or over-budget script inventory".into());
    }
    let mut sources = serde_json::Map::new();
    let mut remaining = 1_000_000usize;
    for script in rows {
        let id = script["scriptId"]
            .as_str()
            .ok_or("Missing coverage scriptId")?;
        let source = records.scripts.get(id).ok_or("Unknown coverage scriptId")?;
        let length = source["sourceUtf16Length"]
            .as_u64()
            .ok_or("Missing coverage source")?;
        if !source["sourceHash"].is_string() || !source["sourceFile"].is_string() {
            return Err("Missing coverage source hash/file".into());
        }
        let (function_only, uncalled) =
            validate_coverage_functions(script, length, &mut remaining)?;
        if sources
            .insert(
                id.into(),
                json!({"sourceHash":source["sourceHash"],
            "sourceFile":source["sourceFile"],"sourceBytes":source["sourceBytes"],
            "sourceUtf16Length":length,"functionOnlyFunctions":function_only,
            "uncalledFunctionOnlyFunctions":uncalled,"blockDetailComplete":function_only == 0}),
            )
            .is_some()
        {
            return Err("Duplicate coverage scriptId".into());
        }
    }
    Ok(Value::Object(sources))
}

fn validate_coverage_functions(
    script: &Value,
    length: u64,
    remaining: &mut usize,
) -> Result<(usize, usize), String> {
    let mut function_only = 0;
    let mut uncalled = 0;
    let functions = script["functions"]
        .as_array()
        .ok_or("Missing coverage functions")?;
    for function in functions {
        *remaining = remaining
            .checked_sub(1)
            .ok_or("Coverage range budget exceeded")?;
        if !function["isBlockCoverage"].is_boolean() {
            return Err("Missing precise block coverage flag".into());
        }
        let ranges = function["ranges"]
            .as_array()
            .filter(|rows| !rows.is_empty())
            .ok_or("Missing coverage ranges")?;
        for range in ranges {
            *remaining = remaining
                .checked_sub(1)
                .ok_or("Coverage range budget exceeded")?;
            let start = range["startOffset"]
                .as_u64()
                .ok_or("Invalid coverage start")?;
            let end = range["endOffset"].as_u64().ok_or("Invalid coverage end")?;
            if start > end || end > length || range["count"].as_u64().is_none() {
                return Err("Invalid coverage range/count".into());
            }
        }
        if function["isBlockCoverage"] == false {
            function_only += 1;
            uncalled += usize::from(ranges[0]["count"] == 0);
        }
    }
    Ok((function_only, uncalled))
}

#[derive(serde::Serialize)]
struct CoverageEvidence<'a> {
    backend: &'static str,
    result: &'a Value,
    complete: bool,
    sources: Option<&'a Value>,
    error: Option<&'a String>,
    #[serde(rename = "protocolError")]
    protocol_error: Option<&'a Value>,
}

struct CoverageBuffer {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for CoverageBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other(
                "Precise coverage evidence byte budget exceeded",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn save_coverage(
    records: &Records,
    value: &Value,
    directory: &Path,
    limit: usize,
) -> Result<(), String> {
    let joined = coverage_sources(records, value);
    let evidence = CoverageEvidence {
        backend: "native V8 Inspector",
        result: &value["result"],
        complete: joined.is_ok(),
        sources: joined.as_ref().ok(),
        error: joined.as_ref().err(),
        protocol_error: value.get("error"),
    };
    let mut buffer = CoverageBuffer {
        bytes: Vec::new(),
        limit,
    };
    if let Err(error) = serde_json::to_writer(&mut buffer, &evidence) {
        incomplete_receipt(
            directory,
            "Precise coverage evidence byte budget exceeded",
            None,
        )?;
        return Err(error.to_string());
    }
    save(&directory.join("precise-coverage.json"), &buffer.bytes)
        .map_err(|error| error.to_string())?;
    joined.map(|_| ())
}

fn apply_coverage_response(
    records: &mut Records,
    id: i32,
    value: &Value,
    directory: &Path,
) -> bool {
    if let Some((method, acknowledged)) = records.coverage_setup.get_mut(&id) {
        *acknowledged = value["result"].is_object();
        if !*acknowledged {
            records
                .failures
                .push(format!("{method} failed: {}", value["error"]));
        }
        return true;
    }
    if records.coverage_request != Some(id) {
        return false;
    }
    records.coverage_request = None;
    match save_coverage(records, value, directory, SOURCE_LIMIT) {
        Ok(()) => records.coverage_saved = true,
        Err(error) => records
            .failures
            .push(format!("Precise coverage failed: {error}")),
    }
    true
}

struct FrameInspector(Rc<JsRuntimeInspector>);
struct InspectedContext;

fn register_context(scope: &mut v8::PinScope, context: v8::Local<v8::Context>, name: &str) {
    if context.get_slot::<InspectedContext>().is_some() {
        return;
    }
    let inspector = JsRuntime::op_state_from(scope)
        .borrow()
        .try_borrow::<FrameInspector>()
        .map(|inspector| inspector.0.clone());
    if let Some(inspector) = inspector {
        context.set_slot(Rc::new(InspectedContext));
        inspector.context_created(context, name);
    }
}

pub(crate) fn register_frame(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) {
    register_context(scope, context, "native iframe");
}

pub(crate) fn register_worker(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) {
    register_context(scope, context, "dedicated worker");
}

pub(crate) fn register_guest(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) {
    register_context(scope, context, "guest page");
}

pub(crate) fn retire_frame(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) {
    if context.remove_slot::<InspectedContext>().is_none() {
        return;
    }
    let inspector = JsRuntime::op_state_from(scope)
        .borrow()
        .try_borrow::<FrameInspector>()
        .map(|inspector| inspector.0.clone());
    if let Some(inspector) = inspector {
        let context = v8::Global::new(scope, context);
        inspector.context_destroyed(scope, context);
    }
}

pub(crate) struct ScriptInventory {
    session: LocalInspectorSession,
    records: Rc<RefCell<Records>>,
    directory: PathBuf,
    profiling: bool,
    coverage: bool,
    layout_profile: Option<crate::layout_profile::LayoutProfile>,
}

impl ScriptInventory {
    pub(crate) fn start(runtime: &mut JsRuntime, root: &Path) -> Result<Self, String> {
        let coverage = std::env::var_os("TURBO_SURF_JS_COVERAGE").is_some_and(|value| value == "1");
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = if coverage {
            format!("isolate-{}-{sequence}", std::process::id())
        } else {
            format!("isolate-{sequence}")
        };
        let directory = root.join(name);
        fs::create_dir_all(root).map_err(|error| error.to_string())?;
        if coverage {
            fs::create_dir(&directory)
        } else {
            fs::create_dir_all(&directory)
        }
        .map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
                .map_err(|error| error.to_string())?;
        }
        runtime
            .op_state()
            .borrow_mut()
            .put(FrameInspector(runtime.inspector()));
        let records = Rc::new(RefCell::new(Records {
            coverage_requested: coverage,
            ..Records::default()
        }));
        let callback_records = records.clone();
        let callback_directory = directory.clone();
        let mut session = JsRuntimeInspector::create_local_session(
            runtime.inspector(),
            Box::new(move |message| record(message, &callback_records, &callback_directory)),
            InspectorSessionKind::NonBlocking {
                wait_for_disconnect: false,
            },
        );
        session.post_message(1, "Debugger.enable", None::<Value>);
        session.post_message(2, "Debugger.setSkipAllPauses", Some(json!({"skip":true})));
        let profiling = std::env::var_os("TURBO_SURF_JS_PROFILE").is_some_and(|value| value == "1");
        if profiling {
            records.borrow_mut().profile_setup = [
                (3, ("Profiler.enable".into(), false)),
                (4, ("Profiler.setSamplingInterval".into(), false)),
                (5, ("Profiler.start".into(), false)),
            ]
            .into_iter()
            .collect();
            session.post_message(3, "Profiler.enable", None::<Value>);
            session.post_message(
                4,
                "Profiler.setSamplingInterval",
                Some(json!({"interval":1000})),
            );
            session.post_message(5, "Profiler.start", None::<Value>);
        }
        let layout_profile =
            profiling.then(|| crate::layout_profile::LayoutProfile::install(runtime.v8_isolate()));
        records.borrow_mut().sequence = 5;
        let mut inventory = Self {
            session,
            records,
            directory,
            profiling,
            coverage,
            layout_profile,
        };
        if coverage {
            inventory.coverage_command("Profiler.enable", None);
            inventory.coverage_command(
                "Profiler.startPreciseCoverage",
                Some(json!({"callCount":true,"detailed":true,"allowTriggeredUpdates":false})),
            );
        }
        Ok(inventory)
    }

    pub(crate) fn stop_profile(&mut self) {
        if !self.profiling {
            return;
        }
        self.profiling = false;
        let layout_profile = self.layout_profile.take().map(|profile| profile.stop());
        let id = {
            let mut records = self.records.borrow_mut();
            records.sequence += 1;
            let id = records.sequence;
            records.profile_request = Some(id);
            id
        };
        self.session
            .post_message(id, "Profiler.stop", None::<Value>);
        if !self.coverage {
            self.session
                .post_message(id + 1, "Profiler.disable", None::<Value>);
            self.records.borrow_mut().sequence += 1;
        }
        if let Some(value) = layout_profile {
            if let Err(error) = save(
                &self.directory.join("layout-profile.json"),
                &serde_json::to_vec_pretty(&value).unwrap(),
            ) {
                self.records.borrow_mut().failures.push(error.to_string());
            }
        }
    }

    fn coverage_command(&mut self, method: &str, params: Option<Value>) {
        let id = {
            let mut records = self.records.borrow_mut();
            records.sequence += 1;
            let id = records.sequence;
            records.coverage_setup.insert(id, (method.into(), false));
            id
        };
        self.session.post_message(id, method, params);
    }

    fn stop_coverage(&mut self) {
        if !self.coverage {
            return;
        }
        self.coverage = false;
        self.drain_sources();
        let id = {
            let mut records = self.records.borrow_mut();
            records.sequence += 1;
            let id = records.sequence;
            records.coverage_request = Some(id);
            id
        };
        self.session
            .post_message(id, "Profiler.takePreciseCoverage", None::<Value>);
        self.coverage_command("Profiler.stopPreciseCoverage", None);
        self.coverage_command("Profiler.disable", None);
    }

    // Request `getScriptSource` for every parsed script not yet requested, so the
    // records carry each program's content hash and byte length.
    fn drain_sources(&mut self) {
        loop {
            let pending: Vec<_> = {
                let records = self.records.borrow();
                records
                    .scripts
                    .keys()
                    .filter(|id| !records.requested.contains(*id))
                    .cloned()
                    .collect()
            };
            if pending.is_empty() {
                break;
            }
            for script_id in pending {
                let id = {
                    let mut records = self.records.borrow_mut();
                    records.sequence += 1;
                    let id = records.sequence;
                    records.requested.insert(script_id.clone());
                    records.requests.insert(id, script_id.clone());
                    id
                };
                self.session.post_message(
                    id,
                    "Debugger.getScriptSource",
                    Some(json!({"scriptId":script_id})),
                );
            }
        }
    }

    /// Public read over the captured inspector evidence (#562): per-script
    /// loaded/errored/url/source-hash, without touching the on-disk payload.
    pub(crate) fn captured(&mut self) -> Value {
        self.drain_sources();
        captured_scripts(&self.records.borrow())
    }

    pub(crate) fn flush(&mut self) {
        self.drain_sources();
        let records = self.records.borrow();
        let mut value = json!({"backend":"native V8 Inspector", "intrusive":true, "scripts":records.scripts.values().collect::<Vec<_>>(), "dropped":records.dropped,"sourceBytes":records.bytes,"pendingSources":records.requests.len(),"cpuProfileSaved":records.profile_saved,"cpuProfilePending":records.profile_request.is_some(),"cpuProfileSetup":{"requestedIntervalMicroseconds":(!records.profile_setup.is_empty()).then_some(1000),"commands":records.profile_setup.values().map(|(method,acknowledged)| json!({"method":method,"acknowledged":acknowledged})).collect::<Vec<_>>()},"errors":records.failures,"coverage":"infrastructure and registered guest V8 contexts; registered dedicated worker contexts included"});
        if records.coverage_requested {
            value["preciseCoverage"] = json!({"saved":records.coverage_saved,
                "pending":records.coverage_request.is_some(),
                "commands":records.coverage_setup.values().map(|(method,acknowledged)|
                    json!({"method":method,"acknowledged":acknowledged})).collect::<Vec<_>>()});
        }
        if let Err(error) = save(
            &self.directory.join("inventory.json"),
            serde_json::to_string_pretty(&value).unwrap().as_bytes(),
        ) {
            eprintln!("native script inventory: {error}");
        }
    }
}

impl Drop for ScriptInventory {
    fn drop(&mut self) {
        self.stop_profile();
        self.stop_coverage();
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_profiler_setup_failure_is_retained_in_inventory_evidence() {
        let records = RefCell::new(Records::default());
        records
            .borrow_mut()
            .profile_setup
            .insert(4, ("Profiler.setSamplingInterval".into(), false));
        record(
            InspectorMsg::notification(json!({
                "id":4,"error":{"message":"Sampling interval unavailable"}
            })),
            &records,
            Path::new("."),
        );
        let records = records.borrow();
        assert!(!records.profile_setup[&4].1);
        assert_eq!(records.failures.len(), 1);
        assert!(records.failures[0].contains("Profiler.setSamplingInterval"));
    }

    fn message(value: Value) -> InspectorMsg {
        InspectorMsg::notification(value)
    }
    fn parsed(id: &str) -> InspectorMsg {
        message(json!({"method":"Debugger.scriptParsed","params":{"scriptId":id,"url":"x.js"}}))
    }

    #[test]
    fn captured_scripts_reports_loaded_errored_and_pending_evidence() {
        let directory = std::env::temp_dir().join(format!("surf-captured-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let records = RefCell::new(Records::default());
        record(parsed("1"), &records, &directory);
        record(
            message(json!({"method":"Debugger.scriptFailedToParse",
                "params":{"scriptId":"2","url":"broken.js","isModule":true}})),
            &records,
            &directory,
        );
        {
            let mut records = records.borrow_mut();
            records.requests.insert(10, "1".into());
            records.dropped = 3;
        }
        let source = "console.log(1)";
        record(
            message(json!({"id":10,"result":{"scriptSource":source}})),
            &records,
            &directory,
        );
        let value = captured_scripts(&records.borrow());
        assert_eq!(value["backend"], "native V8 Inspector");
        assert_eq!(value["dropped"], 3);
        assert_eq!(value["pendingSources"], 0);
        let scripts = value["scripts"].as_array().unwrap();
        assert_eq!(scripts.len(), 2);
        let first = &scripts[0];
        assert_eq!(first["scriptId"], "1");
        assert_eq!(first["url"], "x.js");
        assert_eq!(first["loaded"], true);
        assert_eq!(first["errored"], false);
        assert_eq!(first["executed"], Value::Null);
        assert!(first["sourceHash"].is_string());
        assert_eq!(first["sourceBytes"], 14);
        let second = &scripts[1];
        assert_eq!(second["scriptId"], "2");
        assert_eq!(second["isModule"], true);
        assert_eq!(second["loaded"], false);
        assert_eq!(second["errored"], true);
        assert_eq!(second["sourceHash"], Value::Null);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn script_records_are_bounded_and_sources_saved_by_content_hash() {
        let directory = std::env::temp_dir().join(format!("surf-inventory-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let records = RefCell::new(Records::default());
        // Non-JSON inspector traffic is ignored.
        record(
            InspectorMsg {
                kind: deno_core::InspectorMsgKind::Notification,
                content: "not json".into(),
            },
            &records,
            &directory,
        );
        record(parsed("1"), &records, &directory);
        record(parsed("2"), &records, &directory);
        record(parsed("3"), &records, &directory);
        {
            let mut records = records.borrow_mut();
            records.requests.insert(10, "1".into());
            records.requests.insert(11, "2".into());
            records.requests.insert(12, "3".into());
        }
        let source = "console.log(1)";
        record(
            message(json!({"id":10,"result":{"scriptSource":source}})),
            &records,
            &directory,
        );
        record(
            message(json!({"id":11,"error":{"message":"No script for id"}})),
            &records,
            &directory,
        );
        records.borrow_mut().bytes = SOURCE_LIMIT;
        record(
            message(json!({"id":12,"result":{"scriptSource":"x"}})),
            &records,
            &directory,
        );
        // A response for a request nobody made is ignored.
        record(message(json!({"id":99,"result":{}})), &records, &directory);
        let hash = format!("{:x}", Sha256::digest(source.as_bytes()));
        let records = records.borrow();
        assert_eq!(
            records.scripts["1"]["sourceFile"],
            format!("script-{hash}.js")
        );
        assert_eq!(records.scripts["1"]["sourceBytes"], 14);
        assert_eq!(
            fs::read_to_string(directory.join(format!("script-{hash}.js"))).unwrap(),
            source
        );
        assert_eq!(
            records.scripts["2"]["sourceError"]["message"],
            "No script for id"
        );
        assert_eq!(
            records.scripts["3"]["sourceError"],
            "source byte budget exceeded"
        );
        assert_eq!(records.dropped, 1);
        assert!(records.requests.is_empty());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_script_table_and_failed_writes_are_reported_not_fatal() {
        let missing = Path::new("/nonexistent-surf-inventory-dir");
        let records = RefCell::new(Records::default());
        for id in 0..SCRIPT_LIMIT + 2 {
            record(parsed(&id.to_string()), &records, missing);
        }
        assert_eq!(records.borrow().scripts.len(), SCRIPT_LIMIT);
        assert_eq!(records.borrow().dropped, 2);
        records.borrow_mut().requests.insert(5, "0".into());
        record(
            message(json!({"id":5,"result":{"scriptSource":"a"}})),
            &records,
            missing,
        );
        records.borrow_mut().profile_request = Some(6);
        record(
            message(json!({"id":6,"result":{"profile":{"nodes":[]}}})),
            &records,
            missing,
        );
        records.borrow_mut().profile_request = Some(7);
        record(
            message(json!({"id":7,"error":{"message":"no profile"}})),
            &records,
            missing,
        );
        let records = records.borrow();
        assert_eq!(records.failures.len(), 3);
        assert!(
            records.failures[0].contains("No such file"),
            "{}",
            records.failures[0]
        );
        assert!(
            records.failures[1].contains("No such file"),
            "{}",
            records.failures[1]
        );
        assert_eq!(
            records.failures[2],
            r#"CPU profile failed: {"message":"no profile"}"#
        );
        assert!(!records.profile_saved);
        assert_eq!(records.profile_request, None);
        assert_eq!(records.bytes, 0);
    }
}

#[cfg(test)]
#[path = "script_coverage_tests.rs"]
mod coverage_tests;

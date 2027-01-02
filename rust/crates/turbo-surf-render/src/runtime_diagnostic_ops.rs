//! Host-owned bounded reads. Native frames are evidence, not source authentication.
use deno_core::{op2, v8, OpState};
use deno_error::JsErrorBox;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_READS: usize = 4096;
const MAX_NAME_UNITS: usize = 512;
const MAX_SOURCES: usize = 32;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_RESOURCE_UNITS: usize = 16 * 1024;

type FailureSignal = Arc<dyn Fn(&str) + Send + Sync>;
#[derive(Clone, Default)]
pub(crate) struct ReadCollector(Arc<Mutex<State>>, Option<FailureSignal>, Arc<AtomicBool>);
#[derive(Default)]
struct State {
    begun: bool,
    internal: BTreeSet<i32>,
    records: Vec<ReadRecord>,
    sources: Vec<ReadSource>,
    indices: BTreeMap<FrameKey, u32>,
    bytes: usize,
    error: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReadRecord {
    target: String,
    prop: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    prop_units: Option<Vec<u16>>,
    kind: String,
    defined: bool,
    source_id: Option<u32>,
    line: u32,
    column: u32,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReadSource {
    id: u32,
    script_id: Option<i32>,
    native_resource_name: Option<String>,
    source_url_hint: Option<String>,
    names_redacted: bool,
    names_unavailable: bool,
    is_eval: bool,
    ledger_source_id: Option<u32>,
    attribution: &'static str,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReadInventory {
    pub(crate) records: Vec<ReadRecord>,
    pub(crate) sources: Vec<ReadSource>,
    pub(crate) unattributed_reads: usize,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct FrameKey {
    script: Option<i32>,
    native: Option<String>,
    hint: Option<String>,
    redacted: bool,
    unavailable: bool,
    eval: bool,
}
#[derive(Default)]
struct Callsite {
    frame: Option<FrameKey>,
    line: u32,
    column: u32,
}

pub(crate) fn attach(state: &mut OpState, collector: ReadCollector) {
    state.put(collector);
}
impl ReadCollector {
    pub(crate) fn with_failure_signal(signal: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self(Arc::default(), Some(Arc::new(signal)), Arc::default())
    }
    fn with<T>(&self, action: impl FnOnce(&mut State) -> Result<T, String>) -> Result<T, String> {
        let result = match self.0.lock() {
            Ok(mut state) => {
                if let Some(error) = &state.error {
                    Err(error.clone())
                } else {
                    let result = action(&mut state);
                    if let Err(error) = &result {
                        state.error = Some(error.clone());
                    }
                    result
                }
            }
            Err(_) => Err("Diagnostic read collector unavailable".into()),
        };
        if let Err(error) = &result {
            self.signal_failure(error);
        }
        result
    }
    fn signal_failure(&self, error: &str) {
        if let Some(signal) = &self.1 {
            if !self.2.swap(true, Ordering::AcqRel) {
                signal(error);
            }
        }
    }
    fn begin(&self, scripts: BTreeSet<i32>) -> Result<(), String> {
        self.with(|state| {
            if state.begun {
                return Err("Diagnostic reads across new realms are unsupported".into());
            }
            if scripts.is_empty() {
                return Err("Native diagnostic helper script identity unavailable".into());
            }
            state.begun = true;
            state.internal = scripts;
            Ok(())
        })
    }
    fn internal(&self) -> Result<BTreeSet<i32>, String> {
        self.with(|state| {
            if !state.begun {
                return Err("Diagnostic read collector has not started".into());
            }
            Ok(state.internal.clone())
        })
    }
    fn fail(&self) -> Result<(), String> {
        self.with(|_| Err("Diagnostic read recording failed".into()))
    }
    fn record(
        &self,
        target: &str,
        units: Vec<u16>,
        kind: &str,
        defined: bool,
        callsite: Callsite,
    ) -> Result<(), String> {
        self.with(|state| state.record(target, units, kind, defined, callsite))
    }
    /// A ledger join is host-only and must use genuine compiler ScriptIds.
    pub(crate) fn snapshot(
        &self,
        lookup: impl Fn(i32) -> Option<u32>,
    ) -> Result<ReadInventory, String> {
        self.with(|state| {
            if !state.begun {
                return Err("Diagnostic read collector has not started".into());
            }
            let mut sources = state.sources.clone();
            for source in &mut sources {
                source.ledger_source_id = source.script_id.and_then(&lookup);
                if source.ledger_source_id.is_some() {
                    source.attribution = "trusted-compile-id";
                }
            }
            let inventory = ReadInventory {
                records: state.records.clone(),
                sources,
                unattributed_reads: state
                    .records
                    .iter()
                    .filter(|record| record.source_id.is_none())
                    .count(),
            };
            if json_bytes(&inventory)? > MAX_OUTPUT {
                return Err("Diagnostic read output exceeds 4 MiB".into());
            }
            Ok(inventory)
        })
    }
}
impl State {
    fn reserve(&mut self, bytes: usize) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= MAX_OUTPUT - 8192)
            .ok_or("Diagnostic read output exceeds 4 MiB")?;
        Ok(())
    }
    fn source(&mut self, frame: Option<FrameKey>) -> Result<Option<u32>, String> {
        let Some(frame) = frame else {
            return Ok(None);
        };
        if let Some(id) = self.indices.get(&frame) {
            return Ok(Some(*id));
        }
        if self.sources.len() == MAX_SOURCES {
            return Err("Diagnostic read provenance exceeds 32 sources".into());
        }
        let id = self.sources.len() as u32 + 1;
        let source = ReadSource {
            id,
            script_id: frame.script,
            native_resource_name: frame.native.clone(),
            source_url_hint: frame.hint.clone(),
            names_redacted: frame.redacted,
            names_unavailable: frame.unavailable,
            is_eval: frame.eval,
            ledger_source_id: None,
            attribution: match (&frame.native, &frame.hint) {
                (Some(_), _) => "native-callsite-unbound",
                (_, Some(_)) => "unverified-source-hint",
                _ => "native-callsite-unresolved",
            },
        };
        self.reserve(json_bytes(&source)?)?;
        self.indices.insert(frame, id);
        self.sources.push(source);
        Ok(Some(id))
    }
    fn record(
        &mut self,
        target: &str,
        units: Vec<u16>,
        kind: &str,
        defined: bool,
        callsite: Callsite,
    ) -> Result<(), String> {
        if !self.begun {
            return Err("Diagnostic read collector has not started".into());
        }
        if self.records.len() == MAX_READS {
            return Err("Diagnostic inventory exceeds 4096 reads".into());
        }
        if units.len() > MAX_NAME_UNITS {
            return Err("Diagnostic property exceeds 512 UTF-16 units".into());
        }
        if target.is_empty()
            || target.len() > 128
            || !target.is_ascii()
            || !matches!(kind, "get" | "set" | "call" | "construct")
        {
            return Err("Invalid diagnostic read label".into());
        }
        let prop = String::from_utf16_lossy(&units);
        let prop_units = String::from_utf16(&units).is_err().then_some(units);
        let record = ReadRecord {
            target: target.to_owned(),
            prop,
            prop_units,
            kind: kind.to_owned(),
            defined,
            source_id: self.source(callsite.frame)?,
            line: callsite.line,
            column: callsite.column,
        };
        self.reserve(json_bytes(&record)?)?;
        self.records.push(record);
        Ok(())
    }
}
fn json_bytes(value: &impl Serialize) -> Result<usize, String> {
    serde_json::to_vec(value)
        .map(|value| value.len())
        .map_err(|_| "Diagnostic read serialization failed".into())
}
fn collector(state: &OpState) -> Result<ReadCollector, JsErrorBox> {
    state
        .try_borrow::<ReadCollector>()
        .cloned()
        .ok_or_else(|| JsErrorBox::generic("Diagnostic read collector unavailable"))
}
fn script_id(frame: &v8::StackFrame) -> Option<i32> {
    i32::try_from(frame.get_script_id())
        .ok()
        .filter(|id| *id > 0)
}
fn internal_scripts(scope: &mut v8::PinScope) -> BTreeSet<i32> {
    let entered = scope.get_entered_or_microtask_context();
    let entered = v8::Local::new(scope, entered);
    let scope = &mut v8::ContextScope::new(scope, entered);
    let Some(trace) = v8::StackTrace::current_stack_trace(scope, 32) else {
        return BTreeSet::new();
    };
    (0..trace.get_frame_count())
        .filter_map(|index| {
            trace
                .get_frame(scope, index)
                .and_then(|frame| script_id(&frame))
        })
        .collect()
}
fn resource_name(
    scope: &mut v8::PinScope,
    value: Option<v8::Local<v8::String>>,
) -> (Option<String>, bool, bool) {
    let Some(value) = value else {
        return (None, false, false);
    };
    if value.length() > MAX_RESOURCE_UNITS {
        return (None, false, true);
    }
    display_name(value.to_rust_string_lossy(scope))
}
fn display_name(name: String) -> (Option<String>, bool, bool) {
    if name.len() > MAX_RESOURCE_UNITS {
        return (None, false, true);
    }
    if let Ok(mut url) = url::Url::parse(&name) {
        if matches!(url.scheme(), "data" | "blob") {
            return (Some(format!("{}:", url.scheme())), true, false);
        }
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        let clean = url.to_string();
        let changed = clean != name;
        return (Some(clean), changed, false);
    }
    (Some(name), false, false)
}
fn capture(scope: &mut v8::PinScope, internal: &BTreeSet<i32>) -> Callsite {
    let entered = scope.get_entered_or_microtask_context();
    let entered = v8::Local::new(scope, entered);
    let scope = &mut v8::ContextScope::new(scope, entered);
    let Some(trace) = v8::StackTrace::current_stack_trace(scope, 32) else {
        return Callsite::default();
    };
    for index in 0..trace.get_frame_count() {
        let Some(frame) = trace.get_frame(scope, index) else {
            continue;
        };
        let script = script_id(&frame);
        if script.is_some_and(|id| internal.contains(&id)) || !frame.is_user_javascript() {
            continue;
        }
        let name = frame.get_script_name(scope);
        let hint = if name.is_none() {
            frame.get_script_name_or_source_url(scope)
        } else {
            None
        };
        let (native, first_redacted, first_unavailable) = resource_name(scope, name);
        let (hint, second_redacted, second_unavailable) = resource_name(scope, hint);
        return Callsite {
            frame: Some(FrameKey {
                script,
                native,
                hint,
                redacted: first_redacted || second_redacted,
                unavailable: first_unavailable || second_unavailable,
                eval: frame.is_eval(),
            }),
            line: u32::try_from(frame.get_line_number()).unwrap_or_default(),
            column: u32::try_from(frame.get_column()).unwrap_or_default(),
        };
    }
    Callsite::default()
}

#[op2(fast)]
pub(super) fn op_diagnostic_enabled(state: &mut OpState) -> bool {
    state.has::<ReadCollector>()
}
#[op2(nofast)]
pub(super) fn op_diagnostic_begin(
    scope: &mut v8::PinScope,
    state: &mut OpState,
) -> Result<(), JsErrorBox> {
    let collector = collector(state)?;
    collector
        .begin(internal_scripts(scope))
        .map_err(JsErrorBox::generic)
}
#[op2(nofast)]
pub(super) fn op_diagnostic_read(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    target: v8::Local<v8::String>,
    prop: v8::Local<v8::String>,
    kind: v8::Local<v8::String>,
    defined: bool,
) -> Result<(), JsErrorBox> {
    let collector = collector(state)?;
    let internal = collector.internal().map_err(JsErrorBox::generic)?;
    if prop.length() > MAX_NAME_UNITS {
        return collector
            .with(|_| Err("Diagnostic property exceeds 512 UTF-16 units".into()))
            .map_err(JsErrorBox::generic);
    }
    if target.length() > 128 || kind.length() > 9 {
        return collector
            .with(|_| Err("Invalid diagnostic read label".into()))
            .map_err(JsErrorBox::generic);
    }
    let target = target.to_rust_string_lossy(scope);
    let kind = kind.to_rust_string_lossy(scope);
    let mut units = vec![0; prop.length()];
    prop.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
    let callsite = capture(scope, &internal);
    collector
        .record(&target, units, &kind, defined, callsite)
        .map_err(JsErrorBox::generic)
}
#[op2(nofast)]
pub(super) fn op_diagnostic_fault(
    state: &mut OpState,
    #[string] _code: &str,
) -> Result<(), JsErrorBox> {
    collector(state)?.fail().map_err(JsErrorBox::generic)
}

#[cfg(test)]
#[path = "runtime_diagnostic_ops_tests.rs"]
mod tests;

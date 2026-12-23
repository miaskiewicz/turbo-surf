//! Fixed host storage operations in one authenticated document realm.
use super::*;
#[path = "storage_bridge_command.rs"]
mod command;
#[path = "storage_command_deadline.rs"]
mod deadline;
use command::{Command, Entry, Units};

fn output(value: serde_json::Value, limit: usize) -> Result<String, String> {
    let result = serde_json::to_string(&value).map_err(|error| error.to_string())?;
    if result.len() > limit {
        return Err("Storage output exceeds max_bytes".into());
    }
    Ok(result)
}
fn item_units(value: &[u16]) -> Result<Units, String> {
    if value.len() > 65536 {
        return Err("Storage output string exceeds 65536 UTF-16 units".into());
    }
    Ok(Units {
        units: value.to_vec(),
    })
}
fn export(values: &StorageEntries) -> Result<Vec<Entry>, String> {
    if values.len() > 256 {
        return Err("Storage export exceeds 256 entries".into());
    }
    if values
        .iter()
        .map(|(key, value)| key.len() + value.len())
        .sum::<usize>()
        > 131072
    {
        return Err("Storage export exceeds 131072 UTF-16 units".into());
    }
    values
        .iter()
        .map(|(key, value)| {
            Ok(Entry {
                key: item_units(key)?,
                value: item_units(value)?,
            })
        })
        .collect()
}
fn read(values: &StorageEntries, command: &Command, origin: &str) -> Result<String, String> {
    let mut result = serde_json::json!({"origin":origin,"area":command.area});
    if command.op == "storage_export" {
        result["entries"] =
            serde_json::to_value(export(values)?).map_err(|error| error.to_string())?;
    } else {
        let key = command.key_units()?;
        let value = values
            .iter()
            .find(|(name, _)| name == &key)
            .map(|(_, value)| value);
        result["found"] = serde_json::json!(value.is_some());
        if let Some(value) = value {
            result["value"] =
                serde_json::to_value(item_units(value)?).map_err(|error| error.to_string())?;
        }
    }
    output(result, command.max_bytes)
}
fn stage_one(
    values: &mut StorageEntries,
    mutations: &mut Vec<storage_events::Mutation>,
    operation: &str,
    key: Vec<u16>,
    value: Vec<u16>,
    url: &str,
) -> Result<(), String> {
    let (reply, edit) =
        dispatch_storage_command(operation, values, key, value, url.into(), 5 * 1024 * 1024)
            .map_err(|error| error.to_string())?;
    if matches!(reply, StorageReply::QuotaExceeded) {
        return Err("Storage quota exceeded".into());
    }
    if let Some((edit, mutation)) = edit {
        edit.apply(values);
        mutations.push(mutation);
    }
    Ok(())
}
fn stage(
    values: &StorageEntries,
    command: &Command,
    url: &str,
) -> Result<(StorageEntries, Vec<storage_events::Mutation>), String> {
    let replace = command.op == "storage_clear" || command.mode.as_deref() == Some("replace");
    if !replace && values.len() > 8192 {
        return Err("Storage mutation exceeds 8192 existing entries".into());
    }
    let mut staged = if replace { Vec::new() } else { values.clone() };
    let mut mutations = Vec::new();
    if replace {
        let (_, edit) = storage_clear(values, url.into());
        if let Some((_, mutation)) = edit {
            mutations.push(mutation);
        }
    }
    match command.op.as_str() {
        "storage_set" => stage_one(
            &mut staged,
            &mut mutations,
            "set",
            command.key_units()?,
            command.value_units()?,
            url,
        )?,
        "storage_import" => {
            for entry in command.entries.as_ref().ok_or("Storage entries required")? {
                stage_one(
                    &mut staged,
                    &mut mutations,
                    "set",
                    entry.key.units.clone(),
                    entry.value.units.clone(),
                    url,
                )?;
            }
        }
        _ => {}
    }
    Ok((staged, mutations))
}
#[op2]
#[string]
pub(super) fn op_storage_host(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    window: v8::Local<v8::Object>,
    #[string] source: &str,
    #[string] token: &str,
) -> Result<String, JsErrorBox> {
    let command = Command::parse(source).map_err(JsErrorBox::type_error)?;
    if !command.web() {
        return Err(JsErrorBox::type_error("Expected Web Storage command"));
    }
    let id = storage_area(
        scope,
        state,
        window,
        command.area.as_deref() == Some("session"),
        false,
    )?;
    let owner = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal storage owner"))?;
    let command_scope = checked_scope(owner, token)?;
    let origin = window_origin(scope, owner);
    let url = window_proxy::location_url(owner)
        .or_else(|| {
            owner
                .get_slot::<FrameDocumentLocation>()
                .map(|location| location.0.clone())
        })
        .unwrap_or_else(|| state.borrow::<Base>().0.clone());
    let recipients = storage_events::recipients(scope, state, Some(owner), id);
    let backing = auxiliary_storage::backing(scope, state, owner)?;
    let (result, wake) = {
        let mut areas = backing
            .0
            .lock()
            .map_err(|_| JsErrorBox::generic("Storage backing unavailable"))?;
        let StorageAreas {
            values,
            subscribers,
            ..
        } = &mut *areas;
        let values = values
            .get_mut(&id)
            .ok_or_else(|| JsErrorBox::type_error("Storage area unavailable"))?;
        if matches!(command.op.as_str(), "storage_get" | "storage_export") {
            (
                read(values, &command, &origin).map_err(JsErrorBox::generic)?,
                Vec::new(),
            )
        } else {
            let result = output(
                serde_json::json!({"origin":origin,"area":command.area,"committed":true}),
                command.max_bytes,
            )
            .map_err(JsErrorBox::generic)?;
            let (staged, mutations) = stage(values, &command, &url).map_err(JsErrorBox::generic)?;
            let wake = storage_events::commit_batch(
                state,
                recipients,
                subscribers,
                id,
                mutations,
                || {
                    command_scope.validate(token).map_err(JsErrorBox::generic)?;
                    *values = staged;
                    Ok(())
                },
            )?;
            (result, wake)
        }
    };
    for waiter in wake {
        waiter.wake();
    }
    Ok(result)
}
#[op2]
#[string]
pub(super) fn op_storage_origin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Result<String, JsErrorBox> {
    let context = platform_object_context(scope, window)?;
    if !window.strict_equals(context.global(scope).into()) {
        return Err(JsErrorBox::type_error("Illegal storage owner"));
    }
    if window_is_opaque(scope, context) {
        return Err(JsErrorBox::type_error(
            "Storage is unavailable to an opaque origin",
        ));
    }
    Ok(window_origin(scope, context))
}
#[op2]
#[string]
pub(super) fn op_storage_output(#[string] value: String, limit: u32) -> Result<String, JsErrorBox> {
    if !(512..=1048576).contains(&limit) || value.len() > limit as usize {
        return Err(JsErrorBox::range_error("Storage output exceeds max_bytes"));
    }
    Ok(value)
}
#[op2(nofast)]
pub(super) fn op_storage_data_object(value: v8::Local<v8::Value>) -> bool {
    value.is_object()
        && !value.is_proxy()
        && !value.is_function()
        && !value.is_date()
        && !value.is_map()
        && !value.is_set()
        && !value.is_array_buffer()
        && !value.is_array_buffer_view()
        && !value.is_native_error()
        && !value.is_reg_exp()
        && !value.is_promise()
}
impl PageSession {
    /// Execute one fixed command in the exact issued document, awaiting real IDB commit.
    pub async fn storage_in_document(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
    ) -> Result<String, String> {
        let admission = std::time::Instant::now();
        let inherited = self.budget_ms;
        let deadline = admission
            .checked_add(std::time::Duration::from_millis(inherited))
            .ok_or("Storage deadline overflow")?;
        let command_scope = scope_for(&mut self.rt, handle, true)?;
        let canceled = input_runs::command_cancel_flag(&self.rt.op_state().borrow());
        let lease = command_scope.issue(deadline, canceled)?;
        let token = serde_json::to_string(&lease.token()).map_err(|error| error.to_string())?;
        let command = Command::parse(source)?;
        let source = serde_json::to_string(
            &serde_json::to_string(&command).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let elapsed = admission.elapsed().as_millis();
        if elapsed >= u128::from(inherited) {
            return Err("Storage command admission exceeded its execution budget".into());
        }
        self.budget_ms = inherited - elapsed as u64;
        let result = self
            .eval_engine_in_document(
                handle,
                &format!("return __tsNs.storageBridge({source},{token});"),
            )
            .await;
        self.budget_ms = inherited;
        if result.is_err() {
            self.cleanup_storage_error(handle)?;
        }
        let result = serde_json::from_str::<String>(&result?)
            .map_err(|error| format!("Storage result transport failed: {error}"))?;
        let value: serde_json::Value = serde_json::from_str(&result)
            .map_err(|error| format!("Storage result JSON failed: {error}"))?;
        if let Some(error) = value
            .get("storage_error")
            .and_then(serde_json::Value::as_str)
        {
            return Err(error.into());
        }
        Ok(result)
    }
    fn cleanup_storage_error(&mut self, handle: &DocumentHandle) -> Result<(), String> {
        match self.cancel_storage_in_document(handle) {
            Ok(()) => Ok(()),
            Err(error) => {
                let retired = self.close_target(handle.page_id());
                if retired.is_err() {
                    self.close_in_place();
                }
                Err(format!(
                    "Storage cleanup failed: {error}; addressed Page retirement: {retired:?}"
                ))
            }
        }
    }
    /// Owner calls this after dropping a canceled storage future, before retiring its realm.
    pub fn cancel_storage_in_document(&mut self, handle: &DocumentHandle) -> Result<(), String> {
        {
            let _activation = self.rt.activation_key().enter();
            self.rt.v8_isolate().cancel_terminate_execution();
        }
        scope_for(&mut self.rt, handle, false)?.cancel();
        cancel_fixed(&mut self.rt, handle)
    }
}

struct BridgeReady;
#[op2(nofast)]
pub(super) fn op_storage_bridge_ready<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    install: bool,
) -> Result<bool, JsErrorBox> {
    let context = platform_object_context(scope, window)?;
    if !window.strict_equals(context.global(scope).into()) {
        return Err(JsErrorBox::type_error("Illegal storage owner"));
    }
    let ready = context.get_slot::<BridgeReady>().is_some();
    if install {
        context.set_slot(Rc::new(BridgeReady));
    }
    Ok(ready)
}

/// No authored callbacks run here; a terminated realm uses native IDB retirement.
pub(super) fn retire<'s>(scope: &mut v8::PinScope<'s, '_>, context: v8::Local<'s, v8::Context>) {
    if let Some(command) = context.get_slot::<deadline::CommandScope>() {
        command.cancel();
    }
    if scope.is_execution_terminating() || context.get_slot::<BridgeReady>().is_none() {
        return;
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let _ = crate::browser_env::run_engine_script(scope, "__tsNs.cancelStorageBridge();");
}

// Caller supplies only a captured private host token, never a page-provided value.
pub(super) fn validate_for_owner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    owner: v8::Local<'s, v8::Object>,
    token: &str,
) -> Result<(), JsErrorBox> {
    let context = owner
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Storage owner unavailable"))?;
    context
        .get_slot::<deadline::CommandScope>()
        .ok_or_else(|| JsErrorBox::generic("Storage command scope unavailable"))?
        .validate(token)
        .map_err(JsErrorBox::generic)
}

fn checked_scope(
    context: v8::Local<v8::Context>,
    token: &str,
) -> Result<Rc<deadline::CommandScope>, JsErrorBox> {
    let scope = context
        .get_slot::<deadline::CommandScope>()
        .ok_or_else(|| JsErrorBox::generic("Storage command scope unavailable"))?;
    scope.validate(token).map_err(JsErrorBox::generic)?;
    Ok(scope)
}
fn scope_for(
    rt: &mut OwnedRuntime,
    handle: &DocumentHandle,
    install: bool,
) -> Result<Rc<deadline::CommandScope>, String> {
    let _activation = rt.activation_key().enter();
    let selected = input_documents::resolve(rt, handle)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, selected);
    if install && context.get_slot::<deadline::CommandScope>().is_none() {
        context.set_slot(Rc::new(deadline::CommandScope::default()));
    }
    context
        .get_slot::<deadline::CommandScope>()
        .ok_or_else(|| "Storage command scope unavailable".into())
}

// Only the captured fixed cleanup runs with an independent cancellation signal.
// Keep the original atomic unchanged: previously issued leases still own it.
struct CleanupSignal<'a> {
    rt: &'a mut OwnedRuntime,
    previous: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl<'a> CleanupSignal<'a> {
    fn new(rt: &'a mut OwnedRuntime) -> Self {
        let previous = input_runs::command_cancel_flag(&rt.op_state().borrow());
        input_runs::install_cancel_flag(rt, Default::default());
        Self { rt, previous }
    }
}
impl Drop for CleanupSignal<'_> {
    fn drop(&mut self) {
        input_runs::install_cancel_flag(self.rt, self.previous.clone());
    }
}
fn cancel_fixed(rt: &mut OwnedRuntime, handle: &DocumentHandle) -> Result<(), String> {
    let _activation = rt.activation_key().enter();
    let selected = input_documents::resolve(rt, handle)?;
    let signal = CleanupSignal::new(rt);
    let watchdog = Watchdog::start(signal.rt.v8_isolate(), 100);
    let result = {
        deno_core::scope!(scope, signal.rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        v8::tc_scope!(let scope, scope);
        crate::browser_env::run_engine_script(scope, "__tsNs.cancelStorageBridge();")
            .map(|_| ())
            .ok_or_else(|| "Fixed storage cleanup failed".to_string())
    };
    let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Acquire);
    drop(watchdog);
    signal.rt.v8_isolate().cancel_terminate_execution();
    if exceeded {
        return Err("Fixed storage cleanup exceeded its bounded budget".into());
    }
    result
}

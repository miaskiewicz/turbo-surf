//! Host-selected classic scripts run once in each newly installed document realm.
use super::*;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InitScript {
    pub id: String,
    pub source: String,
    pub all_frames: bool,
}
#[derive(Default)]
pub(super) struct Scripts(pub Vec<InitScript>);
struct Applied;

pub fn validate_init_script(source: &str) -> Result<(), String> {
    if source.len() > 32768 {
        return Err("Init script exceeds 32 KiB".into());
    }
    ensure_platform();
    let source = source.to_owned();
    std::thread::spawn(move || {
        let mut runtime = JsRuntime::new(Default::default());
        deno_core::scope!(scope, runtime);
        v8::tc_scope!(let scope, scope);
        let text = v8::String::new(scope, &source).ok_or("Init source allocation failed")?;
        if v8::Script::compile(scope, text, None).is_some() {
            return Ok(());
        }
        let message = scope
            .exception()
            .map(|error| error.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "Invalid classic init script".into());
        Err(format!("Init script syntax: {message}"))
    })
    .join()
    .map_err(|_| "Init syntax worker failed".to_owned())?
}

#[op2(nofast, reentrant)]
fn op_run_session_init_scripts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Init document context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("Init document retired"));
    }
    if context.get_slot::<Applied>().is_some() {
        return Ok(());
    }
    let child = context.get_slot::<FrameParent>().is_some();
    let scripts = {
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        state
            .try_borrow::<Scripts>()
            .map(|scripts| scripts.0.clone())
            .unwrap_or_default()
    };
    context.set_slot(Rc::new(Applied));
    let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, document);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    for script in scripts
        .into_iter()
        .filter(|script| script.all_frames || !child)
    {
        let text = v8::String::new(scope, &script.source)
            .ok_or_else(|| JsErrorBox::generic("Init source allocation failed"))?;
        if v8::Script::compile(scope, text, None)
            .and_then(|script| script.run(scope))
            .is_none()
        {
            scope.reset();
            return Err(JsErrorBox::generic(format!(
                "Init script {} failed",
                script.id
            )));
        }
    }
    Ok(())
}
pub(super) fn extension() -> deno_core::Extension {
    deno_core::Extension {
        name: "turbo_surf_session_init",
        ops: std::borrow::Cow::Owned(vec![
            op_run_session_init_scripts(),
            super::diagnostic_ops::op_diagnostic_enabled(),
            super::diagnostic_ops::op_diagnostic_begin(),
            super::diagnostic_ops::op_diagnostic_read(),
            super::diagnostic_ops::op_diagnostic_fault(),
        ]),
        ..Default::default()
    }
}
impl PageSession {
    /// Replace future document hooks. This does not evaluate guest code now.
    pub fn configure_session_init_scripts(
        &mut self,
        scripts: Vec<InitScript>,
    ) -> Result<(), String> {
        validate_bounds(&scripts)?;
        self.rt.op_state().borrow_mut().put(Scripts(scripts));
        Ok(())
    }
}
pub(super) fn validate_bounds(scripts: &[InitScript]) -> Result<(), String> {
    if scripts.len() > 32
        || scripts.iter().any(|script| script.source.len() > 32768)
        || scripts
            .iter()
            .map(|script| script.source.len())
            .sum::<usize>()
            > 131072
    {
        return Err("Init scripts exceed 32 entries, 32 KiB per source or 128 KiB total".into());
    }
    Ok(())
}

// Preserve legacy setup timing; a nonempty registry stays inside the owned budget.
pub(super) fn prepare_legacy_document(
    rt: &mut OwnedRuntime,
    html: &str,
    base: &str,
    options: &PageSessionOptions,
) -> Result<(), String> {
    if !options.init_scripts.is_empty() {
        return Ok(());
    }
    let _activation = rt.activation_key().enter();
    private_infrastructure::prepare(rt, html, base)?;
    initial_hydration::begin(
        rt,
        options.initial_hydration_goal,
        options.initial_hydration_deadline,
        options.initial_hydration_budget_ms,
    )
}

// Arm the owned budget before DOM setup can enter a guest frame hook.
pub(super) async fn hydrate_initial_document(
    rt: &mut OwnedRuntime,
    html: &str,
    base: &str,
    init_script: &str,
    options: &PageSessionOptions,
    budget_ms: u64,
) -> Result<
    (
        Result<String, String>,
        async_entry_budget::EntryOutcome,
        u64,
    ),
    String,
> {
    let enforce_initial_deadline = options.window_timer_mode == WindowTimerMode::RealTime
        || options.initial_hydration_budget_ms.is_some();
    let initial_budget_ms = options
        .initial_hydration_budget_ms
        .map_or(budget_ms, |limit| limit.min(budget_ms));
    let goal = options.initial_hydration_goal;
    rt.op_state().borrow_mut().put(HydrationProgress::default());
    let execution = AsyncEntryBudget::new(
        rt.v8_isolate(),
        initial_budget_ms,
        options.initial_hydration_deadline,
    );
    rt.park();
    let key = rt.activation_key();
    let mut prepared = options.init_scripts.is_empty();
    let result = execution
        .run(
            enforce_initial_deadline,
            key.during(async {
                if !prepared {
                    private_infrastructure::prepare(rt, html, base)?;
                    initial_hydration::begin(
                        rt,
                        goal,
                        options.initial_hydration_deadline,
                        options.initial_hydration_budget_ms,
                    )?;
                    prepared = true;
                }
                hydrate_installed_document(rt, base, init_script, goal).await
            }),
        )
        .await;
    let outcome = execution.finish();
    if !prepared {
        rt.v8_isolate().cancel_terminate_execution();
        return Err(outcome.error(result.unwrap_err()));
    }
    Ok((result, outcome, initial_budget_ms))
}

#[cfg(test)]
#[path = "session_init_tests.rs"]
mod tests;

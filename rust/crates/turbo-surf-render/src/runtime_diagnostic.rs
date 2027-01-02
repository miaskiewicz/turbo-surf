//! Fresh owned diagnostic workers for classic programs and native documents.
use super::*;
#[path = "diagnostic_seed.rs"]
mod seed;
pub(crate) use seed::{ScriptRequest, Seed};
pub(crate) fn from_state(state: &OpState) -> Option<Seed> {
    state.try_borrow::<Seed>().cloned()
}
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(crate) fn run(
    context: crate::probe::ProbeContext,
    install: &str,
    canceled: Arc<AtomicBool>,
) -> Result<String, String> {
    ensure_platform();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Diagnostic runtime: {error}"))?;
    let access = context.client_hints.network_conditions().access();
    executor.block_on(turbo_surf_core::network_policy::scope(access, async move {
        run_selected(context, install, canceled)
    }))
}
fn run_selected(
    context: crate::probe::ProbeContext,
    install: &str,
    canceled: Arc<AtomicBool>,
) -> Result<String, String> {
    ready(&context, &canceled)?;
    let mut rt = make_runtime_with_storage_and_options(
        &context.url,
        &context.cookies,
        &context.ua,
        context.client_hints,
        context.storage,
        context.options,
    )?;
    host_cancel::install_initial(&mut rt, Some(canceled.clone()));
    rt.op_state().borrow_mut().put(sync_xhr::DiagnosticFence {
        deadline: context.deadline,
        canceled: canceled.clone(),
    });
    PageSession::install_event_log(&mut rt, context.event_log)?;
    let _activation = rt.activation_key().enter();
    let watchdog = Watchdog::until(rt.v8_isolate(), context.deadline);
    let result = (|| {
        if canceled.load(Ordering::Acquire) || std::time::Instant::now() >= context.deadline {
            return Err("Diagnostic canceled or deadline exceeded".into());
        }
        rt.op_state().borrow_mut().put(context.response_metadata);
        rt.op_state().borrow_mut().borrow_mut::<ResponseHeaders>().0 = context.response_headers;
        install_dom(&mut rt, &context.html, &context.url)?;
        execute_engine_script(&mut rt, install)?;
        for source in context
            .program
            .split(SCRIPT_BOUNDARY)
            .filter(|source| !source.trim().is_empty())
        {
            private_infrastructure::execute(&mut rt, source)?;
        }
        let value = execute_engine_script(&mut rt, "return __tsNs.__diagnosticProbeCollect();")?;
        let output = read_string(&mut rt, value)?;
        if output.len() > 4 * 1024 * 1024 {
            return Err("Diagnostic inventory output exceeds 4 MiB".into());
        }
        Ok(output)
    })();
    let stopped = watchdog.exceeded.load(Ordering::Acquire)
        || canceled.load(Ordering::Acquire)
        || std::time::Instant::now() >= context.deadline;
    drop(watchdog);
    rt.v8_isolate().cancel_terminate_execution();
    if stopped {
        Err("Diagnostic canceled or deadline exceeded".into())
    } else {
        result
    }
}
fn ready(context: &crate::probe::ProbeContext, canceled: &AtomicBool) -> Result<(), String> {
    if canceled.load(Ordering::Acquire) || std::time::Instant::now() >= context.deadline {
        Err("Diagnostic canceled or deadline exceeded".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "runtime_diagnostic_preflight_tests.rs"]
mod preflight_tests;

pub(crate) fn run_document(
    context: crate::probe::ProbeContext,
    install: &str,
    seed: Seed,
) -> Result<serde_json::Value, String> {
    ensure_platform();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Diagnostic runtime: {error}"))?;
    let access = context.client_hints.network_conditions().access();
    executor.block_on(turbo_surf_core::network_policy::scope(access, async move {
        run_document_selected(context, install, seed).await
    }))
}

async fn run_document_selected(
    context: crate::probe::ProbeContext,
    install: &str,
    seed: Seed,
) -> Result<serde_json::Value, String> {
    let deadline = context.deadline;
    seed.budget().check()?;
    if std::time::Instant::now() >= deadline {
        return Err("Diagnostic document deadline exceeded".into());
    }
    let mut options = context.options;
    options.initial_hydration_deadline = Some(deadline);
    options.initial_hydration_budget_ms = Some(
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis()
            .max(1) as u64,
    );
    options.fetch_favicons = false;
    let budget_ms = options.initial_hydration_budget_ms.unwrap();
    let auxiliary = AuxiliaryHostServices {
        initial_cancel: Some(seed.budget().cancel_signal()),
        bootstrap: AuxiliaryBootstrap {
            init_script: String::new(),
            engine_init_script: install.into(),
        },
        root_bootstrap: AuxiliaryBootstrap {
            init_script: String::new(),
            engine_init_script: install.into(),
        },
        ..Default::default()
    };
    let opening = Box::pin(PageSession::open_with_document_response_unfollowed(
        &context.html,
        &context.url,
        &context.cookies,
        &context.ua,
        budget_ms,
        "",
        context.client_hints,
        &context.response_headers,
        context.storage,
        context.response_metadata,
        None,
        options,
        install,
        context.event_log,
        auxiliary,
        false,
        Some(seed.clone()),
    ));
    let page = await_open(seed.budget(), deadline, opening).await?;
    // Resource queues may swallow their local errors; host fatal state wins.
    seed.budget().check()?;
    if std::time::Instant::now() >= deadline {
        return Err(seed.budget().fail("Diagnostic document deadline exceeded"));
    }
    let diagnostics = page.hydration_diagnostics().clone();
    let mut errors = seed.errors()?;
    if let Some(error) = diagnostics.open_error {
        errors.push(error);
    }
    let mut unsupported = diagnostics.unsupported_csp;
    unsupported.extend(diagnostics.unsupported_capabilities);
    if diagnostics.budget_exceeded {
        return Err(seed
            .budget()
            .fail("Diagnostic document execution budget exceeded"));
    }
    let budget = seed.budget().snapshot()?;
    if budget.sources.iter().any(|source| {
        matches!(
            source.source.kind,
            crate::diagnostic_budget::SourceKind::Module
        ) && !source.evaluated
    }) {
        unsupported.push("Module evaluation completion is not certified by graph readiness".into());
    }
    let reads = seed
        .reads()
        .snapshot(|id| seed.budget().source_ref(id).map(|source| source.id))?;
    let partial = !unsupported.is_empty() || !errors.is_empty();
    let result = serde_json::json!({"execution":"native-document","reads":reads,"sources":budget.sources,
        "budget":budget,"partial":partial,"unsupported":unsupported,"errors":errors,"completeScriptExecutionVerified":false});
    page.close();
    seed.check_deadline()?;
    Ok(result)
}

pub(crate) fn inline_ticket(
    scope: &mut v8::PinScope,
    state: &OpState,
    code: v8::Local<v8::String>,
    url: &str,
    kind: crate::diagnostic_budget::SourceKind,
) -> Result<Option<crate::diagnostic_budget::SourceTicket>, JsErrorBox> {
    let Some(seed) = from_state(state) else {
        return Ok(None);
    };
    seed.budget().check().map_err(JsErrorBox::generic)?;
    let ticket = seed
        .budget()
        .admit(kind, url)
        .map_err(JsErrorBox::generic)?;
    ticket
        .charge_decoded(code.utf8_length(scope))
        .map_err(JsErrorBox::generic)?;
    Ok(Some(ticket))
}

async fn await_open<T>(
    budget: &crate::diagnostic_budget::DiagnosticBudget,
    deadline: std::time::Instant,
    opening: std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, String>> + '_>>,
) -> Result<T, String> {
    budget.check()?;
    if std::time::Instant::now() >= deadline {
        return Err(budget.fail("Diagnostic document deadline exceeded"));
    }
    tokio::select! {
        biased;
        _=budget.cancelled()=>Err(budget.check().err().unwrap_or_else(||"Diagnostic document canceled".into())),
        result=tokio::time::timeout_at(tokio::time::Instant::from_std(deadline),opening)=>{
            // A ready open future can set fatal state in its final poll.
            budget.check()?;
            match result {
                Ok(result)=>result,
                Err(_)=>Err(budget.fail("Diagnostic document deadline exceeded")),
            }
        }
    }
}

#[cfg(test)]
#[path = "runtime_diagnostic_open_tests.rs"]
mod open_tests;

//! One fresh synchronous diagnostic document; authored HTML scripts stay inert.
use super::*;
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

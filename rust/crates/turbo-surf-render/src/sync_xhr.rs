//! The blocking load behind synchronous XMLHttpRequest (turbo-surf#138).
//!
//! `send()` on a request opened with `async = false` runs the page's ordinary
//! fetch (CSP, CORS, cookies, the HTTP cache and the blob:/data: scheme fetches)
//! to completion inside the op, so no page JavaScript, timer or event runs until
//! it returns, as in Chrome. The isolate's own event loop is the thread being
//! blocked, so the network futures register with a dedicated multi-thread runtime
//! whose worker drives their I/O and timers meanwhile.
use super::*;

/// Chrome has no timeout for a document's synchronous request; this bound keeps a
/// stalled server from wedging the isolate forever (it fails as a network error).
const SYNC_LOAD_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

fn network() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: std::sync::OnceLock<Option<tokio::runtime::Runtime>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("turbo-surf-sync-xhr")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}

#[op2]
#[serde]
pub(super) fn op_fetch_sync(
    state: Rc<RefCell<OpState>>,
    #[string] url: String,
    #[string] init_json: String,
) -> FetchOut {
    let failed = |url: String| FetchOut {
        final_url: url,
        ..Default::default()
    };
    let Some(network) = network() else {
        return failed(url);
    };
    let selected = diagnostic::from_state(&state.borrow());
    let legacy = state.borrow().try_borrow::<DiagnosticFence>().cloned();
    let _context = network.enter();
    let load = page_fetch(state, url.clone(), init_json);
    if let Some(seed) = selected {
        return deno_core::futures::executor::block_on(diagnostic_future(document_load(
            &seed,
            Box::pin(load),
        )))
        .unwrap_or_else(|| failed(url));
    }
    if let Some(fence) = legacy {
        return deno_core::futures::executor::block_on(diagnostic_future(classic_load(
            &fence,
            Box::pin(load),
        )))
        .unwrap_or_else(|| failed(url));
    }
    deno_core::futures::executor::block_on(tokio::time::timeout(SYNC_LOAD_LIMIT, load))
        .unwrap_or_else(|_| failed(url))
}

// A sync op cannot yield to reset the outer Tokio task's credits.
// Wrap all guarded waits so body work cannot starve cancel or deadline polling.
fn diagnostic_future<F: std::future::Future>(
    future: F,
) -> impl std::future::Future<Output = F::Output> {
    tokio::task::unconstrained(future)
}

#[derive(Clone)]
pub(super) struct DiagnosticFence {
    pub(super) deadline: std::time::Instant,
    pub(super) canceled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl DiagnosticFence {
    fn stopped(&self) -> bool {
        self.canceled.load(std::sync::atomic::Ordering::Acquire)
            || std::time::Instant::now() >= self.deadline
    }
    async fn canceled(&self) {
        while !self.canceled.load(std::sync::atomic::Ordering::Acquire) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}
pub(super) fn diagnostic_stopped(state: &OpState) -> bool {
    if let Some(seed) = diagnostic::from_state(state) {
        return seed.check_deadline().is_err();
    }
    state
        .try_borrow::<DiagnosticFence>()
        .is_some_and(DiagnosticFence::stopped)
}
async fn document_load<T>(
    seed: &diagnostic::Seed,
    load: std::pin::Pin<Box<dyn std::future::Future<Output = T> + '_>>,
) -> Option<T> {
    seed.check_deadline().ok()?;
    tokio::select! {
        biased;
        _=seed.budget().cancelled()=>None,
        result=tokio::time::timeout_at(tokio::time::Instant::from_std(seed.deadline()),load)=>{
            match result {
                Ok(value)=>{seed.check_deadline().ok()?;Some(value)},
                Err(_)=>{seed.budget().fail("Diagnostic document deadline exceeded");None}
            }
        }
    }
}
async fn classic_load<T>(
    fence: &DiagnosticFence,
    load: std::pin::Pin<Box<dyn std::future::Future<Output = T> + '_>>,
) -> Option<T> {
    if fence.stopped() {
        return None;
    }
    tokio::select! {
        biased;
        _=fence.canceled()=>None,
        result=tokio::time::timeout_at(tokio::time::Instant::from_std(fence.deadline),load)=>{
            if fence.stopped(){return None;}
            result.ok()
        }
    }
}
#[cfg(test)]
#[path = "sync_xhr_diagnostic_tests.rs"]
mod diagnostic_tests;

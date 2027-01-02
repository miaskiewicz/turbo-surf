//! Selected immutable input for an isolated bounded classic-program diagnostic.
use super::{aggregate, ProbeReport, RawAccess, PROBE_INSTALL};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};
use std::time::Instant;
use turbo_surf_core::request_context::ClientHints;

pub struct ProbeContext {
    pub html: String,
    pub url: String,
    pub cookies: String,
    pub ua: String,
    pub program: String,
    pub client_hints: ClientHints,
    pub response_headers: Vec<(String, String)>,
    pub storage: crate::BrowserStorage,
    pub response_metadata: crate::DocumentResponseMetadata,
    pub options: crate::PageSessionOptions,
    pub deadline: Instant,
    pub event_log: Option<crate::NetworkEventLog>,
}

struct Cancellation(Arc<AtomicBool>);
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
fn owners() -> Arc<tokio::sync::Semaphore> {
    static OWNERS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    OWNERS
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(8)))
        .clone()
}
fn csp_guard(context: &ProbeContext) -> Result<(), String> {
    let header_policy = context.response_headers.iter().any(|(name, _)| {
        name.eq_ignore_ascii_case("content-security-policy")
            || name.eq_ignore_ascii_case("content-security-policy-report-only")
    });
    let tree = turbo_dom_parser::rtdom::Tree::parse(&context.html);
    let meta_policy = tree.query_selector_all("meta").iter().any(|node| {
        tree.get_attribute(*node, "http-equiv").is_some_and(|name| {
            name.eq_ignore_ascii_case("content-security-policy")
                || name.eq_ignore_ascii_case("content-security-policy-report-only")
        })
    });
    if header_policy || meta_policy {
        Err("Bounded classic diagnostics are unavailable for CSP documents".into())
    } else {
        Ok(())
    }
}
async fn admit(
    deadline: Instant,
    owners: Arc<tokio::sync::Semaphore>,
) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        owners.acquire_owned(),
    )
    .await
    .map_err(|_| "Diagnostic deadline exceeded while queued")?
    .map_err(|_| "Diagnostic owners are unavailable".into())
}
fn validate(context: &ProbeContext) -> Result<(), String> {
    validate_common(context)?;
    csp_guard(context)
}
fn validate_common(context: &ProbeContext) -> Result<(), String> {
    let url =
        url::Url::parse(&context.url).map_err(|_| "Diagnostic requires an HTTP(S) page URL")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Diagnostic requires an HTTP(S) page URL".into());
    }
    if context.html.len() > 4 * 1024 * 1024
        || context.program.len() > 1024 * 1024
        || context.cookies.len() > 8 * 1024 * 1024
        || context.program.split(crate::SCRIPT_BOUNDARY).count() > 32
    {
        return Err("Diagnostic context exceeds its source or cookie bounds".into());
    }
    let cookies: Vec<serde_json::Value> = serde_json::from_str(&context.cookies)
        .map_err(|_| "Diagnostic cookie snapshot is malformed")?;
    if cookies.len() > 20_000
        || turbo_surf_core::cookies::CookieJar::from_storage_state(&context.cookies).size()
            != cookies.len()
    {
        return Err("Diagnostic cookie snapshot is malformed or exceeds bounds".into());
    }
    if context.options.identity.is_none() {
        return Err("Diagnostic requires an explicit selected identity".into());
    }
    if Instant::now() >= context.deadline {
        return Err("Diagnostic deadline exceeded before execution".into());
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct Inventory {
    records: Vec<RawAccess>,
    overflow: bool,
}
fn report(json: &str) -> Result<ProbeReport, String> {
    let inventory: Inventory =
        serde_json::from_str(json).map_err(|error| format!("Diagnostic inventory: {error}"))?;
    if inventory.overflow {
        return Err(
            "Diagnostic inventory exceeds its 4096-access or 512-unit property bound".into(),
        );
    }
    Ok(aggregate(inventory.records))
}

fn install() -> String {
    let source=PROBE_INSTALL.replace(
        "const log = (globalThis.__probe = []);",
        "const log = []; Object.setPrototypeOf(log, null); const __push = Array.prototype.push; const __apply = Reflect.apply; const __string = String; const __json = JSON.stringify; let __overflow = false;",
    ).replace(
        "try { log.push({ target, prop: String(prop), kind, defined }); } catch (e) {}",
        "try { const name=__string(prop); if(log.length>=4096 || name.length>512) { __overflow=true; return; } __apply(__push,log,[{__proto__:null,target,prop:name,kind,defined}]); } catch(e) { __overflow=true; }",
    );
    let source = source
        .strip_suffix("})();")
        .expect("fixed probe bootstrap suffix");
    format!("{source}\n__tsNs.__diagnosticProbeCollect=()=>__apply(__json,null,[{{__proto__:null,records:log,overflow:__overflow}}]);\n}})();")
}

/// Runs only the caller's bounded classic program once, at its selected origin.
/// HTML scripts, async work and modules are not driven by this diagnostic.
pub async fn probe_globals_with_context(context: ProbeContext) -> Result<ProbeReport, String> {
    validate(&context)?;
    let deadline = context.deadline;
    let permit = admit(deadline, owners()).await?;
    let flag = Arc::new(AtomicBool::new(false));
    let _cancel = Cancellation(flag.clone());
    let (sent, received) = tokio::sync::oneshot::channel();
    let worker_flag = flag.clone();
    let worker = std::thread::Builder::new()
        .name("surf-diagnostic".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _permit = permit;
            let result = crate::runtime::diagnostic::run(context, &install(), worker_flag);
            let _ = sent.send(result);
        })
        .map_err(|error| format!("Diagnostic owner: {error}"))?;
    let result = received.await.map_err(|_| "Diagnostic owner failed");
    tokio::task::spawn_blocking(move || worker.join())
        .await
        .map_err(|_| "Diagnostic owner join failed")?
        .map_err(|_| "Diagnostic owner failed")?;
    if flag.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err("Diagnostic canceled or deadline exceeded".into());
    }
    let result = report(&result??)?;
    if flag.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err("Diagnostic canceled or deadline exceeded".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn context() -> ProbeContext {
        ProbeContext {
            html: "<body></body>".into(),
            url: "https://origin.test/path/page".into(),
            cookies: "[]".into(),
            ua: String::new(),
            program: String::new(),
            client_hints: ClientHints::default(),
            response_headers: Vec::new(),
            storage: crate::BrowserStorage::default(),
            response_metadata: Default::default(),
            options: crate::PageSessionOptions {
                identity: Some(Arc::new(crate::RenderIdentity::default())),
                ..Default::default()
            },
            deadline: Instant::now() + std::time::Duration::from_secs(60),
            event_log: None,
        }
    }
    #[test]
    fn context_validation_rejects_bad_inputs_before_worker_admission() {
        let mut input = context();
        assert!(validate(&input).is_ok());
        for url in ["not-url", "about:blank"] {
            input.url = url.into();
            assert!(validate(&input).is_err());
        }
        input = context();
        input.cookies = "{}".into();
        assert!(validate(&input).is_err());
        input.cookies = "[{}]".into();
        assert!(validate(&input).is_err());
        input = context();
        input.options.identity = None;
        assert!(validate(&input).is_err());
        input = context();
        input.deadline = Instant::now();
        assert!(validate(&input).is_err());
        input = context();
        input.html = "x".repeat(4 * 1024 * 1024 + 1);
        assert!(validate(&input).is_err());
        input = context();
        input.program = "x".repeat(1024 * 1024 + 1);
        assert!(validate(&input).is_err());
        input = context();
        input.cookies = "x".repeat(8 * 1024 * 1024 + 1);
        assert!(validate(&input).is_err());
        input = context();
        input.program = crate::SCRIPT_BOUNDARY.repeat(32);
        assert!(validate(&input).is_err());
    }
    #[test]
    fn csp_is_unavailable_for_both_response_headers_and_native_parsed_meta() {
        for name in [
            "Content-Security-Policy",
            "content-security-policy-report-only",
        ] {
            let mut input = context();
            input
                .response_headers
                .push((name.into(), "default-src 'none'".into()));
            assert!(validate(&input).is_err());
            input = context();
            input.html = format!(r#"<meta http-equiv='{name}' content="default-src 'none'">"#);
            assert!(validate(&input).is_err());
        }
        let mut input = context();
        input.html = "<meta http-equiv='x-other' content='value'>".into();
        assert!(validate(&input).is_ok());
    }
    #[tokio::test]
    async fn owner_admission_is_bounded_and_reports_closed_owners() {
        let pool = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = admit(
            Instant::now() + std::time::Duration::from_secs(1),
            pool.clone(),
        )
        .await
        .unwrap();
        assert_eq!(pool.available_permits(), 0);
        assert!(admit(Instant::now(), pool.clone())
            .await
            .unwrap_err()
            .contains("queued"));
        drop(permit);
        assert_eq!(pool.available_permits(), 1);
        pool.close();
        assert!(
            admit(Instant::now() + std::time::Duration::from_secs(1), pool)
                .await
                .unwrap_err()
                .contains("unavailable")
        );
    }
    #[test]
    fn private_collector_does_not_publish_a_guest_log_or_dom_sink() {
        let source = install();
        assert!(!source.contains("globalThis.__probe"));
        assert!(source.contains("__tsNs.__diagnosticProbeCollect"));
        assert!(source.contains("log.length>=4096"));
        assert!(source.contains("Object.setPrototypeOf(log, null)"));
    }
    #[test]
    fn inventory_errors_and_overflow_are_not_empty_successes() {
        assert!(report("not-json").is_err());
        assert!(report(r#"{"records":[],"overflow":true}"#).is_err());
        assert!(report(r#"{"records":[{}],"overflow":false}"#).is_err());
        assert!(report(r#"{"records":[],"overflow":false}"#)
            .unwrap()
            .accesses
            .is_empty());
    }
    #[test]
    fn caller_drop_sets_only_its_owned_cancel_signal() {
        let first = Arc::new(AtomicBool::new(false));
        let second = Arc::new(AtomicBool::new(false));
        drop(Cancellation(first.clone()));
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
    }
}

#[path = "document_probe.rs"]
mod document;
pub use document::{probe_document_with_context, DocumentProbeContext};

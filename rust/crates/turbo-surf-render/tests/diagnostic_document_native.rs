//! Real document diagnostics reuse native script, module, base and CSP paths.
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::diagnostic_request::{
    DiagnosticProfileSelection, DiagnosticRequestSnapshot,
};
use turbo_surf_render::{
    probe_document_with_context, BrowserStorage, DocumentProbeContext, DocumentResponseMetadata,
    NetworkEventLog, PageSession, PageSessionOptions, ProbeContext, RenderIdentity,
};

struct Server {
    root: String,
    paths: Arc<Mutex<Vec<String>>>,
    held_entered: Arc<tokio::sync::Notify>,
    held_closed: Arc<tokio::sync::Notify>,
    owner: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.owner.abort();
    }
}
fn route(path: &str) -> (u16, &'static str, &'static str) {
    match path {
        "/effective/classic.js"=>(200,"application/javascript","navigator.vendor;"),
        "/effective/entry.mjs"=>(200,"application/javascript","import './static.mjs';import './static.mjs';navigator.userAgent;await import('./dynamic.mjs');"),
        "/effective/static.mjs"=>(200,"application/javascript","navigator.platform;"),
        "/effective/dynamic.mjs"=>(200,"application/javascript","navigator.language;"),
        "/doc/base.js"=>(200,"application/javascript","navigator.userAgent;"),
        "/effective/base.js"=>(200,"application/javascript","navigator.userAgent;"),
        "/ignored/base.js"=>(200,"application/javascript","navigator.__wrongBaseExecuted;"),
        "/allowed.js"=>(200,"application/javascript","navigator.platform;"),
        "/blocked.js"=>(200,"application/javascript","navigator.__blockedScriptExecuted;"),
        "/reported.js"=>(200,"application/javascript","navigator.vendor;"),
        _=>(404,"application/javascript","navigator.__unexpectedResponseExecuted;"),
    }
}
async fn read_path(socket: &mut tokio::net::TcpStream) -> Option<String> {
    let mut request = Vec::new();
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let mut chunk = [0; 1024];
        let read = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
        if request.len() > 16 * 1024 {
            return None;
        }
    }
    String::from_utf8_lossy(&request)
        .split_whitespace()
        .nth(1)
        .map(str::to_owned)
}
impl Server {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let observed = paths.clone();
        let held_entered = Arc::new(tokio::sync::Notify::new());
        let entered = held_entered.clone();
        let held_closed = Arc::new(tokio::sync::Notify::new());
        let closed = held_closed.clone();
        let owner = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let Some(path) = read_path(&mut socket).await else {
                    continue;
                };
                observed.lock().unwrap().push(path.clone());
                if path == "/held.mjs" {
                    entered.notify_one();
                    let mut byte = [0; 1];
                    match socket.read(&mut byte).await {
                        Ok(0) | Err(_) => closed.notify_one(),
                        Ok(_) => panic!("fixture GET had an unexpected request body"),
                    }
                    continue;
                }
                let (status, mime, body) = route(&path);
                let reason = if status == 200 { "OK" } else { "Not Found" };
                let response=format!("HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self {
            root,
            paths,
            held_entered,
            held_closed,
            owner,
        }
    }
    fn count(&self, path: &str) -> usize {
        self.paths
            .lock()
            .unwrap()
            .iter()
            .filter(|actual| actual.as_str() == path)
            .count()
    }
}
fn input(server: &Server, html: &str, headers: Vec<(String, String)>) -> DocumentProbeContext {
    let requests = DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::new(),
        DiagnosticProfileSelection::RegistryDefault,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            * 1000.,
    )
    .unwrap();
    DocumentProbeContext {
        context: ProbeContext {
            html: html.into(),
            url: format!("{}/doc/page.html", server.root),
            cookies: "[]".into(),
            ua: "Native diagnostic fixture".into(),
            program: String::new(),
            client_hints: ClientHints::default(),
            response_headers: headers,
            storage: BrowserStorage::default(),
            response_metadata: DocumentResponseMetadata::default(),
            options: PageSessionOptions {
                identity: Some(Arc::new(
                    RenderIdentity::new(Some("Native diagnostic fixture"), None).unwrap(),
                )),
                ..Default::default()
            },
            deadline: Instant::now() + Duration::from_secs(10),
            event_log: None,
        },
        requests,
    }
}
fn source_rows<'a>(report: &'a Value, property: &str, path: &str) -> Vec<&'a Value> {
    let records = report["reads"]["records"]
        .as_array()
        .expect("native read records");
    let sources = report["reads"]["sources"]
        .as_array()
        .expect("native read provenance");
    records
        .iter()
        .filter(|record| {
            if record["target"] != "navigator" || record["prop"] != property {
                return false;
            }
            sources.iter().any(|source| {
                source["id"] == record["sourceId"]
                    && source["nativeResourceName"]
                        .as_str()
                        .is_some_and(|url| url.ends_with(path))
            })
        })
        .collect()
}
fn has_read(report: &Value, property: &str) -> bool {
    report["reads"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .any(|record| record["target"] == "navigator" && record["prop"] == property)
}
fn contract(report: &Value) {
    assert_eq!(report["execution"], "native-document");
    assert_eq!(report["completeScriptExecutionVerified"], false);
    assert!(report["partial"].is_boolean());
    assert!(report["unsupported"].is_array());
    assert!(report["errors"].is_array());
    assert!(report["sources"].is_array());
    assert!(report["budget"].is_object());
}

#[tokio::test(flavor = "current_thread")]
async fn document_probe_observes_actual_classic_entry_static_and_dynamic_module_sources() {
    let server = Server::start().await;
    let html="<!doctype html><head><base href='/effective/'><script src='classic.js'></script><script type=module src='entry.mjs'></script></head><body></body>";
    let report = probe_document_with_context(input(&server, html, Vec::new()))
        .await
        .unwrap();
    contract(&report);
    for (property, path) in [
        ("vendor", "/effective/classic.js"),
        ("userAgent", "/effective/entry.mjs"),
        ("platform", "/effective/static.mjs"),
        ("language", "/effective/dynamic.mjs"),
    ] {
        assert_eq!(server.count(path), 1, "actual request: {path}");
        assert_eq!(
            source_rows(&report, property, path).len(),
            1,
            "actual source-bound read: {property} {path}: {report}"
        );
    }
    assert_eq!(server.count("/doc/classic.js"), 0);
    assert_eq!(server.count("/doc/entry.mjs"), 0);
    // Native stack provenance proves observed reads, not a fully certified Deno evaluation ledger.
    assert!(report["reads"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|source| source["attribution"].is_string()));
}

#[tokio::test(flavor = "current_thread")]
async fn document_probe_keeps_nonce_hash_and_report_only_policy_admission() {
    let server = Server::start().await;
    const HASHED: &str = "navigator.userAgent;";
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(HASHED));
    let headers = vec![(
        "Content-Security-Policy".into(),
        format!("script-src 'nonce-good' 'sha256-{hash}'"),
    )];
    let html=format!("<!doctype html><head><script nonce=good>navigator.vendor;</script><script>{HASHED}</script><script>navigator.__blockedInlineExecuted;</script><script src='/allowed.js' nonce=good></script><script src='/blocked.js'></script></head><body></body>");
    let report = probe_document_with_context(input(&server, &html, headers))
        .await
        .unwrap();
    contract(&report);
    assert!(has_read(&report, "vendor"));
    assert!(has_read(&report, "userAgent"));
    assert!(has_read(&report, "platform"));
    assert!(!has_read(&report, "__blockedInlineExecuted"));
    assert!(!has_read(&report, "__blockedScriptExecuted"));
    assert_eq!(server.count("/allowed.js"), 1);
    assert_eq!(server.count("/blocked.js"), 0);
    let headers = vec![(
        "Content-Security-Policy-Report-Only".into(),
        "script-src 'none'".into(),
    )];
    let report = probe_document_with_context(input(
        &server,
        "<script src='/reported.js'></script>",
        headers,
    ))
    .await
    .unwrap();
    contract(&report);
    assert_eq!(server.count("/reported.js"), 1);
    assert_eq!(source_rows(&report, "vendor", "/reported.js").len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn document_probe_uses_empty_and_first_of_multiple_native_base_elements() {
    for (first, expected, forbidden) in [
        ("", "/doc/base.js", "/effective/base.js"),
        ("/effective/", "/effective/base.js", "/doc/base.js"),
    ] {
        let server = Server::start().await;
        let html=format!("<!doctype html><head><base href='{first}'><base href='/ignored/'><script src='base.js'></script></head><body></body>");
        let report = probe_document_with_context(input(&server, &html, Vec::new()))
            .await
            .unwrap();
        contract(&report);
        assert_eq!(server.count(expected), 1);
        assert_eq!(server.count(forbidden), 0);
        assert_eq!(server.count("/ignored/base.js"), 0);
        assert_eq!(source_rows(&report, "userAgent", expected).len(), 1);
        assert!(!has_read(&report, "__wrongBaseExecuted"));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn document_probe_preserves_the_live_storage_owner_while_discarding_its_own_writes() {
    let server = Server::start().await;
    let url = format!("{}/doc/page.html", server.root);
    let storage = BrowserStorage::default();
    let mut owner = PageSession::open_with_document_response_and_options(
        "<body id=retained>Live</body>",
        &url,
        "",
        "Native diagnostic fixture",
        10000,
        "",
        ClientHints::default(),
        &[],
        storage.clone(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions::default(),
    )
    .await
    .unwrap();
    owner.eval("localStorage.setItem('key','live-local');sessionStorage.setItem('key','live-tab');document.cookie='owned=live; Path=/';").await.unwrap();
    let cookies = owner.cookies();
    let dom = owner.serialize();
    let storage_before=owner.eval_json_expression("({local:localStorage.getItem('key'),session:sessionStorage.getItem('key'),cookie:document.cookie})").await.unwrap();
    let mut context=input(&server,"<body><script>if(localStorage.getItem('key')!=='live-local'||sessionStorage.getItem('key')!=='live-tab')throw new Error('snapshot missing');localStorage.setItem('key','discarded');sessionStorage.setItem('key','discarded');document.cookie='owned=discarded; Path=/';document.body.setAttribute('data-copy','diagnostic');navigator.userAgent;</script></body>",Vec::new());
    context.context.storage = storage.isolated_snapshot().unwrap();
    context.context.cookies = cookies.clone();
    let report = probe_document_with_context(context).await.unwrap();
    contract(&report);
    assert!(has_read(&report, "userAgent"));
    assert_eq!(owner.cookies(), cookies);
    assert_eq!(owner.serialize(), dom);
    assert_eq!(owner.eval_json_expression("({local:localStorage.getItem('key'),session:sessionStorage.getItem('key'),cookie:document.cookie})").await.unwrap(),storage_before);
    owner.close();
}

struct Retired(Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
impl Drop for Retired {
    fn drop(&mut self) {
        if let Some(sent) = self.0.get_mut().unwrap().take() {
            let _ = sent.send(());
        }
    }
}
fn retirement() -> (NetworkEventLog, tokio::sync::oneshot::Receiver<()>) {
    let (sent, received) = tokio::sync::oneshot::channel();
    let retired = Retired(Mutex::new(Some(sent)));
    let log = NetworkEventLog::default();
    log.set_observer(Some(Arc::new(move |_| {
        let _ = &retired;
    })));
    (log, received)
}
#[tokio::test(flavor = "current_thread")]
async fn dropping_document_probe_retires_its_real_pending_socket_and_log_owner() {
    let server = Server::start().await;
    let mut context = input(
        &server,
        "<script type=module src='/held.mjs'></script>",
        Vec::new(),
    );
    let (log, retired) = retirement();
    context.context.event_log = Some(log);
    let worker = tokio::spawn(probe_document_with_context(context));
    tokio::time::timeout(Duration::from_secs(3), server.held_entered.notified())
        .await
        .expect("actual module request must start");
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(5), server.held_closed.notified())
        .await
        .expect("actual pending peer must retire before fixture shutdown");
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("diagnostic event-log owner must retire")
        .unwrap();
    let report = tokio::time::timeout(
        Duration::from_secs(3),
        probe_document_with_context(input(
            &server,
            "<script>navigator.userAgent;</script>",
            Vec::new(),
        )),
    )
    .await
    .unwrap()
    .unwrap();
    contract(&report);
    assert!(has_read(&report, "userAgent"));
}
#[tokio::test(flavor = "current_thread")]
async fn document_probe_deadline_returns_error_and_retires_actual_pending_work() {
    let server = Server::start().await;
    let mut context = input(
        &server,
        "<script type=module src='/held.mjs'></script>",
        Vec::new(),
    );
    let (log, retired) = retirement();
    context.context.event_log = Some(log);
    context.context.deadline = Instant::now() + Duration::from_secs(2);
    let worker = tokio::spawn(probe_document_with_context(context));
    tokio::time::timeout(Duration::from_secs(2), server.held_entered.notified())
        .await
        .expect("deadline fixture must enter actual request");
    let error = tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(
        error.contains("deadline") || error.contains("budget") || error.contains("timed"),
        "{error}"
    );
    tokio::time::timeout(Duration::from_secs(3), server.held_closed.notified())
        .await
        .expect("deadline must retire actual socket");
    tokio::time::timeout(Duration::from_secs(3), retired)
        .await
        .expect("deadline must retire log owner")
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn html_noscript_is_unavailable_before_source_io_and_releases_input_owner() {
    let server = Server::start().await;
    let mut context=input(&server,"<script src='/allowed.js'></script><noscript><script src='/blocked.js'></script></noscript>",Vec::new());
    let (log, retired) = retirement();
    context.context.event_log = Some(log);
    let error = probe_document_with_context(context).await.unwrap_err();
    assert!(
        error.contains("Native scripting-enabled noscript parsing is unavailable"),
        "{error}"
    );
    assert!(
        server.paths.lock().unwrap().is_empty(),
        "admission failure must precede every source request"
    );
    tokio::time::timeout(Duration::from_secs(1), retired)
        .await
        .expect("rejected input retained its observer")
        .unwrap();
    // No ancestor suppression: runtime-created noscript remains a live DOM container.
    let html = r#"<body><script>
        const node=document.createElement('noscript');document.body.appendChild(node);
        const child=document.createElement('script');child.textContent='navigator.vendor;';node.appendChild(child);
    </script></body>"#;
    let report = probe_document_with_context(input(&server, html, Vec::new()))
        .await
        .unwrap();
    contract(&report);
    assert!(has_read(&report, "vendor"), "{report}");
    assert!(server.paths.lock().unwrap().is_empty());
}

async fn rejects_guard_before_io(html: &str, expected: &str) {
    let server = Server::start().await;
    let mut context = input(&server, html, Vec::new());
    let (log, retired) = retirement();
    context.context.event_log = Some(log);
    let result = probe_document_with_context(context).await;
    let error = result
        .expect_err("unsupported owned work must be an explicit error, never a partial success");
    assert_eq!(error, expected);
    let paths = server.paths.lock().unwrap().clone();
    assert!(
        paths.is_empty(),
        "forbidden source/navigation I/O started: {paths:?}"
    );
    tokio::time::timeout(Duration::from_secs(3), retired)
        .await
        .expect("rejected diagnostic retained its owner observer")
        .unwrap();
    assert!(
        !server.owner.is_finished(),
        "origin fixture owner failed before the no-I/O assertion"
    );
}
#[tokio::test(flavor = "current_thread")]
async fn document_probe_rejects_dedicated_worker_before_source_io_and_retires_owner() {
    rejects_guard_before_io(
        "<body><script>try { new Worker('/forbidden-worker.js'); } catch (_) {}</script></body>",
        "Diagnostic worker execution is not observed",
    )
    .await;
}
#[tokio::test(flavor = "current_thread")]
async fn document_probe_rejects_parser_iframe_before_child_script_io_and_retires_owner() {
    // The existing private child bootstrap is earlier than the frame-script queue.
    rejects_guard_before_io(
        r#"<body><iframe srcdoc="<script>fetch('/forbidden-frame');</script>"></iframe></body>"#,
        "Diagnostic reads across new realms are unsupported",
    )
    .await;
}
#[tokio::test(flavor = "current_thread")]
async fn document_probe_rejects_form_navigation_before_io_and_retires_owner() {
    rejects_guard_before_io(
        "<body><form id='f' action='/forbidden-form' method='get'><input name='q' value='owned'></form><script>document.getElementById('f').submit();</script></body>",
        "Diagnostic document form navigation is unsupported",
    ).await;
}

#[tokio::test(flavor = "current_thread")]
async fn document_probe_form_refusal_survives_authored_catch() {
    rejects_guard_before_io(
        "<body><form id='f' action='/forbidden-form' method='get'></form><script>try {document.getElementById('f').submit();} catch (_) {navigator.__after_rejected_form;}</script></body>",
        "Diagnostic document form navigation is unsupported",
    ).await;
}
#[tokio::test(flavor = "current_thread")]
async fn canceled_request_submit_runs_handler_and_continues_without_form_refusal_or_io() {
    let server = Server::start().await;
    let html = r#"<body><form id='f' action='/forbidden-form'><input name='q' value='owned'></form><script>
        const form=document.getElementById('f');
        form.addEventListener('submit',event=>{event.preventDefault();navigator.__canceled_form_handler;});
        form.requestSubmit();
        navigator.__after_canceled_form;
    </script></body>"#;
    let mut context = input(&server, html, Vec::new());
    let (log, retired) = retirement();
    context.context.event_log = Some(log);
    let report = probe_document_with_context(context).await.unwrap();
    contract(&report);
    assert!(
        has_read(&report, "__canceled_form_handler"),
        "submit handler did not run: {report}"
    );
    assert!(
        has_read(&report, "__after_canceled_form"),
        "canceled submission did not return normally: {report}"
    );
    assert!(report["errors"].as_array().unwrap().is_empty(), "{report}");
    assert!(server.paths.lock().unwrap().is_empty());
    tokio::time::timeout(Duration::from_secs(3), retired)
        .await
        .expect("canceled form retained diagnostic owner")
        .unwrap();
}

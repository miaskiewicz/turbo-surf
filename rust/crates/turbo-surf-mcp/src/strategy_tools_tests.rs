use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const STATIC: &str = "<title>Useful</title><main>This is real server content. The page has useful links and enough words to read without running any script.</main>";
const SHELL: &str = "<body><div id='app'></div><script>document.getElementById('app').textContent='Actual JavaScript content now fills this page. This long passage exists only after the real script has run in the isolate.';</script></body>";
const WALL: &str = "<title>Access denied</title><body><script>document.cookie='earned=yes; Path=/';</script></body>";

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    seen: Arc<tokio::sync::Notify>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let seen = Arc::new(tokio::sync::Notify::new());
        let ready = seen.clone();
        let task = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let log = log.clone();
                let ready = ready.clone();
                children.spawn(async move {
                    let mut bytes = Vec::new();
                    let mut chunk = [0; 2048];
                    while bytes.len() < 16_384 && !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(size) = socket.read(&mut chunk).await else { return; };
                        if size == 0 { return; }
                        bytes.extend_from_slice(&chunk[..size]);
                    }
                    let request = String::from_utf8_lossy(&bytes).to_string();
                    log.lock().unwrap().push(request.clone());
                    ready.notify_one();
                    if request.starts_with("GET /slow ") { tokio::time::sleep(Duration::from_secs(30)).await; }
                    let (status, body) = fixture(&request);
                    let response = format!("HTTP/1.1 {status} Test\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = socket.write_all(response.as_bytes()).await;
                });
                while children.try_join_next().is_some() {}
            }
        });
        Self {
            base,
            requests,
            seen,
            task,
        }
    }
}
fn fixture(request: &str) -> (u16, &'static str) {
    if request.starts_with("GET /deadline-short ") {
        return (200, DIRECT_SHORT_HTML);
    }
    if request.starts_with("GET /deadline-cpu ") {
        return (200, DIRECT_CPU_HTML);
    }
    if request.starts_with("GET /probe-base ") {
        return (200, "<base href='/assets/'><body><div id=app></div><script>document.getElementById('app').textContent='The real native script fills this page with useful content even though the optional environment probe cannot certify its base URL.';</script></body>");
    }
    if request.starts_with("GET /render-limit ") {
        return (200, "<body><div id=app></div><script>var largeCanvas=document.createElement('canvas');largeCanvas.width=5000;largeCanvas.height=5000;document.body.appendChild(largeCanvas);largeCanvas.getContext('2d').fillRect(0,0,1,1);</script></body>");
    }
    if request.starts_with("GET /vendor-denied ") {
        return (
            403,
            "<title>Just a moment</title><body><p>__cf_chl pending</p><script>void 0;</script></body>",
        );
    }
    if request.starts_with("GET /shell ") {
        return (200, SHELL);
    }
    if request.starts_with("GET /gate ") && !request.contains("earned=yes") {
        return (403, WALL);
    }
    if request.starts_with("GET /denied ") {
        return (429, "<title>Busy</title><p>Slow down</p>");
    }
    (200, STATIC)
}
fn session() -> Session {
    let mut session = Session::new();
    session.strategy.probe = false;
    session
}

// Only these regressions require an actual nonbaseline implicit request UA.
async fn ordinary_compatibility_server() -> Server {
    #[cfg(feature = "impersonate")]
    {
        Server::start().await
    }
    #[cfg(not(feature = "impersonate"))]
    {
        let baseline = turbo_surf_core::fingerprint::default_profile().user_agent;
        for _ in 0..32 {
            let server = Server::start().await;
            let implicit = crate::session_profiles::selection().profile_for(&server.base);
            if implicit.user_agent != baseline {
                return server;
            }
            drop(server);
            tokio::task::yield_now().await;
        }
        panic!("No nonbaseline implicit UA at an owned loopback port after 32 tries");
    }
}

fn ordinary_compatibility_cost(result: &Value) -> usize {
    let retried = !cfg!(feature = "impersonate");
    let selection = &result["profileSelection"];
    assert_eq!(selection["committed"], false);
    assert_eq!(selection["applied"], retried);
    assert_eq!(selection["attemptedCompatibilityRetry"], retried);
    let attempts = result["attempts"].as_array().unwrap();
    assert_eq!(
        attempts
            .iter()
            .filter(|step| step["via"] == "profile-compatibility-retry")
            .count(),
        usize::from(retried)
    );
    if retried {
        assert_eq!(selection["action"], "selected");
        assert_eq!(selection["reason"], "implicit-profile-mismatch");
        assert_eq!(selection["rollback"], "no-usable-same-origin-result");
        assert_eq!(attempts[1]["ok"], false);
        assert_eq!(attempts[1]["status"], 200);
    } else {
        assert_eq!(selection["action"], "retained");
        assert_eq!(selection["reason"], "already-native-baseline");
    }
    usize::from(retried)
}

#[test]
fn config_is_atomic_and_keeps_omitted_options() {
    let mut session = session();
    configure(
        &mut session,
        &json!({"allowBrowser":true,"probe":true,"deadlineMs":120000}),
    )
    .unwrap();
    assert!(session.strategy.allow_browser && session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 120000);
    configure(&mut session, &json!({})).unwrap();
    for args in [
        json!([]),
        json!({"allowBrowser":1}),
        json!({"probe":"yes"}),
        json!({"deadlineMs":0}),
        json!({"deadlineMs":120001}),
        json!({"deadlineMs":1.1}),
        json!({"deadlineMs":null}),
        json!({"allowBrowser":false,"probe":false,"deadlineMs":"2"}),
    ] {
        assert!(configure(&mut session, &args).is_err(), "{args}");
        assert!(session.strategy.allow_browser && session.strategy.probe);
        assert_eq!(session.strategy.deadline_ms, 120000);
    }
    configure(
        &mut session,
        &json!({"allowBrowser":false,"probe":false,"deadlineMs":1}),
    )
    .unwrap();
    assert!(!session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 1);
}

#[test]
fn guards_restore_mode_solver_and_temporary_settings() {
    let mut session = session();
    session.mode = "fast".into();
    session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
        "unused".into(),
    )));
    {
        let mut guard = Navigation::enter(
            &mut session,
            "no-js",
            true,
            Some(Settings {
                allow_browser: true,
                probe: true,
                deadline_ms: 3,
            }),
        );
        assert!(guard.solver.is_none());
        assert_eq!(guard.mode, "no-js");
        assert!(guard.strategy.allow_browser);
        guard.strategy.last = Some(json!({"kept":true}));
    }
    assert_eq!(session.mode, "fast");
    assert_eq!(session.solver.as_ref().unwrap().name(), "browser");
    assert!(!session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 30000);
    assert_eq!(session.strategy.last, Some(json!({"kept":true})));
    {
        let guard = Navigation::enter(&mut session, "auto", false, None);
        assert!(guard.solver.is_some());
    }
    assert_eq!(session.mode, "fast");
    let mut empty = self::session();
    {
        let _guard = Navigation::enter(&mut empty, "no-js", true, None);
    }
    assert!(empty.solver.is_none());
}

#[test]
fn target_validation_rejects_invalid_or_credential_urls() {
    let mut session = session();
    session.url = "https://example.test/path".into();
    assert_eq!(url(&session, &json!({})).unwrap(), session.url);
    for args in [
        json!({"url":1}),
        json!({"url":""}),
        json!({"url":"ftp://example.test/"}),
        json!({"url":"https://user:secret@example.test/"}),
        json!({"url":format!("https://example.test/{}", "x".repeat(16384))}),
    ] {
        assert!(url(&session, &args).is_err(), "{args}");
    }
    assert_eq!(
        url(&session, &json!({"url":"https://example.test"})).unwrap(),
        "https://example.test/"
    );
}

#[test]
fn diagnostic_and_probe_output_have_explicit_bounds() {
    assert_eq!(error_text(&"é".repeat(600)).chars().count(), 512);
    assert!(reads(json!({}))["accesses"].is_null());
    let mut entries = vec![json!("navigator.userAgent"); 130];
    entries[0] = json!("x".repeat(1025));
    let report = reads(json!({"accesses":entries,"shim_needed":["navigator.missing"]}));
    assert_eq!(report["accesses"].as_array().unwrap().len(), 128);
    assert_eq!(report["accesses"][0], json!({"truncated":true}));
    assert_eq!(report["shim_needed"], json!(["navigator.missing"]));
    let deadline = tokio::time::Instant::now();
    assert!(remaining_ms(deadline - Duration::from_secs(1)).is_err());
    assert_eq!(
        remaining_ms(deadline + Duration::from_secs(240)).unwrap(),
        120000
    );
    assert!(remaining_ms(deadline + Duration::from_secs(1)).unwrap() <= 1000);
}

#[test]
fn cookie_stamp_is_order_independent_and_detects_value_changes() {
    let mut first = session();
    let mut second = session();
    first.jar.add("a", "1", "example.test", "/", None);
    first.jar.add("b", "2", "example.test", "/", None);
    second.jar.add("b", "2", "example.test", "/", None);
    second.jar.add("a", "1", "example.test", "/", None);
    assert_eq!(
        cookie_stamp(&first).unwrap(),
        cookie_stamp(&second).unwrap()
    );
    second.jar.add("a", "3", "example.test", "/", None);
    assert_ne!(
        cookie_stamp(&first).unwrap(),
        cookie_stamp(&second).unwrap()
    );
    second.jar.add(
        "huge",
        &"x".repeat(8 * 1024 * 1024),
        "example.test",
        "/",
        None,
    );
    assert!(cookie_stamp(&second).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn static_fetch_returns_evidence_without_running_scripts_or_browser() {
    let server = Server::start().await;
    let mut session = session();
    session.mode = "secure".into();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/static", server.base)}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "fetch");
    assert_eq!(result["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(session.mode, "secure");
    assert!(result["environmentReads"].is_null());
    assert_eq!(session.strategy.last, Some(result));
    assert!(crate::serialize_doc(session.tree().unwrap()).contains("real server content"));
}

#[tokio::test(flavor = "current_thread")]
async fn actual_render_fills_shell_and_reports_js_requirement() {
    let server = ordinary_compatibility_server().await;
    let mut session = session();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/shell", server.base)}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "render", "{result}");
    assert_eq!(result["signals"]["js_required"], true);
    assert!(crate::serialize_doc(session.tree().unwrap()).contains("Actual JavaScript content"));
    assert_eq!(
        result["attempts"][1 + ordinary_compatibility_cost(&result)]["via"],
        "render"
    );
    assert!(!session.strategy.allow_browser);
}

#[tokio::test(flavor = "current_thread")]
async fn browserless_cookie_is_replayed_natively_and_kept_in_same_jar() {
    let server = Server::start().await;
    let mut session = session();
    session
        .headers
        .insert("x-session-proof".into(), "kept".into());
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/gate", server.base)}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "fetch", "{result}");
    assert_eq!(result["signals"]["initialFetch"]["status"], 403);
    assert_eq!(result["signals"]["nativeReplay"]["status"], 200);
    assert!(session
        .jar
        .cookie_header(&format!("{}/gate", server.base), now_ms())
        .contains("earned=yes"));
    let requests = server.requests.lock().unwrap();
    let gate = requests
        .iter()
        .filter(|request| request.starts_with("GET /gate "))
        .collect::<Vec<_>>();
    assert_eq!(gate.len(), 2, "{requests:?}");
    assert!(gate[1].contains("earned=yes"));
    assert!(gate.iter().all(|request| request
        .to_ascii_lowercase()
        .contains("x-session-proof: kept")));
}

#[tokio::test(flavor = "current_thread")]
async fn denial_never_launches_browser_without_opt_in() {
    let server = Server::start().await;
    let mut session = session();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/denied", server.base)}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "blocked", "{result}");
    assert_eq!(result["attempts"][1]["attempted"], false);
    assert_eq!(result["escalation"]["automaticProviderCall"], false);
    assert_eq!(result["signals"]["js_required"], false);
}

#[tokio::test(flavor = "current_thread")]
async fn empty_render_never_becomes_fake_js_success() {
    let mut session = session();
    session.load(
        "http://127.0.0.1/",
        "<body><div id=app></div><script>void 0;</script></body>",
    );
    let (_, result) = after_fetch(&mut session, 200).await.unwrap();
    assert_eq!(result["mode"], "undetermined", "{result}");
    assert_eq!(result["signals"]["js_required"], false);
    assert_eq!(result["attempts"][1]["ok"], false);
}

#[tokio::test(flavor = "current_thread")]
async fn actual_probe_reports_environment_reads_without_cookie_values() {
    let mut session = session();
    session.strategy.probe = true;
    session.load("http://127.0.0.1/", "<body><div id=app></div><script>navigator.userAgent; navigator.notARealThing;</script></body>");
    let (_, result) = after_fetch(&mut session, 200).await.unwrap();
    assert!(
        result["environmentReads"]["accesses"]
            .to_string()
            .contains("userAgent"),
        "{result}"
    );
    assert!(
        result["environmentReads"]["shim_needed"]
            .to_string()
            .contains("notARealThing"),
        "{result}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn timeout_and_dropped_navigation_restore_caller_options() {
    let server = Server::start().await;
    let mut session = session();
    session.mode = "fast".into();
    let args = json!({"url":format!("{}/slow", server.base),"deadlineMs":25,"allowBrowser":true,"probe":true});
    let error = detect(&mut session, &args).await.unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert_eq!(session.mode, "fast");
    assert!(!session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 30000);
    let server = Server::start().await;
    let args = json!({"url":format!("{}/slow", server.base),"allowBrowser":true});
    {
        let operation = detect(&mut session, &args);
        tokio::pin!(operation);
        tokio::select! {
            result = &mut operation => panic!("slow fixture finished early: {result:?}"),
            () = server.seen.notified() => {}
        }
    }
    assert_eq!(session.mode, "fast");
    assert!(!session.strategy.allow_browser && !session.strategy.probe);
}

#[tokio::test(flavor = "current_thread")]
async fn independent_sessions_keep_modes_options_and_decisions_apart() {
    let server = Server::start().await;
    let mut first = session();
    let second = session();
    let result = detect(
        &mut first,
        &json!({"url":format!("{}/static", server.base),"allowBrowser":true}),
    )
    .await
    .unwrap();
    assert_eq!(result["sidecarOptIn"], true);
    assert!(!first.strategy.allow_browser && !second.strategy.allow_browser);
    assert!(second.strategy.last.is_none());
    assert!(second.url.is_empty() && second.jar.size() == 0);
    assert!(first.strategy.last.is_some());
}

#[test]
fn live_response_status_and_new_replay_override_older_block_evidence() {
    let mut session = session();
    assert!(inspect(&session, 200).is_err());
    session.load("https://example.test/", STATIC);
    assert!(inspect(&session, 0).is_err());
    let usable = inspect(&session, 200).unwrap();
    let mut blocked = usable.clone();
    blocked.status = 403;
    blocked.denied = true;
    blocked.meaningful_text_chars = 0;
    blocked.content_elements = 0;
    let mut flow = Flow {
        fetched: blocked,
        rendered: None,
        replayed: Some(usable),
        steps: vec![],
        env: None,
    };
    assert!(flow.usable());
    assert_eq!(flow.decision().mode, Mode::Fetch);
    let mut empty = flow.replayed.take().unwrap();
    empty.meaningful_text_chars = 0;
    empty.content_elements = 0;
    empty.scripts = 0;
    flow.replayed = Some(empty);
    assert_eq!(flow.decision().mode, Mode::Undetermined);
    assert_eq!(status(&session, 429), 429);
    session.last_render_navigation_count = 1;
    session.response_metadata.status = 201;
    assert_eq!(status(&session, 429), 201);
}

#[tokio::test(flavor = "current_thread")]
async fn opted_in_but_unprovisioned_browser_remains_an_honest_failure() {
    let server = Server::start().await;
    let mut session = session();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/denied", server.base),"allowBrowser":true}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "blocked", "{result}");
    assert_eq!(result["attempts"][1]["attempted"], true);
    assert_eq!(result["attempts"][1]["ok"], false);
    assert!(result["attempts"][1].get("error").is_some());
    assert_eq!(result["escalation"]["automaticProviderCall"], false);
}

#[tokio::test(flavor = "current_thread")]
async fn retained_recon_keeps_live_ui_and_commits_cookie_delta_to_native_owner() {
    let server = Server::start().await;
    let mut session = session();
    let ui = format!("{}/ui", server.base);
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":ui,"html":"<main id=kept>Retained UI stays here</main>"}),
    )
    .await
    .unwrap();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/gate", server.base)}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "fetch", "{result}");
    assert_eq!(session.url, ui);
    let html = crate::call_tool(&mut session, "latest_dom", &json!({}))
        .await
        .unwrap();
    assert!(html.as_str().unwrap().contains("Retained UI stays here"));
    crate::call_tool(&mut session, "evaluate", &json!({"script":"if(!document.cookie.includes('earned=yes'))throw Error('native cookie delta missing');true"})).await.unwrap();
    session.refresh_live_state().await.unwrap();
    assert!(session
        .jar
        .cookie_header(&ui, now_ms())
        .contains("earned=yes"));
    assert!(session.strategy.last.is_some());
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn native_document_probe_supports_base_while_real_render_supplies_js_content() {
    let server = ordinary_compatibility_server().await;
    let mut session = session();
    let selected = format!("{}/probe-base", server.base);
    let result = detect(&mut session, &json!({"url":selected,"probe":true}))
        .await
        .unwrap();
    assert_eq!(result["mode"], "render", "{result}");
    assert_eq!(
        result["signals"]["initialFetch"]["meaningful_text_chars"],
        0
    );
    assert_eq!(result["signals"]["js_required"], true);
    assert_eq!(
        result["environmentReads"]["execution"], "native-document",
        "{result}"
    );
    assert_eq!(
        result["environmentReadContext"]["snapshot"]["execution"],
        "native-document"
    );
    assert_eq!(
        result["environmentReadContext"]["samePageOriginAndFingerprint"],
        true
    );
    assert_eq!(
        result["environmentReadContext"]["completeScriptExecutionVerified"],
        false
    );
    let attempts = result["attempts"].as_array().unwrap();
    assert!(
        attempts.iter().all(|step| step["via"] != "probe"),
        "successful probe must not become an error step: {attempts:?}"
    );
    let rendered = attempts
        .iter()
        .find(|step| step["via"] == "render")
        .unwrap();
    assert_eq!(rendered["ok"], true);
    assert!(attempts.iter().all(|step| step["via"] != "browser"));
    assert!(crate::serialize_doc(session.tree().unwrap())
        .contains("The real native script fills this page"));
    assert!(!session.sidecar.configured());
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /probe-base "))
            .count(),
        1 + ordinary_compatibility_cost(&result)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_canvas_capture_limit_is_reported_as_render_failure_without_fake_content() {
    let server = ordinary_compatibility_server().await;
    let mut session = session();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/render-limit",server.base),"probe":false}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "undetermined", "{result}");
    assert_eq!(result["signals"]["js_required"], false);
    assert!(result["signals"]["rendered"].is_null());
    let attempts = result["attempts"].as_array().unwrap();
    let failure = attempts
        .iter()
        .find(|step| step["via"] == "render")
        .unwrap();
    assert_eq!(failure["ok"], false);
    let error = failure["error"].as_str().unwrap();
    assert!(
        error.contains("64 MiB") && error.contains("before rasterization"),
        "{error}"
    );
    assert!(attempts.iter().all(|step| step["via"] != "browser"));
    assert!(session.tree().unwrap().query_selector("canvas").is_none());
    assert!(session.canvases.is_empty());
    assert!(!session.sidecar.configured());
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /render-limit "))
            .count(),
        1 + ordinary_compatibility_cost(&result)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn vendor_denial_with_opt_in_but_no_browser_reports_the_actual_failed_attempt() {
    let server = Server::start().await;
    let mut session = session();
    // Lock caller identity so the test exercises only the sidecar failure
    // path; the denial-driven profile swap is covered separately below.
    session.ua = Some("fixed-test-client".into());
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/vendor-denied",server.base),"allowBrowser":true,"probe":false}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "blocked", "{result}");
    assert_eq!(result["signals"]["initialFetch"]["status"], 403);
    assert_eq!(
        result["signals"]["initialFetch"]["vendors"],
        json!(["cloudflare"])
    );
    assert_eq!(result["solver"], "cloudflare");
    let attempts = result["attempts"].as_array().unwrap();
    let render = attempts
        .iter()
        .position(|step| step["via"] == "render")
        .unwrap();
    let browser_index = attempts
        .iter()
        .position(|step| step["via"] == "browser")
        .unwrap();
    assert!(render < browser_index);
    assert_eq!(attempts[render]["ok"], false);
    let browser = &attempts[browser_index];
    assert_eq!(browser["attempted"], true);
    assert_eq!(browser["ok"], false);
    assert!(
        browser["error"]
            .as_str()
            .unwrap()
            .contains("not provisioned"),
        "{browser}"
    );
    assert!(result["signals"]["nativeReplay"].is_null());
    assert_eq!(result["escalation"]["automaticProviderCall"], false);
    assert!(!session.sidecar.configured());
    assert_eq!(session.jar.size(), 0);
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /vendor-denied "))
            .count(),
        1
    );
}

#[tokio::test(flavor = "current_thread")]
async fn denied_vendor_with_identity_drift_retries_native_baseline_before_render() {
    let server = ordinary_compatibility_server().await;
    let mut session = session();
    let result = detect(
        &mut session,
        &json!({"url":format!("{}/vendor-denied",server.base),"allowBrowser":false,"probe":false}),
    )
    .await
    .unwrap();
    assert_eq!(result["mode"], "blocked", "{result}");
    assert_eq!(result["signals"]["initialFetch"]["status"], 403);
    let selection = &result["profileSelection"];
    // The implicit profile drifted off the native baseline, so the denial
    // ladder tried one baseline replay before falling through.
    let retried = !cfg!(feature = "impersonate");
    if retried {
        assert_eq!(selection["action"], "selected");
        assert_eq!(selection["reason"], "denial-with-identity-drift");
        assert_eq!(selection["applied"], true);
        assert_eq!(selection["attemptedCompatibilityRetry"], true);
        assert_eq!(selection["committed"], false);
        assert_eq!(selection["rollback"], "access-control-not-compatibility");
        let attempts = result["attempts"].as_array().unwrap();
        let retry = attempts
            .iter()
            .find(|step| step["via"] == "profile-compatibility-retry")
            .expect("profile-compatibility-retry step present");
        assert_eq!(retry["ok"], false);
        assert_eq!(retry["status"], 403);
    } else {
        // With impersonate, the implicit profile already matches the native
        // baseline, so the swap has nothing to try.
        assert_eq!(selection["action"], "retained");
    }
    assert!(!session.sidecar.configured());
    assert_eq!(session.jar.size(), 0);
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /vendor-denied "))
            .count(),
        1 + usize::from(retried)
    );
}

fn flow(session: &Session) -> Flow {
    Flow {
        fetched: inspect(session, 200).unwrap(),
        rendered: None,
        replayed: None,
        steps: Vec::new(),
        env: None,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn actual_probe_context_metadata_survives_strategy_projection_without_claiming_full_execution(
) {
    let mut session = session();
    session.strategy.probe = true;
    session.ua = Some("ContextRequestAgent".into());
    session.fingerprint = r#"{"userAgent":"ContextNavigatorAgent"}"#.into();
    session.load(
        "https://context.test/final/page",
        "<script>navigator.userAgent;</script>",
    );
    let mut collected = flow(&session);
    probe(
        &mut session,
        &mut collected,
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await;
    let result = output(&session, collected).unwrap();
    let context = &result["environmentReadContext"];
    assert_eq!(context["samePageOriginAndFingerprint"], true, "{result}");
    assert_eq!(context["completeScriptExecutionVerified"], false);
    assert_eq!(context["bindingTime"], "diagnostic admission");
    assert_eq!(context["snapshot"], result["environmentReads"]["context"]);
    assert_eq!(
        context["snapshot"]["url"],
        "https://context.test/final/page"
    );
    assert_eq!(
        context["snapshot"]["identity"]["effectiveNavigatorUA"],
        "ContextNavigatorAgent"
    );
    assert_eq!(
        context["snapshot"]["identity"]["requestUA"],
        "ContextRequestAgent"
    );
    assert_eq!(result["environmentReads"]["bounded"], true);
    assert!(result["environmentReads"]["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["prop"] == "userAgent"));
    for metadata in [
        Value::Null,
        json!({"execution":"other"}),
        json!({"execution":"bounded-classic-program","cookieEffects":"imported"}),
        json!({"execution":"bounded-classic-program","cookieEffects":"isolated-discarded","liveStateImported":true}),
    ] {
        let mut partial = flow(&session);
        partial.env = Some(reads(json!({"context":metadata})));
        let result = output(&session, partial).unwrap();
        assert_eq!(
            result["environmentReadContext"]["samePageOriginAndFingerprint"],
            false
        );
        assert_eq!(result["environmentReadContext"]["snapshot"], metadata);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn expired_navigation_deadline_is_not_replaced_with_a_fresh_diagnostic_budget() {
    let server = Server::start().await;
    let mut session = session();
    session.strategy.probe = true;
    session.strategy.deadline_ms = 120_000;
    session.load(
        &format!("{}/selected/page", server.base),
        "<script src=/never></script>",
    );
    let mut collected = flow(&session);
    probe(
        &mut session,
        &mut collected,
        tokio::time::Instant::now() - Duration::from_secs(1),
    )
    .await;
    assert!(collected.env.is_none());
    assert_eq!(collected.steps.len(), 1);
    assert_eq!(collected.steps[0]["via"], "probe");
    assert_eq!(collected.steps[0]["ok"], false);
    assert!(collected.steps[0]["error"]
        .as_str()
        .unwrap()
        .contains("deadline"));
    assert!(server.requests.lock().unwrap().is_empty());
    assert!(session.requests.is_empty());
    assert_eq!(session.jar.size(), 0);
    assert_eq!(session.strategy.deadline_ms, 120_000);
}

struct NoLaunchSolver(Arc<std::sync::atomic::AtomicUsize>);
#[async_trait::async_trait]
impl turbo_surf_core::challenge::ChallengeSolver for NoLaunchSolver {
    async fn solve(
        &self,
        _challenge: &turbo_surf_core::challenge::Challenge,
        _context: &turbo_surf_core::challenge::SolveContext,
    ) -> Result<turbo_surf_core::challenge::SolvedToken, turbo_surf_core::challenge::SolveError>
    {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(turbo_surf_core::challenge::SolveError::Http(
            "quiet navigation entered its configured solver".into(),
        ))
    }
    fn name(&self) -> &'static str {
        "no-launch-control"
    }
}

#[tokio::test(flavor = "current_thread")]
async fn quiet_navigation_never_enters_the_configured_solver_and_restores_its_registration() {
    let server = Server::start().await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut session = session();
    session.mode = "secure".into();
    session.solver = Some(Box::new(NoLaunchSolver(calls.clone())));
    {
        let mut quiet = Navigation::enter(&mut session, "no-js", true, None);
        let response = quiet
            .goto(&format!("{}/vendor-denied", server.base))
            .await
            .unwrap();
        assert_eq!(response["status"], 403);
        assert!(quiet.solver.is_none());
        assert_eq!(quiet.mode, "no-js");
    }
    assert_eq!(session.mode, "secure");
    assert_eq!(session.solver.as_ref().unwrap().name(), "no-launch-control");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(!session.sidecar.configured());
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    assert!(server.requests.lock().unwrap()[0].starts_with("GET /vendor-denied "));
}

#[tokio::test(flavor = "current_thread")]
async fn expired_probe_cannot_admit_a_new_native_render_or_cookie_write() {
    const MARKED:&str="<body><main id=app></main><script>document.cookie='render_entered=yes; Path=/';document.getElementById('app').textContent='This actual native script fills the selected page with usable content and a real visible cookie. The expired path must never run this program.';</script></body>";
    let server = Server::start().await;
    let url = format!("{}/admission", server.base);
    let mut control = session();
    control.strategy.probe = true;
    control.load(&url, MARKED);
    let mut control_flow = flow(&control);
    browserless(
        &mut control,
        &mut control_flow,
        200,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert!(
        control
            .jar
            .cookie_header(&url, now_ms())
            .contains("render_entered=yes"),
        "positive control must really enter native rendering"
    );
    assert!(control_flow.rendered.as_ref().is_some_and(Signals::usable));
    let mut expired = session();
    expired.strategy.probe = true;
    expired.load(&url, MARKED);
    let before_html = crate::serialize_doc(expired.tree().unwrap());
    let before_cookies = expired.jar.storage_state();
    let before_history = expired.dom_history.len();
    let mut collected = flow(&expired);
    let error = browserless(
        &mut expired,
        &mut collected,
        200,
        tokio::time::Instant::now() - Duration::from_secs(1),
    )
    .await
    .unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert!(collected.rendered.is_none());
    assert_eq!(collected.steps.len(), 1);
    assert_eq!(collected.steps[0]["via"], "probe");
    assert_eq!(collected.steps[0]["ok"], false);
    assert!(collected.steps[0]["error"]
        .as_str()
        .unwrap()
        .contains("deadline"));
    assert_eq!(expired.jar.storage_state(), before_cookies);
    assert_eq!(crate::serialize_doc(expired.tree().unwrap()), before_html);
    assert_eq!(expired.dom_history.len(), before_history);
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn expired_replay_is_rejected_before_navigation_or_http_admission() {
    let server = Server::start().await;
    let mut session = session();
    session.mode = "auto".into();
    session.load(
        &format!("{}/replay", server.base),
        "<main>Existing selected DOM</main>",
    );
    let before = crate::serialize_doc(session.tree().unwrap());
    let mut collected = flow(&session);
    let error = plain_replay(
        &mut session,
        &mut collected,
        tokio::time::Instant::now() - Duration::from_secs(1),
    )
    .await
    .unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert_eq!(session.mode, "auto");
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), before);
    assert!(session.requests.is_empty());
    assert!(server.requests.lock().unwrap().is_empty());
    assert!(collected.steps.is_empty());
    assert!(collected.replayed.is_none());
}

const DIRECT_SHORT_TEXT: &str =
    "Actual ordinary short script content was made by the native renderer. This controlled page has enough useful visible text to finish without a second HTTP replay.";
const DIRECT_SHORT_HTML: &str = r#"<body><main id=app></main><script>
document.cookie = 'short_control=yes; Path=/';
document.getElementById('app').textContent = 'Actual ordinary short script content was made by the native renderer. This controlled page has enough useful visible text to finish without a second HTTP replay.';
</script></body>"#;
const DIRECT_CPU_HTML: &str = r#"<body><main id=app></main><script>
const until = performance.now() + 350;
while (performance.now() < until) {}
document.cookie = 'late_cpu_write=yes; Path=/';
document.getElementById('app').textContent = 'Late ordinary CPU content must never commit after the absolute navigation deadline.';
</script></body>"#;

fn direct_deadline_session(url: &str, html: &str) -> Session {
    let mut selected = session();
    selected.ua = Some(turbo_surf_core::fingerprint::default_profile().user_agent);
    selected.load(url, html);
    selected
}

#[tokio::test(flavor = "current_thread")]
async fn ordinary_cpu_render_obeys_absolute_deadline_without_late_cookie_or_dom_commit() {
    // Prove the same normal render path works and warm cold host setup before the short clock.
    let server = Server::start().await;
    let short_url = format!("{}/deadline-short", server.base);
    let cpu_url = format!("{}/deadline-cpu", server.base);
    let mut control = direct_deadline_session(&short_url, DIRECT_SHORT_HTML);
    let mut completed = flow(&control);
    browserless(
        &mut control,
        &mut completed,
        200,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert!(
        completed.rendered.as_ref().is_some_and(Signals::usable),
        "warm control must be usable: steps={:?}; rendered={:?}; html={}",
        completed.steps,
        completed.rendered,
        crate::serialize_doc(control.tree().unwrap())
    );
    let tree = control.tree().unwrap();
    assert_eq!(
        tree.text_content(tree.query_selector("#app").unwrap()),
        DIRECT_SHORT_TEXT
    );
    assert!(control
        .jar
        .cookie_header(&short_url, now_ms())
        .contains("short_control=yes"));
    drop(control);

    let mut selected = direct_deadline_session(&cpu_url, DIRECT_CPU_HTML);
    assert!(!selected.strategy.probe);
    selected
        .jar
        .set_from_response(&cpu_url, &["before=kept; Path=/".into()], now_ms());
    let before_html = crate::serialize_doc(selected.tree().unwrap());
    let before_cookies = selected.jar.storage_state();
    let before_history = selected.dom_history.len();
    let mut collected = flow(&selected);
    let started = tokio::time::Instant::now();
    let outcome = browserless(
        &mut selected,
        &mut collected,
        200,
        started + Duration::from_millis(100),
    )
    .await;
    let elapsed = started.elapsed();
    let requests = server.requests.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .all(|request| request.starts_with("GET /deadline-short ")
                || request.starts_with("GET /deadline-cpu ")),
        "only the owned fixture paths are allowed: {requests:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "ordinary render exceeded the broad hang bound: {elapsed:?}; outcome={outcome:?}"
    );
    assert!(outcome.is_err(), "ordinary CPU render exceeded its absolute deadline but returned {outcome:?}; elapsed={elapsed:?}; cookies={}; html={}", selected.jar.storage_state(), crate::serialize_doc(selected.tree().unwrap()));
    let error = outcome.unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert_eq!(selected.jar.storage_state(), before_cookies, "{error}");
    assert_eq!(
        crate::serialize_doc(selected.tree().unwrap()),
        before_html,
        "{error}"
    );
    assert_eq!(selected.dom_history.len(), before_history);
    assert!(collected.rendered.is_none());
    assert_eq!(selected.url, cpu_url);
}

#[tokio::test(flavor = "current_thread")]
async fn already_expired_ordinary_render_rejects_before_native_entry() {
    let server = Server::start().await;
    let cpu_url = format!("{}/deadline-cpu", server.base);
    let mut selected = direct_deadline_session(&cpu_url, DIRECT_CPU_HTML);
    let before_html = crate::serialize_doc(selected.tree().unwrap());
    let before_cookies = selected.jar.storage_state();
    let mut collected = flow(&selected);
    let error = browserless(
        &mut selected,
        &mut collected,
        200,
        tokio::time::Instant::now() - Duration::from_secs(1),
    )
    .await
    .unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert_eq!(selected.jar.storage_state(), before_cookies);
    assert_eq!(crate::serialize_doc(selected.tree().unwrap()), before_html);
    assert!(selected.dom_history.is_empty());
    assert!(collected.rendered.is_none() && collected.steps.is_empty());
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn verdict_cache_records_per_host_and_rejects_expired_or_invalid_targets() {
    let server = ordinary_compatibility_server().await;
    let mut session = session();
    let url = format!("{}/vendor-denied", server.base);
    let fresh = verdict(&session, &json!({"url": &url})).unwrap();
    assert_eq!(fresh["cached"], false);
    let detected = detect(
        &mut session,
        &json!({"url": &url, "allowBrowser": false, "probe": false}),
    )
    .await
    .unwrap();
    assert_eq!(detected["mode"], "blocked");
    let cached = verdict(&session, &json!({})).unwrap();
    assert_eq!(cached["cached"], true);
    assert!(cached["ageMs"].as_u64().unwrap() <= cached["ttlMs"].as_u64().unwrap());
    assert_eq!(cached["origin"].as_str().unwrap(), {
        let parsed = url::Url::parse(&url).unwrap();
        parsed.origin().ascii_serialization()
    });
    assert_eq!(cached["recommendation"]["mode"], "blocked");
    let other = verdict(
        &session,
        &json!({"url": "https://nowhere.test/different-host"}),
    )
    .unwrap();
    assert_eq!(other["cached"], false);
    // Rejects document addresses and non-HTTP(S) URLs.
    for args in [
        json!({"url": "file:///etc/passwd"}),
        json!({"url": "https://user:pw@h.test/"}),
        json!({"target": "root"}),
        json!({"url": 2}),
        json!([]),
    ] {
        assert!(verdict(&session, &args).is_err(), "{args}");
    }
}

#[test]
fn verdict_cache_evicts_expired_entries_and_caps_capacity() {
    let mut state = State::default();
    // Expired entry is dropped on rewrite via the retain pass in store_verdict.
    state.verdicts.insert(
        "https://stale.test".into(),
        Verdict {
            captured_at: tokio::time::Instant::now()
                .into_std()
                .checked_sub(VERDICT_TTL + Duration::from_secs(1))
                .unwrap(),
            recommendation: json!({}),
        },
    );
    store_verdict(
        &mut state,
        "https://fresh.test".into(),
        json!({"mode": "fetch"}),
    );
    assert!(!state.verdicts.contains_key("https://stale.test"));
    assert!(state.verdicts.contains_key("https://fresh.test"));
    // Capacity evicts the oldest live entry when the cache is full.
    for i in 0..VERDICT_CAPACITY {
        store_verdict(
            &mut state,
            format!("https://host{i}.test"),
            json!({"mode": "fetch", "i": i}),
        );
    }
    assert_eq!(state.verdicts.len(), VERDICT_CAPACITY);
    store_verdict(
        &mut state,
        "https://overflow.test".into(),
        json!({"mode": "fetch"}),
    );
    assert_eq!(state.verdicts.len(), VERDICT_CAPACITY);
    assert!(state.verdicts.contains_key("https://overflow.test"));
}

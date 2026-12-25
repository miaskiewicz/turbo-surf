use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    ready: Arc<tokio::sync::Notify>,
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
        let logged = requests.clone();
        let ready = Arc::new(tokio::sync::Notify::new());
        let received = ready.clone();
        let task = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let logged = logged.clone();
                let received = received.clone();
                children.spawn(async move {
                    let mut bytes = Vec::new();
                    let mut chunk = [0; 2048];
                    while bytes.len() < 16384 && !bytes.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        let Ok(size) = socket.read(&mut chunk).await else { return; };
                        if size == 0 { return; }
                        bytes.extend_from_slice(&chunk[..size]);
                    }
                    let request = String::from_utf8_lossy(&bytes).to_string();
                    logged.lock().unwrap().push(request.clone());
                    received.notify_one();
                    if request.starts_with("GET /slow ") { tokio::time::sleep(Duration::from_secs(30)).await; }
                    let (status, mime, body) = response(&request);
                    let head = format!("HTTP/1.1 {status} Test\r\nContent-Type: {mime}\r\nSet-Cookie: from_script=server; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
                while children.try_join_next().is_some() {}
            }
        });
        Self {
            base,
            requests,
            ready,
            task,
        }
    }
}
fn response(request: &str) -> (u16, &'static str, Vec<u8>) {
    if request.starts_with("GET /huge ") {
        return (200, "text/javascript", vec![b'x'; MAX_SOURCE + 100]);
    }
    if request.starts_with("GET /wide ") {
        let text = format!("//{}", "\u{0800}".repeat(MAX_SOURCE / 3 + 10));
        let bytes = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        return (200, "text/javascript; charset=utf-16le", bytes);
    }
    if request.starts_with("GET /missing ") {
        return (404, "text/javascript", b"not found".to_vec());
    }
    (
        200,
        "text/javascript",
        b"navigator.userAgent;document.cookie='probe_guest=not_imported';".to_vec(),
    )
}
fn loaded(url: &str, html: &str) -> Session {
    let mut session = Session::new();
    session.load(url, html);
    session
}
fn fetched(status: u16, mime: &str, headers: Vec<(String, String)>) -> FetchResult {
    FetchResult {
        html: String::new(),
        body_bytes: vec![],
        headers,
        final_url: "https://example.test/a.js".into(),
        status,
        status_text: String::new(),
        redirected: false,
        content_type: mime.into(),
    }
}

#[test]
fn executable_type_filters_keep_data_blocks_inert() {
    let tree = Tree::parse("<script></script><script type=''></script><script type='text/javascript'></script><script language='JavaScript1.5'></script><script type='application/json' src='/never'></script><script type='importmap'></script><script nomodule src='/never'></script><script language='vbscript'></script><script type='' language=vbscript></script>");
    let prepared = plan(&tree, "https://example.test/").unwrap();
    assert_eq!(prepared.scripts.len(), 5);
    for mime in [
        "text/javascript",
        "application/javascript",
        "application/ecmascript",
        "text/ecmascript",
        "application/x-javascript",
        "application/x-ecmascript",
        "text/jscript",
        "text/livescript",
        "text/javascript1.0",
        "text/javascript1.1",
        "text/javascript1.2",
        "text/javascript1.3",
        "text/javascript1.4",
        "text/javascript1.5",
        "text/x-javascript",
        "text/x-ecmascript",
    ] {
        assert!(javascript_mime(mime), "{mime}");
    }
    assert!(javascript_mime(" TEXT/JAVASCRIPT "));
    assert!(!javascript_mime("application/json"));
    let module = Tree::parse("<script type='MODULE'>import './a.js';</script>");
    assert!(plan(&module, "https://example.test/")
        .unwrap_err()
        .contains("module"));
}

#[test]
fn template_scripts_and_nomodule_never_enter_probe_source() {
    let tree = Tree::parse("<template><script src='/never'>forbidden()</script><script type=module>export default 1</script></template><script nomodule>forbidden()</script><script>navigator.userAgent</script>");
    let prepared = plan(&tree, "https://example.test/").unwrap();
    assert_eq!(prepared.scripts.len(), 1);
    assert!(matches!(&prepared.scripts[0],Source::Inline(code) if code == "navigator.userAgent"));
    let depth = format!(
        "{}<script>1</script>{}",
        "<div>".repeat(MAX_ANCESTRY + 10),
        "</div>".repeat(MAX_ANCESTRY + 10)
    );
    let deep = Tree::parse(&depth);
    assert!(plan(&deep, "https://example.test/")
        .unwrap_err()
        .contains("ancestor"));
}

#[test]
fn planning_reserves_all_inline_bytes_and_boundaries_before_network() {
    let html = "<script src='/a.js'></script><script>navigator.language</script>";
    let prepared = plan(&Tree::parse(html), "https://example.test/root").unwrap();
    let suffix = "\n//# sourceURL=https://example.test/a.js";
    assert_eq!(
        prepared.reserved,
        suffix.len() + "navigator.language".len() + turbo_surf_render::SCRIPT_BOUNDARY.len()
    );
    assert_eq!(prepared.scripts.len(), 2);
    for source in [
        "",
        "data:text/javascript,1",
        "javascript:1",
        "http://[bad",
        "https://example.test/",
    ] {
        let result = external("invalid base", source);
        assert_eq!(result.is_ok(), source == "https://example.test/");
    }
    assert!(external("https://example.test/", &format!("/{}", "x".repeat(16384))).is_err());
    let mut bytes = MAX_SOURCE;
    assert!(reserve(&mut bytes, 1).is_err());
    assert_eq!(bytes, MAX_SOURCE);
    let mut overflow = usize::MAX;
    assert!(reserve(&mut overflow, 1).is_err());
}

#[test]
fn response_checks_follow_status_and_nosniff_mime_rules() {
    for code in [200, 299] {
        response_allowed(&fetched(code, "text/javascript", vec![])).unwrap();
    }
    for code in [199, 300, 404] {
        assert!(response_allowed(&fetched(code, "text/javascript", vec![])).is_err());
    }
    for mime in ["image/png", "audio/wav", "video/mp4", "text/csv"] {
        assert!(
            response_allowed(&fetched(200, mime, vec![])).is_err(),
            "{mime}"
        );
    }
    response_allowed(&fetched(200, "text/plain", vec![])).unwrap();
    response_allowed(&fetched(
        200,
        " TEXT/JAVASCRIPT; charset=utf-8",
        vec![("X-Content-Type-Options".into(), " NoSniff, extra".into())],
    ))
    .unwrap();
    assert!(response_allowed(&fetched(
        200,
        "text/plain",
        vec![("X-Content-Type-Options".into(), " NoSniff, extra".into())]
    ))
    .is_err());
    response_allowed(&fetched(
        200,
        "text/plain",
        vec![("x-content-type-options".into(), "other, nosniff".into())],
    ))
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn real_external_probe_keeps_headers_cookies_and_diagnostic_guest_state_separate() {
    let server = Server::start().await;
    let mut session = loaded(
        &format!("{}/page", server.base),
        "<script>navigator.notARealProbeProperty;</script><script src=/ok></script>",
    );
    session
        .headers
        .insert("x-probe-proof".into(), "same-session".into());
    session.ua = Some("ScopedProbeAgent".into());
    session.jar.add("seed", "yes", "127.0.0.1", "/", None);
    let report = probe(&mut session).await.unwrap();
    let accesses = report["accesses"].as_array().unwrap();
    assert!(accesses.contains(&serde_json::json!({"target":"navigator","prop":"userAgent", "kind":"get","defined":true,"count":1})), "{report}");
    assert!(accesses.contains(&serde_json::json!({"target":"navigator","prop":"notARealProbeProperty", "kind":"get","defined":false,"count":1})), "{report}");
    assert_eq!(
        report["shim_needed"],
        serde_json::json!(["navigator.notARealProbeProperty"]),
        "{report}"
    );
    let rows = server.requests.lock().unwrap();
    assert_eq!(rows.len(), 1);
    let headers = rows[0].to_ascii_lowercase();
    assert!(
        headers.contains("x-probe-proof: same-session")
            && headers.contains("user-agent: scopedprobeagent")
            && headers.contains("seed=yes"),
        "{headers}"
    );
    let cookies = session
        .jar
        .cookie_header(&session.url, crate::sidecar_tools::now_ms());
    assert!(cookies.contains("from_script=server"));
    assert!(!cookies.contains("probe_guest"));
    assert!(!report.to_string().contains("server") && !report.to_string().contains("seed=yes"));
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_count_and_inline_limits_stop_before_any_fetch() {
    let server = Server::start().await;
    for html in [
        "<script src='/ok'></script>".repeat(MAX_SCRIPTS + 1),
        format!(
            "<script src=/ok></script><script>{}</script>",
            "x".repeat(MAX_SOURCE + 1)
        ),
    ] {
        let mut session = loaded(&server.base, &html);
        assert!(probe(&mut session).await.is_err());
    }
    assert!(server.requests.lock().unwrap().is_empty());
    let mut session = loaded(&server.base, &"<script></script>".repeat(MAX_SCRIPTS));
    let prepared = plan(session.tree().unwrap(), &session.url).unwrap();
    assert_eq!(prepared.scripts.len(), MAX_SCRIPTS);
    let source = program(&mut session, prepared).await.unwrap();
    assert_eq!(
        source,
        turbo_surf_render::SCRIPT_BOUNDARY.repeat(MAX_SCRIPTS - 1)
    );
    // PROBE_INSTALL records its own setup. A separate document gives a fresh
    // bootstrap-only control rather than rewrapping the cached probe runtime.
    let bootstrap = serde_json::to_value(
        turbo_surf_render::probe_globals("<p>Fresh empty guest control</p>", "").unwrap(),
    )
    .unwrap();
    assert!(bootstrap["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["target"] == "Proxy"
            && row["kind"] == "construct"
            && row["count"].as_u64().is_some_and(|count| count > 0)));
    let report = probe(&mut session).await.unwrap();
    assert_eq!(
        report, bootstrap,
        "empty guest scripts must add no reads to bootstrap activity"
    );
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn exhausted_remaining_budget_stops_before_next_script_request() {
    let server = Server::start().await;
    let suffix_len = format!("\n//# sourceURL={}/ok", server.base).len();
    let size = MAX_SOURCE - suffix_len - turbo_surf_render::SCRIPT_BOUNDARY.len();
    let html = format!(
        "<script>{}</script><script src=/ok></script>",
        "x".repeat(size)
    );
    let mut session = loaded(&server.base, &html);
    let error = probe(&mut session).await.unwrap_err();
    assert!(error.contains("before fetch"), "{error}");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn raw_and_decoded_oversize_scripts_cannot_append_or_fetch_following_source() {
    let server = Server::start().await;
    for path in ["/huge", "/wide"] {
        let html = format!("<script src='{path}'></script><script src='/never'></script>");
        let mut session = loaded(&server.base, &html);
        let error = probe(&mut session).await.unwrap_err();
        assert!(
            error.contains("maxBytes") || error.contains("aggregate"),
            "{error}"
        );
    }
    let rows = server.requests.lock().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.starts_with("GET /never ")));
}

#[tokio::test(flavor = "current_thread")]
async fn failed_script_status_is_an_error_instead_of_partial_success() {
    let server = Server::start().await;
    let mut session = loaded(
        &server.base,
        "<script src='/missing'></script><script src='/never'></script>",
    );
    let error = probe(&mut session).await.unwrap_err();
    assert!(error.contains("HTTP 404"), "{error}");
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn domain_and_offline_authority_reject_external_probe_before_network() {
    let server = Server::start().await;
    let mut session = loaded(&server.base, "<script src=/ok></script>");
    crate::network_config::apply(
        &mut session,
        &serde_json::json!({"allowedHosts":["allowed.invalid"]}),
    )
    .unwrap();
    let error = probe(&mut session).await.unwrap_err();
    assert!(error.contains("DOMAIN_NOT_ALLOWED"), "{error}");
    let mut offline = loaded(&server.base, "<script src=/ok></script>");
    offline.client_hints.set_offline(true);
    assert!(probe(&mut offline)
        .await
        .unwrap_err()
        .to_ascii_lowercase()
        .contains("offline"));
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn timed_out_or_dropped_probe_does_not_start_later_requests() {
    let server = Server::start().await;
    let mut session = loaded(
        &server.base,
        "<script src=/slow></script><script src=/never></script>",
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(25), probe(&mut session))
            .await
            .is_err()
    );
    let server = Server::start().await;
    session.load(
        &server.base,
        "<script src=/slow></script><script src=/never></script>",
    );
    {
        let work = probe(&mut session);
        tokio::pin!(work);
        tokio::select! {
            result = &mut work => panic!("Slow script ended early: {result:?}"),
            () = server.ready.notified() => {}
        }
    }
    tokio::task::yield_now().await;
    let rows = server.requests.lock().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].starts_with("GET /slow "));
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_empty_and_oversize_documents_produce_explicit_diagnostics() {
    let mut session = Session::new();
    assert!(probe(&mut session).await.is_err());
    session.load(
        "https://example.test/",
        &format!("<p>{}</p>", "x".repeat(MAX_HTML + 1)),
    );
    assert!(probe(&mut session).await.unwrap_err().contains("4 MiB"));
    session.load("https://example.test/", "<script src=''></script>");
    assert!(probe(&mut session).await.unwrap_err().contains("nonempty"));
    session.load(
        "https://example.test/",
        "<script type=module>export default 1</script>",
    );
    assert!(probe(&mut session).await.unwrap_err().contains("module"));
}

#[tokio::test(flavor = "current_thread")]
async fn base_elements_never_make_probe_guess_a_different_script_resource() {
    let server = Server::start().await;
    for base in [
        "<base>",
        "<base href='/assets/'>",
        "<base href='https://other.invalid/'>",
    ] {
        let mut session = loaded(&server.base, &format!("{base}<script src=app.js></script>"));
        session.response_headers.push((
            "Content-Security-Policy".into(),
            "base-uri 'self'; script-src 'self'".into(),
        ));
        let error = probe(&mut session).await.unwrap_err();
        assert!(error.contains("base") && error.contains("CSP"), "{error}");
        assert!(session.requests.is_empty());
    }
    assert!(server.requests.lock().unwrap().is_empty());
}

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
    assert!(
        !cookies.contains("from_script=server"),
        "diagnostic source response cookies must stay isolated"
    );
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
    let mut snapshot = snapshot::capture(
        &session,
        crate::serialize_doc(session.tree().unwrap()),
        &prepared,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let source = program(&mut snapshot, prepared).await.unwrap();
    assert_eq!(
        source,
        turbo_surf_render::SCRIPT_BOUNDARY.repeat(MAX_SCRIPTS - 1)
    );
    // Compare two fresh selected-context runs without guest reads.
    let mut control = loaded(&server.base, "<p>Fresh empty guest control</p>");
    let bootstrap = probe(&mut control).await.unwrap();
    let report = probe(&mut session).await.unwrap();
    assert_eq!(
        report["accesses"], bootstrap["accesses"],
        "empty scripts must add no observed reads"
    );
    assert_eq!(report["shim_needed"], bootstrap["shim_needed"]);
    assert_eq!(report["context"]["execution"], "bounded-classic-program");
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
        let base_error = probe(&mut session).await.unwrap_err();
        assert!(base_error.contains("base element"), "{base_error}");
        assert!(session.requests.is_empty());
        session.response_headers.push((
            "Content-Security-Policy".into(),
            "base-uri 'self'; script-src 'self'".into(),
        ));
        let policy_error = probe(&mut session).await.unwrap_err();
        assert!(policy_error.contains("CSP documents"), "{policy_error}");
        assert!(session.requests.is_empty());
    }
    assert!(server.requests.lock().unwrap().is_empty());
}

fn has_read(report: &Value, name: &str) -> bool {
    report["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["target"] == "navigator" && row["prop"] == name && row["kind"] == "get")
}

#[tokio::test(flavor = "current_thread")]
async fn actual_origin_cookie_storage_and_identity_match_normal_render_without_importing_probe_writes(
) {
    let server = Server::start().await;
    let url = format!("{}/account/page", server.base);
    let mut session = loaded(&url, "<body></body>");
    session.ua = Some("SelectedRequestAgent".into());
    session.fingerprint = r#"{"userAgent":"SelectedNavigatorAgent","platform":"SnapshotOS","languages":["fr-FR"],"locale":"fr-FR"}"#.into();
    session
        .browsing_storage
        .configure_emulation(r#"{"locale":"de-DE"}"#)
        .unwrap();
    session.jar.set_from_response(
        &url,
        &[
            "visible=one; Path=/account".into(),
            "hidden=private-secret; HttpOnly; Path=/".into(),
            "wrong_path=private-path; Path=/elsewhere".into(),
            "expired=old; Max-Age=0; Path=/".into(),
        ],
        crate::sidecar_tools::now_ms(),
    );
    session
        .jar
        .add("foreign", "private-foreign", "other.test", "/", None);
    let normal = session.render_script("<body></body>", &url,
        "localStorage.setItem('local','selected');sessionStorage.setItem('tab','selected');document.body.setAttribute('data-ua',navigator.userAgent);document.body.setAttribute('data-platform',navigator.platform);document.body.setAttribute('data-language',navigator.language);document.body.setAttribute('data-cookie',document.cookie);").await.unwrap();
    assert!(
        normal.contains("data-ua=\"SelectedNavigatorAgent\"")
            && normal.contains("data-platform=\"SnapshotOS\"")
            && normal.contains("data-language=\"de-DE\""),
        "{normal}"
    );
    assert!(
        normal.contains("visible=one")
            && !normal.contains("private-secret")
            && !normal.contains("private-path")
            && !normal.contains("private-foreign"),
        "{normal}"
    );
    let script = format!(
        r#"<body><script>
if(location.href==={}&&location.origin==={}&&document.URL==={}&&document.cookie.includes('visible=one')&&!document.cookie.includes('hidden=')&&!document.cookie.includes('wrong_path=')&&!document.cookie.includes('expired=')&&!document.cookie.includes('foreign='))navigator.selectedOriginCookieProof;
if(localStorage.getItem('local')==='selected'&&sessionStorage.getItem('tab')==='selected')navigator.selectedStorageProof;
if(navigator.userAgent==='SelectedNavigatorAgent'&&navigator.platform==='SnapshotOS'&&navigator.language==='de-DE'&&navigator.languages[0]==='de-DE')navigator.selectedIdentityProof;
document.cookie='probe_write=discarded; Path=/';localStorage.setItem('local','diagnostic');sessionStorage.setItem('tab','diagnostic');
</script></body>"#,
        serde_json::json!(url),
        serde_json::json!(server.base),
        serde_json::json!(url)
    );
    session.load(&url, &script);
    let cookie_before = session.jar.storage_state();
    let storage_before = session.browsing_storage.local_storage_state().unwrap();
    let html_before = crate::serialize_doc(session.tree().unwrap());
    let report = probe(&mut session).await.unwrap();
    for name in [
        "selectedOriginCookieProof",
        "selectedStorageProof",
        "selectedIdentityProof",
    ] {
        assert!(has_read(&report, name), "missing {name}: {report}");
    }
    assert_eq!(session.jar.storage_state(), cookie_before);
    assert_eq!(
        session.browsing_storage.local_storage_state().unwrap(),
        storage_before
    );
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), html_before);
    assert_eq!(session.url, url);
    assert_eq!(report["context"]["url"], url);
    assert_eq!(report["context"]["cookieEffects"], "isolated-discarded");
    assert_eq!(
        report["context"]["identity"]["fieldSources"]["languages"],
        "context-locale"
    );
    assert!(!report.to_string().contains("private-secret"));
    let after = session.render_script("<body></body>", &url, "document.body.setAttribute('data-tab',sessionStorage.getItem('tab'));document.body.setAttribute('data-local',localStorage.getItem('local'));").await.unwrap();
    assert!(
        after.contains("data-tab=\"selected\"") && after.contains("data-local=\"selected\""),
        "{after}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn named_probe_dispatch_keeps_two_selected_identities_and_jars_isolated_when_interleaved() {
    let mut root = Session::new();
    for (name, ua, navigator_ua) in [
        ("first", "RequestOne", "NavigatorOne"),
        ("second", "RequestTwo", "NavigatorTwo"),
    ] {
        let url = format!("https://{name}.test/account/page");
        let html = format!(
            "<script>if(navigator.userAgent==={}&&document.cookie==={})navigator.{}Proof;</script>",
            serde_json::json!(navigator_ua),
            serde_json::json!(format!("selected={name}")),
            name
        );
        let mut session = loaded(&url, &html);
        session.ua = Some(ua.into());
        session.fingerprint = serde_json::json!({"userAgent":navigator_ua}).to_string();
        session
            .jar
            .add("selected", name, &format!("{name}.test"), "/", None);
        let normal = session
            .render_script(
                "<body></body>",
                &url,
                "document.body.setAttribute('data-ua',navigator.userAgent)",
            )
            .await
            .unwrap();
        assert!(
            normal.contains(&format!("data-ua=\"{navigator_ua}\"")),
            "{normal}"
        );
        root.named_sessions.insert(name.into(), session);
    }
    for name in ["first", "second", "first"] {
        let report = crate::call_tool(
            &mut root,
            "probe",
            &serde_json::json!({"session_name":name}),
        )
        .await
        .unwrap();
        assert!(has_read(&report, &format!("{name}Proof")), "{report}");
        let other = if name == "first" { "second" } else { "first" };
        assert!(!has_read(&report, &format!("{other}Proof")), "{report}");
        assert_eq!(
            report["context"]["url"],
            format!("https://{name}.test/account/page")
        );
    }
    assert!(root.tree.is_none() && root.jar.size() == 0);
}

#[tokio::test(flavor = "current_thread")]
async fn csp_and_identity_admission_fail_before_any_source_request_or_execution() {
    let server = Server::start().await;
    for header in [
        "Content-Security-Policy",
        "CONTENT-SECURITY-POLICY-REPORT-ONLY",
    ] {
        let mut session = loaded(&server.base, "<script src=/ok></script>");
        session
            .response_headers
            .push((header.into(), "script-src 'none'".into()));
        assert!(probe(&mut session).await.unwrap_err().contains("CSP"));
    }
    for equiv in [
        " content-security-policy ",
        "CONTENT-SECURITY-POLICY-REPORT-ONLY",
    ] {
        let mut session = loaded(&server.base, &format!("<meta http-equiv='{equiv}' content=\"script-src 'none'\"><script src=/ok></script>"));
        assert!(probe(&mut session).await.unwrap_err().contains("CSP"));
    }
    let mut invalid = loaded(&server.base, "<script src=/ok></script>");
    invalid.fingerprint = r#"{"userAgent":42}"#.into();
    assert!(probe(&mut invalid).await.is_err());
    assert!(server.requests.lock().unwrap().is_empty());
    assert_eq!(invalid.jar.size(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn source_snapshot_deadline_and_missing_seed_fail_without_live_or_network_changes() {
    let server = Server::start().await;
    let session = loaded(&server.base, "<script src=/ok></script>");
    let plan = plan(session.tree().unwrap(), &session.url).unwrap();
    let mut context = snapshot::capture(
        &session,
        crate::serialize_doc(session.tree().unwrap()),
        &plan,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    assert!(
        fetch_script(&mut context, &format!("{}/ok", server.base), 0)
            .await
            .unwrap_err()
            .contains("before fetch")
    );
    assert!(
        fetch_script(&mut context, &format!("{}/unplanned", server.base), 1)
            .await
            .unwrap_err()
            .contains("snapshot")
    );
    context.deadline = Instant::now();
    assert!(
        fetch_script(&mut context, &format!("{}/ok", server.base), 1)
            .await
            .unwrap_err()
            .contains("deadline")
    );
    assert!(probe_until(&session, Instant::now())
        .await
        .unwrap_err()
        .contains("deadline"));
    assert!(server.requests.lock().unwrap().is_empty());
    assert!(session.requests.is_empty());
}

struct SourcePeer(Option<tokio::task::JoinHandle<()>>);
impl Drop for SourcePeer {
    fn drop(&mut self) {
        if let Some(peer) = self.0.take() {
            peer.abort();
        }
    }
}
impl SourcePeer {
    async fn finish(mut self) {
        let mut peer = self.0.take().unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), &mut peer).await;
        if result.is_err() {
            peer.abort();
            let _ = peer.await;
            panic!("diagnostic source did not close after cancellation");
        }
        result.unwrap().unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_probe_after_real_source_entry_closes_socket_while_selected_session_stays_alive() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (entered, ready) = tokio::sync::oneshot::channel();
    let peer = SourcePeer(Some(tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            assert!(head.len() < 16_384);
            head.push(socket.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("GET /held HTTP/1.1\r\n"), "{head}");
        entered.send(()).unwrap();
        let mut byte = [0];
        assert!(
            matches!(socket.read(&mut byte).await, Ok(0)),
            "source cancellation did not produce clean EOF"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err(),
            "canceled probe started a later source"
        );
    })));
    let mut session = loaded(
        &format!("{base}/page"),
        "<script src=/held></script><script src=/never></script>",
    );
    session.jar.add("seed", "selected", "127.0.0.1", "/", None);
    let cookies = session.jar.storage_state();
    let html = crate::serialize_doc(session.tree().unwrap());
    {
        let work = probe(&mut session);
        tokio::pin!(work);
        tokio::select! {
            result = &mut work => panic!("held source ended before cancellation: {result:?}"),
            result = ready => result.unwrap(),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("source entry deadline"),
        }
    }
    peer.finish().await;
    assert_eq!(session.jar.storage_state(), cookies);
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), html);
    assert!(session.requests.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn unset_identity_uses_registry_defaults_in_normal_render_and_selected_diagnostic() {
    let expected = turbo_surf_core::fingerprint::default_profile().user_agent;
    let url = "https://registry.test/page";
    let html = format!(
        "<script>if(navigator.userAgent==={})navigator.registryIdentityProof;</script>",
        serde_json::json!(expected)
    );
    let mut session = loaded(url, &html);
    let normal = session
        .render_script(
            "<body></body>",
            url,
            "document.body.setAttribute('data-ua',navigator.userAgent)",
        )
        .await
        .unwrap();
    assert!(
        normal.contains(&format!("data-ua=\"{expected}\"")),
        "{normal}"
    );
    let report = probe(&mut session).await.unwrap();
    assert!(has_read(&report, "registryIdentityProof"), "{report}");
    assert_eq!(
        report["context"]["identity"]["effectiveNavigatorUA"],
        expected
    );
    assert_eq!(report["context"]["identity"]["globalOverrides"], "excluded");
}

#[tokio::test(flavor = "current_thread")]
async fn selected_analysis_program_rejects_oversize_and_original_document_policy_before_execution()
{
    let mut session = loaded("https://analysis.test/page", "<body></body>");
    assert!(probe_program(&session, "", &"x".repeat(MAX_SOURCE + 1))
        .await
        .unwrap_err()
        .contains("budget"));
    assert!(probe_program(&session, &"x".repeat(MAX_HTML + 1), "")
        .await
        .unwrap_err()
        .contains("budget"));
    session.load(
        "https://analysis.test/page",
        "<meta http-equiv=content-security-policy content=\"script-src 'none'\">",
    );
    assert!(
        probe_program(&session, "<body>analysis</body>", "navigator.userAgent")
            .await
            .unwrap_err()
            .contains("CSP")
    );
    assert!(session.requests.is_empty());
}

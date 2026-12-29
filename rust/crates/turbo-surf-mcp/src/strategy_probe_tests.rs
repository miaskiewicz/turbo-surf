use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Server {
    base: String,
    rows: Arc<Mutex<Vec<String>>>,
    errors: Arc<Mutex<Vec<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
impl Server {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let rows = Arc::new(Mutex::new(Vec::new()));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let logged = rows.clone();
        let failed = errors.clone();
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _=&mut stopped=>break,
                    accepted=listener.accept()=>{
                        let (mut socket,_)=accepted.unwrap();let logged=logged.clone();
                        children.spawn(async move {
                            let mut bytes=Vec::new();
                            while !bytes.ends_with(b"\r\n\r\n") { if bytes.len()>16_384{return Err("fixture head bound".into());}bytes.push(socket.read_u8().await.map_err(|error|error.to_string())?); }
                            let request=String::from_utf8(bytes).map_err(|error|error.to_string())?;logged.lock().unwrap().push(request.clone());
                            let (status,mime,extra,body)=response(&request);
                            let reply=format!("HTTP/1.1 {status} Test\r\nContent-Type: {mime}\r\n{extra}Set-Cookie: from_script=isolated; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            socket.write_all(reply.as_bytes()).await.map_err(|error|error.to_string())?;Ok::<_,String>(())
                        });
                    }
                }
            }
            while let Some(joined) = children.join_next().await {
                match joined {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => failed.lock().unwrap().push(error),
                    Err(error) => failed.lock().unwrap().push(error.to_string()),
                }
            }
        });
        Self {
            base,
            rows,
            errors,
            stop: Some(stop),
            task: Some(task),
        }
    }
    async fn finish(mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        let mut task = self.task.take().unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
        if result.is_err() {
            task.abort();
            let _ = task.await;
            panic!("fixture join deadline");
        }
        result.unwrap().unwrap();
        let errors = self.errors.lock().unwrap().clone();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
fn response(request: &str) -> (u16, &'static str, &'static str, &'static str) {
    let path = request.split_ascii_whitespace().nth(1).unwrap();
    match path {
        "/assets/classic.js" | "/nav/classic.js" => (
            200,
            "text/javascript",
            "",
            "navigator.classicDocumentProof;document.cookie='guest=discarded; Path=/';",
        ),
        "/assets/module.js" => (
            200,
            "text/javascript",
            "",
            "import './dep.js';navigator.entryModuleProof;",
        ),
        "/assets/dep.js" => (
            200,
            "text/javascript",
            "",
            "navigator.importModuleProof;export const value=1;",
        ),
        "/bad-mime.js" => (
            200,
            "text/plain",
            "X-Content-Type-Options: nosniff\r\n",
            "navigator.forbiddenMimeProof;",
        ),
        _ => (
            404,
            "text/javascript",
            "",
            "navigator.forbiddenMissingProof;",
        ),
    }
}
fn loaded(url: &str, html: &str) -> Session {
    let mut session = Session::new();
    session.load(url, html);
    session
}
fn has_read(report: &Value, name: &str) -> bool {
    report["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["target"] == "navigator" && row["prop"] == name)
}

#[tokio::test(flavor = "current_thread")]
async fn native_document_probes_classic_and_imported_modules_under_effective_base_and_csp() {
    let server = Server::start().await;
    let url = format!("{}/nav/page", server.base);
    let mut session=loaded(&url,"<base href='/assets/'><script src='classic.js'></script><script type=module src='module.js'></script><script>navigator.blockedInlineProof;</script>");
    session.response_headers.push((
        "Content-Security-Policy".into(),
        "base-uri 'self'; script-src 'self'".into(),
    ));
    session.headers.insert("x-selected".into(), "owned".into());
    session.ua = Some("DocumentRequestAgent".into());
    let cookies = session.jar.storage_state();
    let html = crate::serialize_doc(session.tree().unwrap());
    let report = probe(&mut session).await.unwrap();
    for name in [
        "classicDocumentProof",
        "entryModuleProof",
        "importModuleProof",
    ] {
        assert!(has_read(&report, name), "missing {name}: {report}");
    }
    assert!(!has_read(&report, "blockedInlineProof"));
    assert_eq!(report["execution"], "native-document");
    assert_eq!(report["context"]["execution"], "native-document");
    assert_eq!(report["completeScriptExecutionVerified"], false);
    assert!(
        report["sources"].is_array() && report["reads"].is_object() && report["budget"].is_object(),
        "{report}"
    );
    let rows = server.rows.lock().unwrap().clone();
    for path in ["/assets/classic.js", "/assets/module.js", "/assets/dep.js"] {
        assert_eq!(
            rows.iter()
                .filter(|row| row.starts_with(&format!("GET {path} ")))
                .count(),
            1,
            "{rows:?}"
        );
    }
    assert!(
        rows.iter()
            .all(|row| row.to_ascii_lowercase().contains("x-selected: owned")
                && row
                    .to_ascii_lowercase()
                    .contains("user-agent: documentrequestagent")),
        "{rows:?}"
    );
    assert_eq!(session.jar.storage_state(), cookies);
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), html);
    assert_eq!(session.url, url);
    assert!(session.requests.is_empty());
    server.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn first_empty_and_relative_bases_use_native_document_urls_without_prefetch_guessing() {
    let server = Server::start().await;
    for (base, expected) in [
        ("<base href=''><base href='/assets/'>", "/nav/classic.js"),
        ("<base href='../assets/'>", "/assets/classic.js"),
    ] {
        let mut session = loaded(
            &format!("{}/nav/page", server.base),
            &format!("{base}<script src='classic.js'></script>"),
        );
        let report = probe(&mut session).await.unwrap();
        assert!(has_read(&report, "classicDocumentProof"), "{report}");
        assert!(server
            .rows
            .lock()
            .unwrap()
            .iter()
            .any(|row| row.starts_with(&format!("GET {expected} "))));
    }
    assert_eq!(server.rows.lock().unwrap().len(), 2);
    server.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn enforcing_csp_blocks_reads_and_fetches_while_report_only_keeps_actual_execution() {
    let server = Server::start().await;
    let url = format!("{}/page", server.base);
    let html =
        "<script>navigator.blockedInlineProof;</script><script src='/assets/classic.js'></script>";
    let mut denied = loaded(&url, html);
    denied
        .response_headers
        .push(("Content-Security-Policy".into(), "script-src 'none'".into()));
    let report = probe(&mut denied).await.unwrap();
    assert!(!has_read(&report, "blockedInlineProof") && !has_read(&report, "classicDocumentProof"));
    assert!(server.rows.lock().unwrap().is_empty());
    let mut observed = loaded(&url, html);
    observed.response_headers.push((
        "Content-Security-Policy-Report-Only".into(),
        "script-src 'none'".into(),
    ));
    let report = probe(&mut observed).await.unwrap();
    assert!(
        has_read(&report, "blockedInlineProof") && has_read(&report, "classicDocumentProof"),
        "{report}"
    );
    assert_eq!(server.rows.lock().unwrap().len(), 1);
    server.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn module_fetch_and_mime_failures_are_explicit_and_never_report_forbidden_guest_reads() {
    let server = Server::start().await;
    for path in ["/missing.js", "/bad-mime.js"] {
        let mut session = loaded(
            &format!("{}/page", server.base),
            &format!("<script type=module src='{path}'></script>"),
        );
        match probe(&mut session).await {
            Ok(report) => {
                assert_eq!(report["partial"], true, "{report}");
                assert!(
                    !has_read(&report, "forbiddenMimeProof")
                        && !has_read(&report, "forbiddenMissingProof")
                );
                assert!(
                    !report["errors"].as_array().unwrap().is_empty()
                        || !report["unsupported"].as_array().unwrap().is_empty(),
                    "{report}"
                );
            }
            Err(error) => assert!(!error.is_empty()),
        }
        assert_eq!(session.jar.size(), 0);
    }
    assert_eq!(server.rows.lock().unwrap().len(), 2);
    server.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn admission_and_classic_analysis_guards_keep_explicit_bounds_and_policy_limits() {
    let mut empty = Session::new();
    assert!(probe(&mut empty).await.is_err());
    empty.load("https://bounds.test/", &"x".repeat(MAX_HTML + 1));
    assert!(probe(&mut empty).await.unwrap_err().contains("4 MiB"));
    empty.load("https://bounds.test/", "<body></body>");
    assert!(probe_until(&empty, Instant::now())
        .await
        .unwrap_err()
        .contains("deadline"));
    assert!(probe_program(&empty, "", &"x".repeat(MAX_SOURCE + 1))
        .await
        .unwrap_err()
        .contains("budget"));
    assert!(probe_program(&empty, &"x".repeat(MAX_HTML + 1), "")
        .await
        .unwrap_err()
        .contains("budget"));
    empty
        .response_headers
        .push(("Content-Security-Policy".into(), "script-src 'none'".into()));
    assert!(
        probe_program(&empty, "<body>Analysis</body>", "navigator.userAgent")
            .await
            .unwrap_err()
            .contains("CSP")
    );
    empty.response_headers.clear();
    empty.load(
        "https://bounds.test/",
        "<meta http-equiv=content-security-policy content=\"script-src 'none'\">",
    );
    assert!(
        probe_program(&empty, "<body>Analysis</body>", "navigator.userAgent")
            .await
            .unwrap_err()
            .contains("CSP")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn supplied_classic_analysis_runs_once_with_selected_context_and_inert_html_scripts() {
    let server = Server::start().await;
    let url = format!("{}/account/analysis", server.base);
    let html = "<body><script>navigator.inertAnalysisHtmlProof;globalThis.htmlExecuted=true;document.cookie='html_write=wrong; Path=/';</script><script src='/assets/classic.js'></script><script type=module src='/assets/module.js'></script></body>";
    let mut session = loaded(&url, html);
    session.ua = Some("AnalysisRequestAgent".into());
    session.fingerprint =
        r#"{"userAgent":"AnalysisNavigatorAgent","platform":"AnalysisOS"}"#.into();
    session
        .headers
        .insert("x-selected".into(), "unchanged".into());
    session.jar.set_from_document(
        &url,
        "selected=one; Path=/account",
        crate::sidecar_tools::now_ms(),
    );
    let html_before = crate::serialize_doc(session.tree().unwrap());
    let cookies_before = session.jar.storage_state();
    let storage_before = session.browsing_storage.local_storage_state().unwrap();
    let headers_before = session.headers.clone();
    let source = format!(
        r#"
globalThis.analysisRuns=(globalThis.analysisRuns||0)+1;
if(globalThis.analysisRuns!==1)throw new Error('supplied program ran more than once');
navigator.suppliedClassicOnceProof;
if(location.href==={}&&location.origin==={}&&document.URL==={}&&navigator.userAgent==='AnalysisNavigatorAgent'&&navigator.platform==='AnalysisOS'&&document.cookie.includes('selected=one'))navigator.selectedClassicContextProof;
if(typeof globalThis.htmlExecuted==='undefined')navigator.inertClassicHtmlProof;
document.cookie='analysis_write=discarded; Path=/';
localStorage.setItem('analysis-private','discarded');
"#,
        serde_json::json!(url),
        serde_json::json!(server.base),
        serde_json::json!(url)
    );
    let report = probe_program(&session, html, &source).await.unwrap();
    for prop in [
        "suppliedClassicOnceProof",
        "selectedClassicContextProof",
        "inertClassicHtmlProof",
    ] {
        let access = report["accesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["target"] == "navigator" && row["prop"] == prop)
            .unwrap_or_else(|| panic!("missing {prop}: {report}"));
        assert_eq!(access["count"], 1, "{prop}: {report}");
    }
    for forbidden in [
        "inertAnalysisHtmlProof",
        "classicDocumentProof",
        "entryModuleProof",
    ] {
        assert!(!has_read(&report, forbidden), "{forbidden}: {report}");
    }
    assert_eq!(report["context"]["sourceRequests"], 0);
    assert_eq!(report["context"]["execution"], "bounded-classic-program");
    assert_eq!(report["context"]["url"], url);
    assert_eq!(
        report["context"]["identity"]["effectiveNavigatorUA"],
        "AnalysisNavigatorAgent"
    );
    assert_eq!(report["context"]["liveStateImported"], false);
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), html_before);
    assert_eq!(session.jar.storage_state(), cookies_before);
    assert_eq!(
        session.browsing_storage.local_storage_state().unwrap(),
        storage_before
    );
    assert_eq!(session.headers, headers_before);
    assert_eq!(session.ua.as_deref(), Some("AnalysisRequestAgent"));
    assert_eq!(session.url, url);
    assert!(session.requests.is_empty());
    assert!(server.rows.lock().unwrap().is_empty());
    server.finish().await;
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
async fn dropped_native_document_probe_closes_its_actual_source_while_live_session_stays_owned() {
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
        assert!(String::from_utf8(head)
            .unwrap()
            .starts_with("GET /held HTTP/1.1\r\n"));
        entered.send(()).unwrap();
        let mut byte = [0];
        assert!(
            matches!(socket.read(&mut byte).await, Ok(0)),
            "canceled source did not produce actual EOF"
        );
    })));
    let mut session = loaded(&format!("{base}/page"), "<script src=/held></script>");
    session.jar.add("seed", "selected", "127.0.0.1", "/", None);
    let cookies = session.jar.storage_state();
    let html = crate::serialize_doc(session.tree().unwrap());
    {
        let work = probe(&mut session);
        tokio::pin!(work);
        tokio::select! {result=&mut work=>panic!("held source ended before cancellation: {result:?}"),result=ready=>result.unwrap(),_=tokio::time::sleep(Duration::from_secs(5))=>panic!("source entry deadline")}
    }
    peer.finish().await;
    assert_eq!(session.jar.storage_state(), cookies);
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), html);
    assert!(session.requests.is_empty());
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

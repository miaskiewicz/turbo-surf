//! Real native responses exercise candidate commit; no forged response source.
use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::{ClientHints, RequestContext};

const USABLE: &str = "<main>Actual ordinary server content is already useful and needs no JavaScript execution. This passage is intentionally longer than the native content threshold.</main><script>document.cookie='candidate_js=ran; Path=/';</script>";
const EFFECTS: &str = "Set-Cookie: committed=server; Path=/; SameSite=Lax\r\nClear-Site-Data: \"storage\"\r\nAccept-CH: Sec-CH-UA-Full-Version\r\n";
#[derive(Clone)]
struct Reply {
    status: u16,
    headers: String,
    body: &'static str,
}
impl Reply {
    fn usable() -> Self {
        Self {
            status: 200,
            headers: EFFECTS.into(),
            body: USABLE,
        }
    }
}
struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let base = format!("http://{address}");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let task = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(5), async move {
                for reply in replies {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = Vec::new();
                    let mut part = [0; 2048];
                    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        let size = socket.read(&mut part).await.unwrap();
                        assert!(size > 0 && request.len() + size <= 16384, "bounded native request");
                        request.extend_from_slice(&part[..size]);
                    }
                    captured.lock().unwrap().push(String::from_utf8(request).unwrap());
                    let headers = reply.headers.replace("@OTHER_ORIGIN@", &format!("http://localhost:{}", address.port()));
                    let response = format!("HTTP/1.1 {} Test\r\nContent-Type: text/html\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{}", reply.status, reply.body.len(), headers, reply.body);
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            }).await.unwrap();
        });
        Self {
            base,
            requests,
            task,
        }
    }
}
fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(5)
}
fn seeded(url: &str) -> Session {
    let mut source = Session::default();
    source.load(url, APP);
    let origin = strategy_profile::origin(url).unwrap();
    source
        .browsing_storage
        .import_local_storage_state(
            &json!([
                {"origin":origin,"localStorage":[{"name":[115],"value":[107,101,112,116]}]},
                {"origin":"https://unrelated.test","localStorage":[{"name":[111],"value":[50]}]}
            ])
            .to_string(),
        )
        .unwrap();
    source
        .jar
        .set_from_response(url, &["original=kept; Path=/".into()], now_ms());
    source
        .client_hints
        .observe(url, Some("sec-ch-ua-arch"), false);
    source
}
fn entries(storage: &turbo_surf_render::BrowserStorage, origin: &str) -> Value {
    let value: Value = serde_json::from_str(&storage.local_storage_state().unwrap()).unwrap();
    value
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["origin"] == origin)
        .map(|row| row["localStorage"].clone())
        .unwrap_or_else(|| json!([]))
}
fn hint_headers(hints: &ClientHints, url: &str) -> BTreeMap<String, String> {
    hints.headers(
        url,
        &RequestContext::navigation(None, false),
        &turbo_surf_core::fingerprint::default_profile(),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn real_usable_candidate_commits_without_replacing_native_owners_or_running_js() {
    let server = Server::start(vec![Reply::usable()]).await;
    let url = format!("{}/app", server.base);
    let origin = strategy_profile::origin(&url).unwrap();
    let mut source = seeded(&url);
    source
        .browsing_storage
        .configure_emulation(r#"{"colorScheme":"dark"}"#)
        .unwrap();
    source.viewport.width = 640;
    source.viewport.height = 480;
    source.requests.push("https://previous.test/".into());
    let mut other = Session::default();
    other.load("https://unrelated.test/ui", CONTENT);
    source.named_sessions.insert("kept".into(), other);
    let storage_observer = source.browsing_storage.clone();
    let hints_observer = source.client_hints.clone();
    let identity = source.render_identity().unwrap();
    assert!(!entries(&storage_observer, &origin)
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!hint_headers(&hints_observer, &url).contains_key("sec-ch-ua-full-version"));
    let mut candidate = profile_apply::Candidate::new(&source, &origin).unwrap();
    assert_eq!(candidate.replay(deadline()).await.unwrap(), 200);
    assert!(entries(&candidate.browsing_storage, &origin)
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!entries(&storage_observer, &origin)
        .as_array()
        .unwrap()
        .is_empty());
    assert!(hint_headers(&candidate.client_hints, &url).contains_key("sec-ch-ua-full-version"));
    source
        .jar
        .set_from_response(&url, &["unrelated_write=kept; Path=/".into()], now_ms());
    candidate.commit(&mut source, deadline()).unwrap();
    let cookies = source.jar.cookie_header(&url, now_ms());
    for value in ["original=kept", "committed=server", "unrelated_write=kept"] {
        assert!(cookies.contains(value), "missing real cookie {value}");
    }
    assert!(!cookies.contains("candidate_js"));
    assert!(entries(&source.browsing_storage, &origin)
        .as_array()
        .unwrap()
        .is_empty());
    assert!(entries(&storage_observer, &origin)
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        entries(&storage_observer, "https://unrelated.test"),
        json!([{"name":[111],"value":[50]}])
    );
    assert!(hint_headers(&hints_observer, &url).contains_key("sec-ch-ua-full-version"));
    assert!(source.strategy.profiles.contains(&url));
    assert_eq!(source.url, url);
    assert_eq!(source.response_metadata.status, 200);
    assert!(crate::serialize_doc(source.tree().unwrap()).contains("Actual ordinary server content"));
    assert_eq!(
        source.requests,
        vec!["https://previous.test/".to_owned(), url.clone()]
    );
    assert_eq!(
        source.named_sessions["kept"].url,
        "https://unrelated.test/ui"
    );
    assert!(source.named_sessions["kept"]
        .strategy
        .profiles
        .snapshot()
        .is_empty());
    assert!(Arc::ptr_eq(&identity, &source.render_identity().unwrap()));
    assert_eq!((source.viewport.width, source.viewport.height), (640, 480));
    assert!(source.live.is_none());
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[cfg(not(feature = "impersonate"))]
async fn selected_server() -> Server {
    let replies = vec![
        Reply {
            status: 200,
            headers: String::new(),
            body: APP,
        },
        Reply::usable(),
    ];
    let baseline = turbo_surf_core::fingerprint::default_profile().user_agent;
    for _ in 0..32 {
        let server = Server::start(replies.clone()).await;
        if crate::session_profiles::selection()
            .profile_for(&server.base)
            .user_agent
            != baseline
        {
            return server;
        }
        drop(server);
        tokio::task::yield_now().await;
    }
    panic!("No actual nonbaseline loopback profile within 32 owned ports");
}
#[cfg(not(feature = "impersonate"))]
#[tokio::test(flavor = "current_thread")]
async fn true_rustls_selected_flow_has_one_real_usable_http_commit() {
    let server = selected_server().await;
    let url = format!("{}/app", server.base);
    let mut source = seeded(&url);
    source.strategy.probe = false;
    let result = detect(&mut source, &json!({"url":url,"probe":false}))
        .await
        .unwrap();
    assert_eq!(result["mode"], "fetch");
    let selection = &result["profileSelection"];
    assert_eq!(selection["action"], "selected");
    assert_eq!(selection["reason"], "implicit-profile-mismatch");
    assert_eq!(selection["applied"], true);
    assert_eq!(selection["committed"], true);
    assert_eq!(selection["attemptedCompatibilityRetry"], true);
    assert!(selection["rollback"].is_null());
    assert_eq!(
        result["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["via"] == "profile-compatibility-retry")
            .count(),
        1
    );
    assert!(result["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["via"] != "browser" && row["via"] != "render"));
    assert!(result["environmentReads"].is_null());
    assert!(source
        .jar
        .cookie_header(&url, now_ms())
        .contains("committed=server"));
    assert!(!source
        .jar
        .cookie_header(&url, now_ms())
        .contains("candidate_js"));
    assert!(source.strategy.profiles.contains(&url));
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].to_ascii_lowercase().contains(&format!(
        "user-agent: {}",
        turbo_surf_core::fingerprint::default_profile()
            .user_agent
            .to_ascii_lowercase()
    )));
}

#[tokio::test(flavor = "current_thread")]
async fn real_response_is_discarded_when_caller_identity_changes_before_commit() {
    let server = Server::start(vec![Reply::usable()]).await;
    let url = format!("{}/app", server.base);
    let mut source = seeded(&url);
    let before = source.browsing_storage.local_storage_state().unwrap();
    let mut candidate = profile_apply::Candidate::new(&source, &server.base).unwrap();
    candidate.replay(deadline()).await.unwrap();
    crate::call_tool(&mut source, "set_user_agent", &json!({"value":"Caller/2"}))
        .await
        .unwrap();
    assert_eq!(
        candidate.commit(&mut source, deadline()).unwrap_err(),
        "Compatibility caller identity changed before commit"
    );
    assert_eq!(source.ua.as_deref(), Some("Caller/2"));
    assert_eq!(
        source.browsing_storage.local_storage_state().unwrap(),
        before
    );
    assert!(!source
        .jar
        .cookie_header(&url, now_ms())
        .contains("committed=server"));
    assert!(!hint_headers(&source.client_hints, &url).contains_key("sec-ch-ua-full-version"));
    assert!(source.strategy.profiles.snapshot().is_empty());
    assert!(source.requests.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn actual_usable_rate_limited_responses_reject_commit_without_losing_original_state() {
    for value in ["2", "invalid"] {
        let mut reply = Reply::usable();
        reply.headers.push_str(&format!("Retry-After: {value}\r\n"));
        let server = Server::start(vec![reply]).await;
        let url = format!("{}/app", server.base);
        let mut source = seeded(&url);
        let before = source.browsing_storage.local_storage_state().unwrap();
        let mut candidate = profile_apply::Candidate::new(&source, &server.base).unwrap();
        assert_eq!(candidate.replay(deadline()).await.unwrap(), 200);
        assert!(inspect(&candidate, 200).unwrap().usable());
        assert_eq!(
            candidate.commit(&mut source, deadline()).unwrap_err(),
            "Compatibility candidate is not eligible for commit"
        );
        assert_eq!(
            source.browsing_storage.local_storage_state().unwrap(),
            before
        );
        assert!(!source
            .jar
            .cookie_header(&url, now_ms())
            .contains("committed=server"));
        assert!(source.strategy.profiles.snapshot().is_empty());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn actual_cross_origin_redirect_cannot_publish_candidate_effects() {
    let server = Server::start(vec![
        Reply {
            status: 302,
            headers: "Location: @OTHER_ORIGIN@/next\r\n".into(),
            body: "",
        },
        Reply::usable(),
    ])
    .await;
    let url = format!("{}/app", server.base);
    let mut source = seeded(&url);
    let before = source.browsing_storage.local_storage_state().unwrap();
    let mut candidate = profile_apply::Candidate::new(&source, &server.base).unwrap();
    assert_eq!(candidate.replay(deadline()).await.unwrap(), 200);
    assert!(candidate.url.contains("localhost:"));
    assert!(inspect(&candidate, 200).unwrap().usable());
    assert_eq!(
        candidate.commit(&mut source, deadline()).unwrap_err(),
        "Compatibility candidate is not eligible for commit"
    );
    assert_eq!(source.url, url);
    assert_eq!(
        source.browsing_storage.local_storage_state().unwrap(),
        before
    );
    assert!(source.strategy.profiles.snapshot().is_empty());
    assert!(source.requests.is_empty());
    assert_eq!(server.requests.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn public_retained_page_constructor_keeps_identity_admission_locked() {
    let mut source = Session::new();
    crate::call_tool(
        &mut source,
        "create_page",
        &json!({"html":"<main>Retained owner</main>"}),
    )
    .await
    .unwrap();
    let lock = profile_apply::identity_lock(&source);
    let refused = profile_apply::Candidate::new(&source, "https://ordinary.test/").is_err();
    crate::call_tool(&mut source, "close_session", &json!({}))
        .await
        .unwrap();
    assert_eq!(lock.unwrap(), Some("shared-or-retained-context"));
    assert!(refused);
}

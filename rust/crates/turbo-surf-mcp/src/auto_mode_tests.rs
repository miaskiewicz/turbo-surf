use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CONTENT: &str = "<title>Ready</title><main>Actual server content has enough useful words to read directly. No JavaScript is needed to make this document usable.</main>";
const SHELL: &str = "<body><div id=app></div><script>document.getElementById('app').textContent='This real page script supplies enough useful content to prove the empty shell needed JavaScript for this navigation.';</script></body>";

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
    async fn start(body: &'static str, slow: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let logged = requests.clone();
        let ready = Arc::new(tokio::sync::Notify::new());
        let accepted = ready.clone();
        let task = tokio::spawn(async move {
            let mut owned = tokio::task::JoinSet::new();
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let logged = logged.clone();
                let accepted = accepted.clone();
                owned.spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0; 2048];
                    while request.len() < 16384 && !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        let Ok(size) = socket.read(&mut chunk).await else { return; };
                        if size == 0 { return; }
                        request.extend_from_slice(&chunk[..size]);
                    }
                    logged.lock().unwrap().push(String::from_utf8_lossy(&request).to_string());
                    accepted.notify_one();
                    if slow { tokio::time::sleep(Duration::from_secs(30)).await; }
                    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = socket.write_all(response.as_bytes()).await;
                });
                while owned.try_join_next().is_some() {}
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

#[tokio::test(flavor = "current_thread")]
async fn no_selected_url_reports_pending_then_keeps_auto_options() {
    let mut session = Session::default();
    let result = set(
        &mut session,
        &json!({"mode":"auto","allowBrowser":true,"probe":false,"deadlineMs":123}),
    )
    .await
    .unwrap();
    assert_eq!(result, json!({"mode":"auto","pending_navigation":true}));
    assert_eq!(session.mode, "auto");
    assert!(session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 123);
    assert!(session.requests.is_empty() && session.strategy.last.is_none());
    session.url = "about:blank".into();
    assert_eq!(
        set(&mut session, &json!({"mode":"auto"})).await.unwrap()["pending_navigation"],
        true
    );
    assert!(session.strategy.allow_browser && !session.strategy.probe);
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_target_or_options_do_not_partly_change_mode_or_animation() {
    let mut session = Session {
        mode: "secure".into(),
        ..Default::default()
    };
    let before = session.browsing_storage.animation_policy();
    for args in [
        json!({"mode":"fast"}),
        json!({"mode":"auto","url":null}),
        json!({"mode":"auto","url":"not a URL"}),
        json!({"mode":"auto","url":"file:///tmp/a"}),
        json!({"mode":"auto","url":"https://u:secret@example.test/"}),
        json!({"mode":"auto","url":format!("https://example.test/{}","x".repeat(16384))}),
        json!({"mode":"auto","allowBrowser":"yes","animations":"disabled"}),
    ] {
        assert!(set(&mut session, &args).await.is_err(), "{args}");
        assert_eq!(session.mode, "secure");
        assert!(!session.strategy.allow_browser);
        assert_eq!(session.browsing_storage.animation_policy(), before);
        assert!(session.requests.is_empty());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_url_and_current_url_both_run_real_static_detection() {
    let server = Server::start(CONTENT, false).await;
    let mut session = Session::new();
    session.strategy.probe = false;
    session.load(&format!("{}/current", server.base), "<p>Old content</p>");
    let selected = format!("{}/selected", server.base);
    let result = set(&mut session, &json!({"mode":"auto","url":selected}))
        .await
        .unwrap();
    assert_eq!(result["strategy"]["mode"], "fetch");
    assert_eq!(session.url, selected);
    assert_eq!(session.mode, "auto");
    assert!(result.get("pending_navigation").is_none());
    let current = set(&mut session, &json!({"mode":"auto"})).await.unwrap();
    assert_eq!(current["strategy"]["mode"], "fetch");
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /selected "))
            .count(),
        2
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_shell_render_applies_the_detected_strategy_while_auto_stays_persistent() {
    let server = Server::start(SHELL, false).await;
    let mut session = Session::new();
    let result = set(&mut session, &json!({"mode":"auto","url":format!("{}/shell",server.base),"probe":false,"animations":"disabled"})).await.unwrap();
    assert_eq!(result["strategy"]["mode"], "render", "{result}");
    assert_eq!(result["strategy"]["signals"]["js_required"], true);
    assert!(
        crate::serialize_doc(session.tree().unwrap()).contains("This real page script supplies")
    );
    assert_eq!(session.mode, "auto");
    assert_eq!(result["animations"], "disabled");
    assert!(!session.strategy.probe);
}

#[tokio::test(flavor = "current_thread")]
async fn network_timeout_and_drop_keep_explicitly_configured_auto_intent() {
    let server = Server::start(CONTENT, true).await;
    let mut session = Session::new();
    let args =
        json!({"mode":"auto","url":format!("{}/slow",server.base),"probe":false,"deadlineMs":25});
    let error = set(&mut session, &args).await.unwrap_err();
    assert!(
        error.contains("Auto mode is configured") && error.contains("deadline"),
        "{error}"
    );
    assert_eq!(session.mode, "auto");
    assert_eq!(session.strategy.deadline_ms, 25);
    assert!(!session.strategy.probe);
    let server = Server::start(CONTENT, true).await;
    let args = json!({"mode":"auto","url":format!("{}/slow",server.base),"allowBrowser":true,"deadlineMs":30000});
    {
        let operation = set(&mut session, &args);
        tokio::pin!(operation);
        tokio::select! {
            result = &mut operation => panic!("Slow fixture ended early: {result:?}"),
            () = server.ready.notified() => {}
        }
    }
    assert_eq!(session.mode, "auto");
    assert!(session.strategy.allow_browser);
    assert_eq!(session.strategy.deadline_ms, 30000);
}

#[tokio::test(flavor = "current_thread")]
async fn retained_current_url_is_probed_without_replacing_live_ui() {
    let server = Server::start(CONTENT, false).await;
    let mut session = Session::new();
    let ui = format!("{}/ui", server.base);
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":ui,"html":"<main>Live UI stays intact</main>"}),
    )
    .await
    .unwrap();
    let result = set(&mut session, &json!({"mode":"auto","probe":false}))
        .await
        .unwrap();
    assert_eq!(result["strategy"]["mode"], "fetch");
    assert_eq!(session.url, ui);
    assert_eq!(session.mode, "auto");
    let html = crate::call_tool(&mut session, "latest_dom", &json!({}))
        .await
        .unwrap();
    assert!(html.as_str().unwrap().contains("Live UI stays intact"));
    assert!(server
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|request| request.starts_with("GET /ui ")));
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn document_addresses_are_rejected_before_persistent_configuration() {
    let mut session = Session {
        mode: "fast".into(),
        ..Default::default()
    };
    for field in ["target", "frame", "ref", "document_generation"] {
        let mut args = json!({"mode":"auto","allowBrowser":true,"animations":"disabled"});
        args[field] = Value::Null;
        let error = set(&mut session, &args).await.unwrap_err();
        assert!(error.contains("session-wide"), "{field}: {error}");
        assert_eq!(session.mode, "fast");
        assert!(!session.strategy.allow_browser);
        assert_eq!(
            session.browsing_storage.animation_policy(),
            turbo_surf_render::AnimationPolicy::Enabled
        );
    }
}

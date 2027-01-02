//! Real loopback transports retain owned admission across redirects and task boundaries.
use crate::net::{fetch_html, fetch_stream, fetch_typed_bytes, FetchOptions, HttpError};
use crate::network_access::NetworkAccess;
use crate::tracker_policy::TrackerConfig;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

#[derive(Clone)]
struct State {
    port: u16,
    heads: Arc<Mutex<Vec<String>>>,
    errors: Arc<Mutex<Vec<String>>>,
    started: Arc<Notify>,
    release: Arc<Notify>,
}
struct Server {
    state: State,
    task: Option<JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
impl Server {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let state = State {
            port: listener.local_addr().unwrap().port(),
            heads: Default::default(),
            errors: Default::default(),
            started: Default::default(),
            release: Default::default(),
        };
        let serving = state.clone();
        let task = tokio::spawn(async move {
            let mut children = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (socket, _) = accepted.unwrap(); let state = serving.clone();
                        children.spawn(async move { handle(socket, state).await });
                    }
                    Some(result) = children.join_next(), if !children.is_empty() => {
                        if let Err(error) = result.unwrap() { serving.errors.lock().unwrap().push(error); }
                    }
                }
            }
        });
        Self {
            state,
            task: Some(task),
        }
    }
    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.state.port)
    }
    fn hits(&self, path: &str) -> usize {
        self.state
            .heads
            .lock()
            .unwrap()
            .iter()
            .filter(|head| head.lines().next().unwrap().split_whitespace().nth(1) == Some(path))
            .count()
    }
    async fn finish(mut self) {
        let task = self.task.take().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let errors = self.state.errors.lock().unwrap().clone();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
async fn read_head(socket: &mut TcpStream) -> Result<String, String> {
    let mut head = Vec::new();
    while !head.windows(4).any(|part| part == b"\r\n\r\n") {
        let mut bytes = [0; 1024];
        let count = socket.read(&mut bytes).await.map_err(|e| e.to_string())?;
        if count == 0 || head.len() + count > 16384 {
            return Err("Incomplete or excessive fixture request".into());
        }
        head.extend_from_slice(&bytes[..count]);
    }
    String::from_utf8(head).map_err(|e| e.to_string())
}
async fn handle(mut socket: TcpStream, state: State) -> Result<(), String> {
    let head = tokio::time::timeout(Duration::from_secs(3), read_head(&mut socket))
        .await
        .map_err(|e| e.to_string())??;
    let path = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_string();
    state.heads.lock().unwrap().push(head);
    if matches!(path.as_str(), "/held-redirect" | "/held-reset") {
        state.started.notify_one();
        state.release.notified().await;
    }
    if path == "/held-reset" {
        socket.set_zero_linger().map_err(|e| e.to_string())?;
        return Ok(());
    }
    let response = if ["/redirect", "/held-redirect"].contains(&path.as_str()) {
        format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{}/forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",state.port)
    } else {
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>ok</p>".into()
    };
    socket
        .write_all(response.as_bytes())
        .await
        .map_err(|e| e.to_string())
}
fn hosts(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).into()).collect()
}
fn options(access: &NetworkAccess) -> FetchOptions<'static> {
    FetchOptions {
        network_access: Some(access.clone()),
        ..Default::default()
    }
}
async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("bounded loopback request")
}
fn denied<T>(result: Result<T, HttpError>, code: &str) {
    match result {
        Err(error) => assert!(error.message.contains(code), "{error}"),
        Ok(_) => panic!("Forbidden request unexpectedly succeeded"),
    }
}
fn trackers(enabled: bool, replace: &[&str], extra: &[&str], allow: &[&str]) -> TrackerConfig {
    TrackerConfig {
        enabled,
        replace_hosts: Some(hosts(replace)),
        extra_hosts: hosts(extra),
        allow_hosts: hosts(allow),
    }
}
async fn request(kind: &str, url: &str, opts: FetchOptions<'static>) -> Result<(), HttpError> {
    match kind {
        "html" => fetch_html(url, opts).await.map(|_| ()),
        "stream" => fetch_stream(url, opts).await.map(|_| ()),
        "bytes" => fetch_typed_bytes(url, opts).await.map(|_| ()),
        _ => unreachable!(),
    }
}
struct RequestTask(JoinHandle<Result<(), HttpError>>);
impl Drop for RequestTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl RequestTask {
    async fn result(&mut self) -> Result<(), HttpError> {
        (&mut self.0).await.unwrap()
    }
}
#[tokio::test]
async fn initial_domain_denial_prevents_html_stream_bytes_and_hintsless_preflight_connections() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["localhost"])).unwrap();
    let url = server.url("127.0.0.1", "/denied");
    for kind in ["html", "stream", "bytes"] {
        denied(
            bounded(request(kind, &url, options(&access))).await,
            "DOMAIN_NOT_ALLOWED",
        );
    }
    let mut preflight = options(&access);
    preflight.method = Some("OPTIONS".into());
    preflight
        .headers
        .insert("access-control-request-method".into(), "POST".into());
    denied(
        bounded(fetch_typed_bytes(&url, preflight)).await,
        "DOMAIN_NOT_ALLOWED",
    );
    assert_eq!(server.hits("/denied"), 0);
    assert_eq!(access.blocked_tracker_count(), 0);
    server.finish().await;
}
#[tokio::test]
async fn each_transport_denies_redirect_host_before_any_forbidden_hop() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    for kind in ["html", "stream", "bytes"] {
        denied(
            bounded(request(
                kind,
                &server.url("127.0.0.1", "/redirect"),
                options(&access),
            ))
            .await,
            "DOMAIN_NOT_ALLOWED",
        );
    }
    assert_eq!(server.hits("/redirect"), 3);
    assert_eq!(server.hits("/forbidden"), 0);
    server.finish().await;
}
#[tokio::test]
async fn admitted_stream_bytes_and_options_use_owned_authority_without_client_hints() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    let mut stream = bounded(fetch_stream(
        &server.url("127.0.0.1", "/stream"),
        options(&access),
    ))
    .await
    .unwrap();
    let mut body = Vec::new();
    while let Some(chunk) = bounded(stream.body.next_chunk()).await.unwrap() {
        body.extend(chunk);
    }
    assert_eq!(body, b"<p>ok</p>");
    let bytes = bounded(fetch_typed_bytes(
        &server.url("127.0.0.1", "/bytes"),
        options(&access),
    ))
    .await
    .unwrap();
    assert_eq!(bytes.bytes, b"<p>ok</p>");
    assert_eq!(bytes.status, 200);
    let mut preflight = options(&access);
    preflight.method = Some("OPTIONS".into());
    preflight
        .headers
        .insert("access-control-request-method".into(), "POST".into());
    preflight
        .headers
        .insert("origin".into(), "https://caller.test".into());
    let result = bounded(fetch_typed_bytes(
        &server.url("127.0.0.1", "/preflight"),
        preflight,
    ))
    .await
    .unwrap();
    assert_eq!(result.status, 200);
    let head = server
        .state
        .heads
        .lock()
        .unwrap()
        .iter()
        .find(|head| head.starts_with("OPTIONS "))
        .unwrap()
        .to_ascii_lowercase();
    assert!(head.contains("access-control-request-method: post"));
    assert!(
        !head.lines().any(|line| line.starts_with("sec-ch-")),
        "{head}"
    );
    assert_eq!(server.hits("/preflight"), 1);
    server.finish().await;
}
#[tokio::test]
async fn tracker_toggle_replacement_extension_and_allow_exception_preserve_domain_rules() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    let url = server.url("127.0.0.1", "/tracker");
    assert!(!access.tracker_config().enabled);
    access
        .set_trackers(trackers(false, &["127.0.0.1"], &[], &[]))
        .unwrap();
    assert_eq!(
        bounded(fetch_html(&url, options(&access)))
            .await
            .unwrap()
            .status,
        200
    );
    access
        .set_trackers(trackers(true, &["127.0.0.1"], &[], &[]))
        .unwrap();
    denied(
        bounded(fetch_html(&url, options(&access))).await,
        "TRACKER_BLOCKED",
    );
    assert_eq!(access.blocked_tracker_count(), 1);
    assert_eq!(server.hits("/tracker"), 1);
    access
        .set_trackers(trackers(true, &["127.0.0.1"], &[], &["127.0.0.1"]))
        .unwrap();
    assert_eq!(
        bounded(fetch_html(&url, options(&access)))
            .await
            .unwrap()
            .status,
        200
    );
    access
        .set_trackers(trackers(true, &[], &["127.0.0.1"], &[]))
        .unwrap();
    denied(
        bounded(fetch_html(&url, options(&access))).await,
        "TRACKER_BLOCKED",
    );
    assert_eq!(access.blocked_tracker_count(), 2);
    access
        .set_trackers(trackers(true, &["localhost"], &[], &[]))
        .unwrap();
    assert_eq!(
        bounded(fetch_html(&url, options(&access)))
            .await
            .unwrap()
            .status,
        200
    );
    assert_eq!(server.hits("/tracker"), 3);
    let strict = NetworkAccess::default();
    strict.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    strict
        .set_trackers(trackers(true, &["localhost"], &[], &["localhost"]))
        .unwrap();
    denied(
        bounded(fetch_html(
            &server.url("localhost", "/forbidden"),
            options(&strict),
        ))
        .await,
        "DOMAIN_NOT_ALLOWED",
    );
    assert_eq!(strict.blocked_tracker_count(), 0);
    assert_eq!(server.hits("/forbidden"), 0);
    server.finish().await;
}
#[tokio::test]
async fn explicit_owned_authority_survives_fresh_tasks_and_legacy_await_captures_scope() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["localhost"])).unwrap();
    let url = server.url("127.0.0.1", "/spawn-denied");
    let owned = access.clone();
    let mut task = crate::network_policy::scope(NetworkAccess::default(), async move {
        RequestTask(tokio::spawn(async move {
            assert!(crate::network_policy::current_access().is_none());
            request("html", &url, options(&owned)).await
        }))
    })
    .await;
    assert!(crate::network_policy::current_access().is_none());
    denied(bounded(task.result()).await, "DOMAIN_NOT_ALLOWED");
    assert_eq!(server.hits("/spawn-denied"), 0);
    denied(
        bounded(crate::network_policy::scope(
            access,
            fetch_html(
                &server.url("127.0.0.1", "/scoped-denied"),
                FetchOptions::default(),
            ),
        ))
        .await,
        "DOMAIN_NOT_ALLOWED",
    );
    assert_eq!(server.hits("/scoped-denied"), 0);
    let allowed = NetworkAccess::default();
    allowed.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    let url = server.url("127.0.0.1", "/spawn-allowed");
    let mut task = RequestTask(tokio::spawn(async move {
        assert!(crate::network_policy::current_access().is_none());
        request("bytes", &url, options(&allowed)).await
    }));
    bounded(task.result()).await.unwrap();
    assert_eq!(server.hits("/spawn-allowed"), 1);
    server.finish().await;
}
#[tokio::test]
async fn tracker_enabled_while_response_is_held_blocks_next_hop_for_every_transport() {
    for kind in ["html", "stream", "bytes"] {
        let server = Server::new().await;
        let access = NetworkAccess::default();
        assert!(!access.needs_hop_admission());
        let url = server.url("127.0.0.1", "/held-redirect");
        let owned = access.clone();
        let mut task = RequestTask(tokio::spawn(async move {
            assert!(crate::network_policy::current_access().is_none());
            request(kind, &url, options(&owned)).await
        }));
        bounded(server.state.started.notified()).await;
        access
            .set_trackers(trackers(true, &["localhost"], &[], &[]))
            .unwrap();
        server.state.release.notify_one();
        denied(bounded(task.result()).await, "TRACKER_BLOCKED");
        assert_eq!(server.hits("/held-redirect"), 1, "{kind}");
        assert_eq!(server.hits("/forbidden"), 0, "{kind}");
        assert_eq!(access.blocked_tracker_count(), 1, "{kind}");
        server.finish().await;
    }
}

#[tokio::test]
async fn websocket_starter_captures_scope_before_its_fresh_connection_task() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    let target = server
        .url("localhost", "/websocket-forbidden")
        .replacen("http:", "ws:", 1);
    let (handle, mut events) = crate::network_policy::scope(access, async move {
        crate::websocket::open(crate::websocket::WsRequest {
            url: target,
            ..Default::default()
        })
    })
    .await;
    assert!(crate::network_policy::current_access().is_none());
    assert_eq!(
        bounded(events.recv()).await,
        Some(crate::websocket::WsEvent::Failed)
    );
    drop(handle);
    assert_eq!(server.hits("/websocket-forbidden"), 0);
    server.finish().await;
}

#[tokio::test]
async fn tracker_enabled_during_real_reset_blocks_stale_read_replay() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    let owned = access.clone();
    let url = server.url("127.0.0.1", "/held-reset");
    let mut task = RequestTask(tokio::spawn(async move {
        assert!(crate::network_policy::current_access().is_none());
        fetch_html(&url, options(&owned)).await.map(|_| ())
    }));
    bounded(server.state.started.notified()).await;
    assert_eq!(server.hits("/held-reset"), 1);
    access
        .set_trackers(trackers(true, &["127.0.0.1"], &[], &[]))
        .unwrap();
    server.state.release.notify_one();
    denied(bounded(task.result()).await, "TRACKER_BLOCKED");
    assert_eq!(server.hits("/held-reset"), 1);
    assert_eq!(access.blocked_tracker_count(), 1);
    server.finish().await;
}

#[tokio::test]
async fn unrestricted_html_default_and_zero_redirect_budget_keep_normal_transport() {
    let server = Server::new().await;
    assert!(crate::network_policy::current_access().is_none());
    for (path, max_redirects) in [
        ("/unrestricted-auto", None),
        ("/unrestricted-manual", Some(0)),
    ] {
        let url = server.url("127.0.0.1", path);
        let response = bounded(fetch_html(
            &url,
            FetchOptions {
                max_redirects,
                ..Default::default()
            },
        ))
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.html, "<p>ok</p>");
        assert_eq!(response.body_bytes, b"<p>ok</p>");
        assert_eq!(response.final_url, url);
        assert!(!response.redirected);
        assert_eq!(server.hits(path), 1);
    }
    server.finish().await;
}

#[tokio::test]
async fn independent_api_hints_keep_domain_floor_and_fork_only_connectivity() {
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    let original = crate::request_context::ClientHints::default().with_network_access(access);
    original.set_offline(true);
    let independent = original.with_independent_network_conditions();
    assert!(original.is_offline());
    assert!(!independent.is_offline());
    denied(
        bounded(fetch_html(
            &server.url("localhost", "/api-forbidden"),
            FetchOptions {
                client_hints: Some(&independent),
                ..Default::default()
            },
        ))
        .await,
        "DOMAIN_NOT_ALLOWED",
    );
    let admitted = bounded(fetch_html(
        &server.url("127.0.0.1", "/api-allowed"),
        FetchOptions {
            client_hints: Some(&independent),
            ..Default::default()
        },
    ))
    .await
    .unwrap();
    assert_eq!(admitted.html, "<p>ok</p>");
    assert_eq!(server.hits("/api-forbidden"), 0);
    assert_eq!(server.hits("/api-allowed"), 1);
    assert!(original.is_offline());
    server.finish().await;
}

#[tokio::test]
async fn report_builders_keep_creating_authority_after_scope_and_task_exit() {
    const CERT: &[u8] = include_bytes!("../tests/fixtures/egress-report-cert.der");
    let server = Server::new().await;
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&hosts(&["127.0.0.1"])).unwrap();
    let clients = crate::network_policy::scope(access, async {
        [
            crate::net::build_report_client(),
            crate::net::report_client_with_trust(CERT).unwrap(),
        ]
    })
    .await;
    assert!(crate::network_policy::current_access().is_none());
    for client in clients {
        for modern in [false, true] {
            let client = client.clone();
            let url = server.url("localhost", "/report-forbidden");
            let mut task = RequestTask(tokio::spawn(async move {
                assert!(crate::network_policy::current_access().is_none());
                crate::net::send_report_request(
                    &client,
                    "POST",
                    &url,
                    &Default::default(),
                    b"{}".to_vec(),
                    modern,
                )
                .await
                .map(|_| ())
            }));
            denied(bounded(task.result()).await, "DOMAIN_NOT_ALLOWED");
        }
    }
    assert_eq!(server.hits("/report-forbidden"), 0);
    server.finish().await;
}

#[tokio::test]
async fn unrestricted_websocket_starter_reaches_real_non_upgrade_fixture() {
    let server = Server::new().await;
    assert!(crate::network_policy::current_access().is_none());
    let (handle, mut events) = crate::websocket::open(crate::websocket::WsRequest {
        url: server
            .url("127.0.0.1", "/websocket-unrestricted")
            .replacen("http:", "ws:", 1),
        ..Default::default()
    });
    assert_eq!(
        bounded(events.recv()).await,
        Some(crate::websocket::WsEvent::Failed)
    );
    drop(handle);
    assert_eq!(server.hits("/websocket-unrestricted"), 1);
    server.finish().await;
}

#[tokio::test]
async fn html_streaming_upload_rejects_insecure_target_before_any_connection() {
    let server = Server::new().await;
    let (sender, upload) = crate::upload::upload_channel(16);
    sender.write(b"body".to_vec()).await.unwrap();
    sender.finish();
    let response = bounded(fetch_html(
        &server.url("127.0.0.1", "/insecure-upload"),
        FetchOptions {
            method: Some("POST".into()),
            upload_body: Some(upload),
            ..Default::default()
        },
    ))
    .await;
    let error = response.unwrap_err();
    assert_eq!(error.code, crate::net::ErrorCode::Network);
    assert_eq!(error.message, "Streaming requests require secure HTTP/2");
    assert_eq!(server.hits("/insecure-upload"), 0);
    server.finish().await;
}

//! Real custom-factory transports. Each frozen proxy case owns its child process.
use crate::net::{self, ErrorCode, FetchOptions};
use crate::request_context::ClientHints;
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

const CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
const KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_key.der");
const SECRET: &str = "factory-privatepass";
const ORIGIN: &str = "https://127.0.0.1";

trait Socket: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Socket for T {}
type Stream = Box<dyn Socket>;

#[derive(Clone, Copy)]
enum Behavior {
    Normal,
    BlockedRedirect,
    TargetError,
    Hold,
    H2Upload,
    Untrusted,
}

#[derive(Default)]
struct State {
    connections: AtomicUsize,
    proxy_heads: Mutex<Vec<String>>,
    origin_heads: Mutex<Vec<String>>,
    payloads: Mutex<Vec<Vec<u8>>>,
    tls_failures: AtomicUsize,
    errors: Mutex<Vec<String>>,
    started: Notify,
    released: Notify,
}

struct Proxy {
    address: std::net::SocketAddr,
    state: Arc<State>,
    task: Option<tokio::task::JoinHandle<()>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Proxy {
    async fn start(outer_tls: bool, behavior: Behavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(State::default());
        let observed = Arc::clone(&state);
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    accepted = listener.accept() => {
                        let (socket,_) = accepted.unwrap();
                        observed.connections.fetch_add(1,Ordering::SeqCst);
                        let observed=Arc::clone(&observed);
                        children.spawn(async move {
                            let outcome=AssertUnwindSafe(serve(socket,outer_tls,behavior,Arc::clone(&observed))).catch_unwind().await;
                            match outcome {
                                Ok(Ok(()))=>{},
                                Ok(Err(error))=>observed.errors.lock().unwrap().push(error),
                                Err(_)=>observed.errors.lock().unwrap().push("fixture connection panicked".into()),
                            }
                        });
                    }
                    Some(result) = children.join_next(), if !children.is_empty() => {
                        result.unwrap();
                    }
                }
            }
            children.abort_all();
            while let Some(result) = children.join_next().await {
                if let Err(error) = result {
                    assert!(
                        error.is_cancelled(),
                        "fixture child failed outside its guard"
                    );
                }
            }
        });
        Self {
            address,
            state,
            task: Some(task),
            stop: Some(stop),
        }
    }

    fn configure(&self, outer_tls: bool) {
        let scheme = if outer_tls { "https" } else { "http" };
        // This function runs only in a single-test isolated child, before native clients.
        std::env::set_var(
            "TURBO_SURF_PROXY",
            format!("{scheme}://alice:{SECRET}@{}/", self.address),
        );
    }

    async fn finish(mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        let mut task = self.task.take().unwrap();
        let joined = tokio::time::timeout(Duration::from_secs(3), &mut task).await;
        if joined.is_err() {
            task.abort();
            let _ = task.await;
            panic!("fixture shutdown deadline");
        }
        joined.unwrap().unwrap();
        let errors = self.state.errors.lock().unwrap().clone();
        assert!(errors.is_empty(), "fixture connection failed: {errors:?}");
    }
}

fn acceptor(h2: bool) -> tokio_rustls::TlsAcceptor {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![rustls::pki_types::CertificateDer::from(CERT.to_vec())],
        rustls::pki_types::PrivatePkcs8KeyDer::from(KEY.to_vec()).into(),
    )
    .unwrap();
    config.alpn_protocols = vec![if h2 {
        b"h2".to_vec()
    } else {
        b"http/1.1".to_vec()
    }];
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

async fn head(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0];
        let count = stream
            .read(&mut byte)
            .await
            .map_err(|_| "fixture read failed")?;
        if count == 0 {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err("incomplete fixture head".into())
            };
        }
        bytes.push(byte[0]);
        if bytes.len() > 32768 {
            return Err("fixture head exceeds bound".into());
        }
        if bytes.ends_with(b"\r\n\r\n") {
            return String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "fixture head is not UTF-8".into());
        }
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

fn assert_proxy_auth(head: &str) {
    use base64::Engine;
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("alice:{SECRET}"))
    );
    assert!(
        header(head, "proxy-authorization") == Some(expected.as_str()),
        "proxy auth missing or changed"
    );
}

fn check_origin(head: &str) {
    assert_eq!(header(head, "x-factory-proof"), Some("kept"));
    assert!(
        header(head, "proxy-authorization").is_none(),
        "proxy auth reached origin"
    );
}

async fn tls(stream: Stream, h2: bool, state: &State) -> Option<Stream> {
    match acceptor(h2).accept(stream).await {
        Ok(stream) => Some(Box::new(stream)),
        Err(_) => {
            state.tls_failures.fetch_add(1, Ordering::SeqCst);
            state.started.notify_one();
            None
        }
    }
}

async fn serve(
    socket: TcpStream,
    outer_tls: bool,
    behavior: Behavior,
    state: Arc<State>,
) -> Result<(), String> {
    let mut stream: Stream = Box::new(socket);
    if outer_tls {
        let Some(secured) = tls(stream, false, &state).await else {
            return Ok(());
        };
        stream = secured;
    }
    let first = head(&mut stream).await?.ok_or("proxy received no head")?;
    assert_proxy_auth(&first);
    state.proxy_heads.lock().unwrap().push(first.clone());
    if first.starts_with("CONNECT ") {
        assert!(
            first.starts_with("CONNECT 127.0.0.1:443 HTTP/1.1"),
            "unexpected CONNECT target"
        );
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|_| "CONNECT reply failed")?;
        let Some(secured) = tls(stream, matches!(behavior, Behavior::H2Upload), &state).await
        else {
            return Ok(());
        };
        if matches!(behavior, Behavior::H2Upload) {
            return h2_origin(secured, state).await;
        }
        http_origin(secured, None, behavior, state).await
    } else {
        assert!(first.starts_with("GET http://"), "unexpected proxy request");
        http_origin(stream, Some(first), behavior, state).await
    }
}

async fn http_origin(
    mut stream: Stream,
    first: Option<String>,
    behavior: Behavior,
    state: Arc<State>,
) -> Result<(), String> {
    let mut pending = first;
    loop {
        let Some(request) = (match pending.take() {
            Some(head) => Some(head),
            None => head(&mut stream).await?,
        }) else {
            return Ok(());
        };
        if request.starts_with("GET /") {
            check_origin(&request);
        }
        state.origin_heads.lock().unwrap().push(request.clone());
        if matches!(behavior, Behavior::Hold) {
            state.started.notify_one();
            let mut byte = [0];
            if matches!(stream.read(&mut byte).await,Ok(count) if count>0) {
                return Err("held connection carried unexpected bytes".into());
            }
            state.released.notify_one();
            return Ok(());
        }
        let path = request
            .split_whitespace()
            .nth(1)
            .ok_or("missing fixture request target")?;
        let response = response(path, behavior);
        stream
            .write_all(response.as_bytes())
            .await
            .map_err(|_| "origin write failed")?;
    }
}

fn response(path: &str, behavior: Behavior) -> String {
    if matches!(behavior, Behavior::BlockedRedirect) {
        return "HTTP/1.1 302 Found\r\nLocation: https://blocked.invalid/private\r\nContent-Length: 0\r\n\r\n".into();
    }
    if path.ends_with("/start") {
        return format!(
            "HTTP/1.1 302 Found\r\nLocation: {ORIGIN}/final\r\nContent-Length: 0\r\n\r\n"
        );
    }
    let (status, body) = if matches!(behavior, Behavior::TargetError) {
        ("502 Bad Gateway", "<p>target-error</p>")
    } else {
        ("200 OK", "<p>factory-ok</p>")
    };
    format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nAccept-CH: Sec-CH-UA-Arch\r\nContent-Length: {}\r\n\r\n{body}",body.len())
}

async fn h2_origin(stream: Stream, state: Arc<State>) -> Result<(), String> {
    let mut connection = h2::server::handshake(stream)
        .await
        .map_err(|_| "h2 handshake failed")?;
    let mut requests = tokio::task::JoinSet::new();
    while let Some(request) = connection.accept().await {
        let Ok((request, response)) = request else {
            break;
        };
        let state = Arc::clone(&state);
        requests.spawn(async move { h2_request(request, response, state).await });
        while let Some(done) = requests.try_join_next() {
            done.unwrap()?;
        }
    }
    while let Some(done) = requests.join_next().await {
        done.unwrap()?;
    }
    Ok(())
}

async fn h2_request(
    mut request: http::Request<h2::RecvStream>,
    mut send: h2::server::SendResponse<bytes::Bytes>,
    state: Arc<State>,
) -> Result<(), String> {
    let mut observed = format!("{} {} HTTP/2\r\n", request.method(), request.uri().path());
    for (key, value) in request.headers() {
        observed.push_str(&format!("{key}: {}\r\n", value.to_str().unwrap()));
    }
    check_origin(&observed);
    state.origin_heads.lock().unwrap().push(observed);
    if request.method() == http::Method::POST {
        let chunk = request
            .body_mut()
            .data()
            .await
            .ok_or("upload supplied no data")?
            .map_err(|_| "upload read failed")?;
        state.payloads.lock().unwrap().push(chunk.to_vec());
        request
            .body_mut()
            .flow_control()
            .release_capacity(chunk.len())
            .map_err(|_| "upload flow failed")?;
        state.started.notify_one();
        let _ = futures_util::future::poll_fn(|cx| send.poll_reset(cx)).await;
        state.released.notify_one();
        return Ok(());
    }
    let response = http::Response::builder()
        .status(200)
        .header("content-type", "text/html")
        .header("accept-ch", "Sec-CH-UA-Arch")
        .body(())
        .unwrap();
    let mut body = send
        .send_response(response, false)
        .map_err(|_| "h2 response failed")?;
    body.send_data(bytes::Bytes::from_static(b"<p>factory-ok</p>"), true)
        .map_err(|_| String::from("h2 body failed"))
}

fn factory(calls: Arc<AtomicUsize>, trust: bool, http1: bool, timeout: Duration) -> ClientHints {
    ClientHints::with_client_builder(move || {
        calls.fetch_add(1, Ordering::SeqCst);
        let builder = if trust {
            net::client_builder_with_trust(CERT)?
        } else {
            net::client_builder()
        };
        let mut headers = crate::http_backend::header::HeaderMap::new();
        headers.insert(
            "x-factory-proof",
            crate::http_backend::header::HeaderValue::from_static("kept"),
        );
        let builder = builder
            .no_proxy()
            .default_headers(headers)
            .timeout(timeout)
            .pool_max_idle_per_host(0)
            .redirect(crate::http_backend::redirect::Policy::limited(20));
        Ok(if http1 { builder.http1_only() } else { builder })
    })
}

fn opts(hints: &ClientHints) -> FetchOptions<'_> {
    FetchOptions {
        client_hints: Some(hints),
        ..Default::default()
    }
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(8), future)
        .await
        .expect("factory fixture deadline")
}

async fn ordinary(outer_tls: bool) {
    let proxy = Proxy::start(outer_tls, Behavior::Normal).await;
    proxy.configure(outer_tls);
    let calls = Arc::new(AtomicUsize::new(0));
    let hints = factory(Arc::clone(&calls), true, true, Duration::from_secs(3));
    let response = bounded(net::fetch_html(&format!("{ORIGIN}/start"), opts(&hints)))
        .await
        .unwrap();
    assert_eq!(response.final_url, format!("{ORIGIN}/final"));
    assert_eq!(response.status, 200);
    assert_eq!(response.html, "<p>factory-ok</p>");
    let clone = hints.clone();
    assert_eq!(
        bounded(net::fetch_html(&format!("{ORIGIN}/next"), opts(&clone)))
            .await
            .unwrap()
            .status,
        200
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "factory owns one shared manual pool"
    );
    assert_eq!(
        proxy.state.connections.load(Ordering::SeqCst),
        3,
        "caller disabled idle connection reuse"
    );
    let heads = proxy.state.origin_heads.lock().unwrap().clone();
    assert_eq!(heads.len(), 3);
    assert!(heads
        .iter()
        .all(|head| header(head, "proxy-authorization").is_none()));
    assert!(header(&heads[0], "sec-ch-ua-arch").is_none());
    let architecture = format!(
        "\"{}\"",
        crate::fingerprint::default_profile().architecture()
    );
    assert_eq!(
        header(&heads[2], "sec-ch-ua-arch"),
        Some(architecture.as_str()),
        "origin hint opt-in must survive redirects and clones"
    );
    proxy.finish().await;
}

async fn denied_redirect() {
    let proxy = Proxy::start(false, Behavior::BlockedRedirect).await;
    proxy.configure(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let access = crate::network_access::NetworkAccess::default();
    access.set_allowed_hosts(&["127.0.0.1".into()]).unwrap();
    let hints =
        factory(Arc::clone(&calls), true, true, Duration::from_secs(3)).with_network_access(access);
    let error = bounded(net::fetch_html(&format!("{ORIGIN}/redirect"), opts(&hints)))
        .await
        .err()
        .unwrap();
    assert!(error.message.contains("DOMAIN_NOT_ALLOWED"));
    assert_eq!(
        proxy.state.proxy_heads.lock().unwrap().len(),
        1,
        "builder redirect policy cannot bypass admission"
    );
    assert_eq!(proxy.state.origin_heads.lock().unwrap().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    proxy.finish().await;
}

async fn untrusted(outer_tls: bool) {
    let proxy = Proxy::start(outer_tls, Behavior::Untrusted).await;
    proxy.configure(outer_tls);
    let hints = factory(
        Arc::new(AtomicUsize::new(0)),
        false,
        true,
        Duration::from_secs(2),
    );
    let error = bounded(net::fetch_html(&format!("{ORIGIN}/private"), opts(&hints)))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Network);
    assert!(!error.message.contains(SECRET));
    bounded(proxy.state.started.notified()).await;
    assert_eq!(proxy.state.tls_failures.load(Ordering::SeqCst), 1);
    assert!(
        proxy.state.origin_heads.lock().unwrap().is_empty(),
        "untrusted TLS cannot carry origin application bytes"
    );
    proxy.finish().await;
}

async fn timed_out_or_cancelled(cancel: bool) {
    let proxy = Proxy::start(false, Behavior::Hold).await;
    proxy.configure(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let timeout = if cancel {
        Duration::from_secs(4)
    } else {
        Duration::from_millis(200)
    };
    let hints = factory(Arc::clone(&calls), true, true, timeout);
    let work = tokio::spawn(async move {
        net::fetch_html("http://never-resolve.invalid/held", opts(&hints)).await
    });
    bounded(proxy.state.started.notified()).await;
    if cancel {
        work.abort();
        assert!(work.await.unwrap_err().is_cancelled());
    } else {
        let error = bounded(work).await.unwrap().err().unwrap();
        assert!(!error.message.contains(SECRET));
    }
    bounded(proxy.state.released.notified()).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    proxy.finish().await;
}

async fn upload_cancellation() {
    let proxy = Proxy::start(false, Behavior::H2Upload).await;
    proxy.configure(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let hints = factory(Arc::clone(&calls), true, false, Duration::from_secs(4));
    assert_eq!(
        bounded(net::fetch_html(&format!("{ORIGIN}/prime"), opts(&hints)))
            .await
            .unwrap()
            .status,
        200
    );
    let (sender, body) = crate::upload::upload_channel(1024);
    sender.write(b"owned-upload".to_vec()).await.unwrap();
    let owned = hints.clone();
    let work = tokio::spawn(async move {
        net::fetch_html(
            &format!("{ORIGIN}/upload"),
            FetchOptions {
                method: Some("POST".into()),
                upload_body: Some(body),
                client_hints: Some(&owned),
                ..Default::default()
            },
        )
        .await
    });
    bounded(proxy.state.started.notified()).await;
    work.abort();
    assert!(work.await.unwrap_err().is_cancelled());
    bounded(proxy.state.released.notified()).await;
    assert!(
        bounded(sender.write(b"must-not-send".to_vec()))
            .await
            .is_err(),
        "cancellation must release the upload receiver"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "manual and upload pools each use the supplied factory once"
    );
    assert_eq!(
        *proxy.state.payloads.lock().unwrap(),
        vec![b"owned-upload".to_vec()]
    );
    let heads = proxy.state.origin_heads.lock().unwrap().clone();
    assert_eq!(heads.len(), 2);
    assert!(heads[1].starts_with("POST /upload"));
    assert!(header(&heads[1], "sec-ch-ua-arch").is_some());
    proxy.finish().await;
}

async fn invalid_or_refused(invalid: bool) {
    let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/must-not-arrive", direct.local_addr().unwrap());
    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let refused = unused.local_addr().unwrap();
    drop(unused);
    let proxy = if invalid {
        format!("http://alice:{SECRET}@proxy.invalid/bad-path")
    } else {
        format!("http://alice:{SECRET}@{refused}/")
    };
    std::env::set_var("TURBO_SURF_PROXY", proxy);
    let calls = Arc::new(AtomicUsize::new(0));
    let hints = factory(Arc::clone(&calls), true, true, Duration::from_millis(300));
    for _ in 0..2 {
        let error = bounded(net::fetch_html(&target, opts(&hints)))
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, ErrorCode::Network);
        assert!(!error.message.contains(SECRET));
        assert!(!error.message.contains("alice"));
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        usize::from(!invalid),
        "failed transport must not replace the factory pool"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err(),
        "proxy error cannot fall back to origin"
    );
}

async fn target_error() {
    let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = Proxy::start(false, Behavior::TargetError).await;
    proxy.configure(false);
    let hints = factory(
        Arc::new(AtomicUsize::new(0)),
        true,
        true,
        Duration::from_secs(2),
    );
    let target = format!("http://{}/target-error", direct.local_addr().unwrap());
    let result = bounded(net::fetch_html(&target, opts(&hints)))
        .await
        .unwrap();
    assert_eq!(result.status, 502);
    assert_eq!(result.html, "<p>target-error</p>");
    assert_eq!(proxy.state.proxy_heads.lock().unwrap().len(), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err()
    );
    proxy.finish().await;
}

#[cfg(not(feature = "impersonate"))]
struct DnsSpy(Arc<AtomicUsize>);
#[cfg(not(feature = "impersonate"))]
impl reqwest::dns::Resolve for DnsSpy {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(std::io::Error::other("DNS must not run for an opaque client").into())
        })
    }
}

#[cfg(not(feature = "impersonate"))]
async fn opaque_client() {
    let proxy = Proxy::start(false, Behavior::Normal).await;
    proxy.configure(false);
    let dns = Arc::new(AtomicUsize::new(0));
    let raw = reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(DnsSpy(Arc::clone(&dns))))
        .build()
        .unwrap();
    let factory_calls = Arc::new(AtomicUsize::new(0));
    let hints = factory(
        Arc::clone(&factory_calls),
        true,
        true,
        Duration::from_secs(2),
    );
    for hint in [None, Some(&hints)] {
        let error = net::fetch_html(
            "http://opaque-origin.invalid/must-not-arrive",
            FetchOptions {
                client: Some(&raw),
                client_hints: hint,
                ..Default::default()
            },
        )
        .await
        .err()
        .unwrap();
        assert!(error.message.contains("externally supplied rustls client"));
    }
    assert_eq!(dns.load(Ordering::SeqCst), 0);
    assert_eq!(factory_calls.load(Ordering::SeqCst), 0);
    assert_eq!(proxy.state.connections.load(Ordering::SeqCst), 0);
    proxy.finish().await;
}

async fn isolated(case: &str) {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--ignored",
            "--exact",
            "client_factory_tests::factory_child",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("TURBO_SURF_FACTORY_CASE", case)
        .kill_on_drop(true);
    for key in [
        "TURBO_SURF_PROXY",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "TURBO_SURF_ALLOWED_ORIGINS",
    ] {
        command.env_remove(key);
    }
    let output = tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .expect("isolated factory case deadline")
        .unwrap();
    assert!(
        output.status.success(),
        "{case}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "isolated fixture; every regular wrapper invokes it with explicit case before native transport starts"]
async fn factory_child() {
    let case = std::env::var("TURBO_SURF_FACTORY_CASE").expect("fixture requires an isolated case");
    match case.as_str() {
        "http-proxy" => ordinary(false).await,
        "https-proxy" => ordinary(true).await,
        "redirect-admission" => denied_redirect().await,
        "untrusted-origin" => untrusted(false).await,
        "untrusted-proxy" => untrusted(true).await,
        "caller-timeout" => timed_out_or_cancelled(false).await,
        "cancellation" => timed_out_or_cancelled(true).await,
        "upload-cancel" => upload_cancellation().await,
        "invalid-proxy" => invalid_or_refused(true).await,
        "refused-proxy" => invalid_or_refused(false).await,
        "target-error" => target_error().await,
        #[cfg(not(feature = "impersonate"))]
        "opaque-client" => opaque_client().await,
        _ => panic!("unknown isolated factory case"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn custom_factory_retains_private_trust_headers_pooling_and_hints_through_both_proxy_types() {
    for case in ["http-proxy", "https-proxy"] {
        isolated(case).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn factory_redirects_retain_authority_and_never_weaken_tls_validation() {
    for case in ["redirect-admission", "untrusted-origin", "untrusted-proxy"] {
        isolated(case).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn caller_timeout_cancel_and_streaming_upload_release_owned_resources() {
    for case in ["caller-timeout", "cancellation", "upload-cancel"] {
        isolated(case).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn factory_errors_never_fall_back_to_origin_or_rebuild_a_failed_connection_pool() {
    for case in ["invalid-proxy", "refused-proxy", "target-error"] {
        isolated(case).await;
    }
}

#[cfg(not(feature = "impersonate"))]
#[tokio::test(flavor = "current_thread")]
async fn opaque_rustls_clients_fail_before_dns_or_contact_even_with_factory_hints() {
    isolated("opaque-client").await;
}

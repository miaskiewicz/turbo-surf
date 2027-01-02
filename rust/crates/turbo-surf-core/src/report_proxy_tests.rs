//! Real report bytes over an owned proxy and a separate origin.
use super::*;
use crate::raw_proxy_test_support::{
    header, request_head, Outer, Proxy, Reply, Route, PROXY_CERT, PROXY_KEY,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

const BODY: &[u8] = b"[ { \"type\": \"csp-violation\", \"body\": { \"lineNumber\": 7 } } ]";
const CHILD: &str = "net::report_proxy_tests::report_proxy_child";
const BUDGET: Duration = Duration::from_secs(5);

struct Peer<T>(Option<tokio::task::JoinHandle<T>>);
impl<T> Drop for Peer<T> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}
impl<T: Send + 'static> Peer<T> {
    fn spawn(future: impl std::future::Future<Output = T> + Send + 'static) -> Self {
        Self(Some(tokio::spawn(future)))
    }
    async fn finish(mut self) -> T {
        let mut task = self.0.take().unwrap();
        let result = tokio::time::timeout(BUDGET, &mut task).await;
        if result.is_err() {
            task.abort();
            let _ = task.await;
            panic!("report fixture peer deadline");
        }
        result.unwrap().unwrap()
    }
}

fn tls_acceptor() -> tokio_rustls::TlsAcceptor {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![rustls::pki_types::CertificateDer::from(PROXY_CERT.to_vec())],
        rustls::pki_types::PrivatePkcs8KeyDer::from(PROXY_KEY.to_vec()).into(),
    )
    .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

#[derive(Debug)]
struct Received {
    peer: SocketAddr,
    sni: Option<String>,
    head: String,
    body: Vec<u8>,
    close: OriginClose,
}

#[derive(Debug, PartialEq, Eq)]
enum OriginClose {
    Eof,
    Unclean(std::io::ErrorKind),
}

async fn origin_close(stream: &mut (impl AsyncRead + Unpin)) -> OriginClose {
    let mut byte = [0];
    match tokio::time::timeout(BUDGET, stream.read(&mut byte))
        .await
        .expect("origin close deadline")
    {
        Ok(0) => OriginClose::Eof,
        Err(error) => match error.kind() {
            std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof => OriginClose::Unclean(error.kind()),
            _ => panic!("unexpected origin close failure: {error}"),
        },
        Ok(_) => panic!("report wrote more bytes after the response"),
    }
}

async fn receive(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> (String, Vec<u8>, OriginClose) {
    let head = request_head(stream).await.unwrap();
    let size: usize = header(&head, "content-length").unwrap().parse().unwrap();
    assert!(size <= 64 * 1024);
    let mut body = vec![0; size];
    stream.read_exact(&mut body).await.unwrap();
    stream.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /must-not-follow\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
    stream.shutdown().await.unwrap();
    let close = origin_close(stream).await;
    (head, body, close)
}

async fn origin(listener: Arc<TcpListener>, secure: bool) -> Received {
    let (mut socket, peer) = listener.accept().await.unwrap();
    let (sni, head, body, close) = if secure {
        let mut tls = tls_acceptor().accept(socket).await.unwrap();
        let sni = tls.get_ref().1.server_name().map(str::to_owned);
        let (head, body, close) = receive(&mut tls).await;
        (sni, head, body, close)
    } else {
        let (head, body, close) = receive(&mut socket).await;
        (None, head, body, close)
    };
    Received {
        peer,
        sni,
        head,
        body,
        close,
    }
}

fn start_child(proxy: &str, url: &str, case: &str, modern: bool) -> tokio::process::Child {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", CHILD, "--nocapture"])
        .env("SURF_REPORT_PROXY_CASE", case)
        .env("SURF_REPORT_PROXY_URL", url)
        .env("SURF_REPORT_MODERN", if modern { "1" } else { "0" })
        .env("TURBO_SURF_PROXY", proxy)
        .stdin(std::process::Stdio::piped())
        .kill_on_drop(true);
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "TURBO_SURF_ALLOWED_HOSTS",
        "TURBO_SURF_ALLOWED_ORIGINS",
    ] {
        command.env_remove(name);
    }
    command.spawn().unwrap()
}

async fn finish_child(mut process: tokio::process::Child, case: &str) {
    let status = tokio::time::timeout(BUDGET, process.wait()).await;
    if status.is_err() {
        process.kill().await.unwrap();
        let _ = process.wait().await;
        panic!("report child deadline");
    }
    assert!(
        status.unwrap().unwrap().success(),
        "report child failed: {case}"
    );
}

async fn child(proxy: &str, url: &str, case: &str, modern: bool) {
    finish_child(start_child(proxy, url, case, modern), case).await;
}

async fn cancel_at_parent_phase(
    request: impl std::future::Future<Output = Result<ReportResponse, HttpError>>,
) {
    let (sent, canceled) = tokio::sync::oneshot::channel();
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut byte = [0];
        let read = std::io::stdin().read_exact(&mut byte);
        let _ = sent.send((read, byte));
    });
    tokio::select! {
        result = request => panic!("held report completed before parent cancellation: {:?}", result.map(|value| value.status)),
        control = canceled => {
            let (read, byte) = control.unwrap();
            read.unwrap();
            assert_eq!(byte, [b'x']);
        },
        _ = tokio::time::sleep(Duration::from_secs(4)) => panic!("report cancellation control deadline"),
    }
    reader.join().unwrap();
    // The request future is gone; its ReportClient stays owned by the caller.
    await_parent_exit_ack().await;
}

async fn await_parent_exit_ack() {
    let (sent, received) = tokio::sync::oneshot::channel();
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut byte = [0];
        let read = std::io::stdin().read_exact(&mut byte);
        let _ = sent.send((read, byte));
    });
    let (read, byte) = tokio::time::timeout(Duration::from_secs(4), received)
        .await
        .expect("report exit acknowledgement deadline")
        .unwrap();
    read.unwrap();
    assert_eq!(byte, [b'y']);
    reader.join().unwrap();
}

fn headers() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("content-type".into(), "application/reports+json".into()),
        ("origin".into(), "https://source.test".into()),
        ("x-report-proof".into(), "kept".into()),
        ("authorization".into(), "Bearer origin-only".into()),
    ])
}

#[tokio::test]
#[ignore = "isolated fixed-proxy child, called by report proxy tests"]
async fn report_proxy_child() {
    let case = std::env::var("SURF_REPORT_PROXY_CASE").expect("owned test child case");
    let url = std::env::var("SURF_REPORT_PROXY_URL").unwrap();
    let modern = std::env::var("SURF_REPORT_MODERN").unwrap() == "1";
    #[cfg(not(feature = "impersonate"))]
    if case == "socks-auth" {
        for url in ["http://localhost/report", "https://localhost/report"] {
            assert!(crate::raw_proxy::forward_auth(&url.parse().unwrap())
                .unwrap()
                .is_none());
        }
        return;
    }
    let mut client = if case == "untrusted" {
        build_report_client()
    } else {
        report_client_with_trust(PROXY_CERT).unwrap()
    };
    if matches!(case.as_str(), "offline" | "denied") {
        let conditions = crate::network_conditions::NetworkConditions::default();
        if case == "offline" {
            conditions.set_offline(true);
        } else {
            conditions
                .access()
                .set_allowed_hosts(&["other.test".into()])
                .unwrap();
        }
        client = client.with_network_conditions(conditions);
    }
    let headers = headers();
    let request = send_report_request(&client, "POST", &url, &headers, BODY.to_vec(), modern);
    match case.as_str() {
        "ok" => assert_eq!(request.await.unwrap().status, 307),
        "cancel" => cancel_at_parent_phase(request).await,
        "offline" => assert_eq!(request.await.err().unwrap().message, "Network is offline"),
        "denied" => assert!(request
            .await
            .err()
            .unwrap()
            .message
            .contains("DOMAIN_NOT_ALLOWED")),
        _ => {
            let error = request.await.err().unwrap();
            assert!(!error.message.contains("user:pass"));
            assert!(!error.message.contains("dXNlcjpwYXNz"));
        }
    }
    drop(client);
}

fn check_origin(actual: &Received, authority: &str, secure: bool, modern: bool) {
    assert!(
        actual.head.starts_with("POST /report?keep=1 HTTP/1.1\r\n"),
        "{}",
        actual.head
    );
    assert_eq!(header(&actual.head, "host"), Some(authority));
    assert_eq!(
        header(&actual.head, "content-type"),
        Some("application/reports+json")
    );
    assert_eq!(header(&actual.head, "origin"), Some("https://source.test"));
    assert_eq!(header(&actual.head, "x-report-proof"), Some("kept"));
    assert_eq!(
        header(&actual.head, "authorization"),
        Some("Bearer origin-only")
    );
    assert!(header(&actual.head, "proxy-authorization").is_none());
    if modern {
        assert!(
            header(&actual.head, "accept").is_none(),
            "modern report gained Accept"
        );
    }
    assert_eq!(actual.body, BODY);
    if !secure {
        assert_eq!(
            actual.close,
            OriginClose::Eof,
            "plain origin requires a clean peer EOF"
        );
    } else if let OriginClose::Unclean(kind) = actual.close {
        // TLS close_notify is not required when a discarded report response is closed.
        // Keep this distinct from an observed clean EOF in the fixture receipt.
        eprintln!("report origin TLS close was unclean: {kind:?}");
    }
    assert_eq!(actual.sni.as_deref(), secure.then_some("localhost"));
}

async fn roundtrip(outer: Outer, secure: bool, modern: bool) {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let address = listener.local_addr().unwrap();
    let authority = format!("localhost:{}", address.port());
    let mut proxy = Proxy::start(
        Route {
            authority: authority.clone(),
            target: address,
        },
        outer,
        Reply::Relay,
    )
    .await;
    let server = Peer::spawn(origin(listener.clone(), secure));
    let scheme = if secure { "https" } else { "http" };
    let url = format!("{scheme}://{authority}/report?keep=1");
    child(
        &proxy.url().replacen("://", "://user:pass@", 1),
        &url,
        "ok",
        modern,
    )
    .await;
    let observed = proxy.observed().await;
    let actual = server.finish().await;
    check_origin(&actual, &authority, secure, modern);
    assert_eq!(
        observed.upstream,
        Some(actual.peer),
        "proxy must own exact origin source port"
    );
    assert_eq!(
        observed.outer_sni.as_deref(),
        matches!(outer, Outer::Tls).then_some("localhost")
    );
    assert_eq!(
        header(&observed.head, "proxy-authorization"),
        Some("Basic dXNlcjpwYXNz")
    );
    if secure {
        assert!(observed
            .head
            .starts_with(&format!("CONNECT {authority} HTTP/1.1\r\n")));
        assert!(header(&observed.head, "authorization").is_none());
    } else {
        assert!(observed
            .head
            .starts_with(&format!("POST {url} HTTP/1.1\r\n")));
    }
    let completed = proxy.finish().await.unwrap();
    assert_eq!(completed.accepted, 1);
    assert!(completed.client_to_origin > 0 && completed.origin_to_client > 0);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err(),
        "report followed redirect or tried direct fallback"
    );
}

#[tokio::test]
async fn modern_and_legacy_reports_keep_wire_bytes_and_proxy_hop_auth_on_http_and_https_routes() {
    for outer in [Outer::Plain, Outer::Tls] {
        for secure in [false, true] {
            for modern in [false, true] {
                roundtrip(outer, secure, modern).await;
            }
        }
    }
}

#[tokio::test]
async fn modern_and_legacy_report_cancellation_closes_connect_and_outer_tls_waits() {
    for modern in [false, true] {
        for outer in [Outer::Plain, Outer::HoldTls] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut proxy = Proxy::start(
                Route {
                    authority: format!("localhost:{}", address.port()),
                    target: address,
                },
                outer,
                Reply::Hold,
            )
            .await;
            let url = format!("https://localhost:{}/report", address.port());
            let mut process = start_child(&proxy.url(), &url, "cancel", modern);
            let observed = proxy.observed().await;
            assert!(observed.upstream.is_none());
            let mut control = process.stdin.take().unwrap();
            control.write_all(b"x").await.unwrap();
            assert!(
                process.try_wait().unwrap().is_none(),
                "report child exited before cancellation proof"
            );
            let completed = proxy.finish().await.unwrap();
            if matches!(outer, Outer::HoldTls) {
                assert!(
                    completed.client_to_origin > 0,
                    "outer TLS cancellation must follow an actual TLS handshake record"
                );
            }
            assert!(completed.peer_eof, "canceled report kept its proxy socket");
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err(),
                "canceled proxy request contacted origin"
            );
            assert!(
                process.try_wait().unwrap().is_none(),
                "report client/process drop masked request cancellation"
            );
            control.write_all(b"y").await.unwrap();
            drop(control);
            finish_child(process, "cancel").await;
        }
    }
}

#[tokio::test]
async fn report_context_authority_and_offline_state_reject_before_proxy_contact() {
    for modern in [false, true] {
        for case in ["offline", "denied"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            child(
                &format!("http://{}", listener.local_addr().unwrap()),
                "https://localhost/report",
                case,
                modern,
            )
            .await;
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err()
            );
        }
    }
}

async fn trust_rejection(outer: Outer, modern: bool, host: &str, case: &str) {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let address = listener.local_addr().unwrap();
    let mut proxy = Proxy::start(
        Route {
            authority: format!("{host}:{}", address.port()),
            target: address,
        },
        outer,
        Reply::Relay,
    )
    .await;
    let outer_rejected = matches!(outer, Outer::Tls) && case == "untrusted";
    let origin = if outer_rejected {
        None
    } else {
        let listener = listener.clone();
        Some(Peer::spawn(async move {
            let (socket, peer) = listener.accept().await.unwrap();
            assert!(
                tls_acceptor().accept(socket).await.is_err(),
                "invalid target trust or name accepted application TLS"
            );
            peer
        }))
    };
    let url = format!("https://{host}:{}/report", address.port());
    child(&proxy.url(), &url, case, modern).await;
    if let Some(origin) = origin {
        let observed = proxy.observed().await;
        assert_eq!(observed.upstream, Some(origin.finish().await));
        // TLS alerts may end a transparent relay with a reset on either backend.
        if let Err(error) = proxy.finish().await {
            assert!(
                error.starts_with("proxy relay:") && !error.contains("deadline"),
                "unexpected fixture failure: {error}"
            );
        }
    } else {
        let error = proxy
            .finish()
            .await
            .expect_err("untrusted proxy TLS accepted");
        assert!(error.starts_with("proxy TLS:"), "{error}");
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err(),
        "trust failure retried directly"
    );
}

#[tokio::test]
async fn untrusted_proxy_or_target_ca_is_rejected_without_direct_fallback() {
    for modern in [false, true] {
        trust_rejection(Outer::Plain, modern, "localhost", "untrusted").await;
        trust_rejection(Outer::Tls, modern, "localhost", "untrusted").await;
    }
}

#[tokio::test]
async fn trusted_proxy_and_target_ca_still_rejects_the_wrong_target_name() {
    for modern in [false, true] {
        trust_rejection(Outer::Tls, modern, "wrong-name.test", "wrong-name").await;
    }
}

#[tokio::test]
async fn malformed_refused_and_rejected_proxy_routes_never_contact_report_origin() {
    for modern in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("https://localhost:{}/report", address.port());
        child("http://user:pass@invalid proxy", &url, "invalid", modern).await;
        let refused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("http://{}", refused.local_addr().unwrap());
        drop(refused);
        child(&proxy_url, &url, "refused", modern).await;
        for reply in [
            Reply::Reject(407),
            Reply::Bytes(b"not HTTP\r\n\r\n".to_vec()),
        ] {
            let mut proxy = Proxy::start(
                Route {
                    authority: format!("localhost:{}", address.port()),
                    target: address,
                },
                Outer::Plain,
                reply,
            )
            .await;
            child(
                &proxy.url().replacen("://", "://user:pass@", 1),
                &url,
                "rejected",
                modern,
            )
            .await;
            assert!(proxy.observed().await.upstream.is_none());
            proxy.finish().await.unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
}

#[test]
fn invalid_report_der_does_not_disable_verification() {
    assert!(report_client_with_trust(b"not a certificate").is_err());
}

#[cfg(not(feature = "impersonate"))]
#[tokio::test]
async fn socks_routes_never_add_http_proxy_authentication() {
    child(
        "socks5://127.0.0.1:9",
        "http://localhost/report",
        "socks-auth",
        true,
    )
    .await;
}

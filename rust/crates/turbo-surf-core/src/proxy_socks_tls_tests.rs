//! Real SOCKS tunnels relay to a distinct private-CA TLS origin; no client stubs.
//! Include as `#[path = "proxy_socks_tls_tests.rs"] mod socks_tls_tests;` in proxy_config.
use super::{http, Setting};
use std::ffi::OsStr;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
const KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_key.der");
const BODY: &str = "<p>socks-tls-ok</p>";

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
        let result = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
        if result.is_err() {
            task.abort();
            let _ = task.await;
            panic!("SOCKS TLS fixture peer deadline");
        }
        result.unwrap().unwrap()
    }
}

#[derive(Debug)]
enum Origin {
    Accepted(String),
    Rejected,
}

fn acceptor() -> tokio_rustls::TlsAcceptor {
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
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

async fn request_head(stream: &mut (impl AsyncRead + Unpin)) -> Result<String, String> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() == 16_384 {
            return Err("origin request head exceeds bound".into());
        }
        let mut byte = [0];
        if stream
            .read(&mut byte)
            .await
            .map_err(|_| "origin head read failed")?
            == 0
        {
            return Err("origin closed before HTTP head".into());
        }
        bytes.push(byte[0]);
    }
    String::from_utf8(bytes).map_err(|_| "origin HTTP head is not UTF-8".into())
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

async fn socks4(socket: &mut TcpStream, port: u16) {
    let mut fixed = [0; 8];
    socket.read_exact(&mut fixed).await.unwrap();
    assert_eq!(&fixed[..2], &[4, 1]);
    assert_eq!(
        u16::from_be_bytes([fixed[2], fixed[3]]),
        port,
        "SOCKS4 target port changed"
    );
    assert_eq!(
        &fixed[4..],
        &Ipv4Addr::LOCALHOST.octets(),
        "SOCKS4 target IP changed"
    );
    assert_eq!(
        socket.read_u8().await.unwrap(),
        0,
        "SOCKS4 must terminate an empty USERID once"
    );
}

async fn socks5(socket: &mut TcpStream, port: u16) {
    let mut greeting = [0; 3];
    socket.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 1, 0]);
    socket.write_all(&[5, 0]).await.unwrap();
    let mut fixed = [0; 4];
    socket.read_exact(&mut fixed).await.unwrap();
    assert_eq!(
        fixed,
        [5, 1, 0, 3],
        "SOCKS5/5h must retain the target name for proxy DNS"
    );
    let size = socket.read_u8().await.unwrap() as usize;
    assert!((1..=255).contains(&size));
    let mut name = vec![0; size];
    socket.read_exact(&mut name).await.unwrap();
    assert_eq!(name, b"localhost");
    assert_eq!(
        socket.read_u16().await.unwrap(),
        port,
        "SOCKS5 target port changed"
    );
}

async fn relay(
    listener: Arc<TcpListener>,
    target: SocketAddr,
    scheme: String,
    source: tokio::sync::oneshot::Sender<SocketAddr>,
) -> std::io::Result<(u64, u64)> {
    let (mut client, peer) = listener.accept().await?;
    assert!(peer.ip().is_loopback());
    if scheme == "socks4" {
        socks4(&mut client, target.port()).await;
    } else {
        socks5(&mut client, target.port()).await;
    }
    let mut upstream = TcpStream::connect(target).await?;
    let bound = upstream.local_addr()?;
    source.send(bound).unwrap();
    let port = bound.port().to_be_bytes();
    let reply = if scheme == "socks4" {
        vec![0, 90, port[0], port[1], 127, 0, 0, 1]
    } else {
        vec![5, 0, 0, 1, 127, 0, 0, 1, port[0], port[1]]
    };
    client.write_all(&reply).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await
}

async fn origin(
    listener: Arc<TcpListener>,
    hostname: String,
    source: tokio::sync::oneshot::Receiver<SocketAddr>,
) -> Result<Origin, String> {
    let (socket, peer) = listener
        .accept()
        .await
        .map_err(|_| "TLS origin accept failed")?;
    let expected = source
        .await
        .map_err(|_| "SOCKS proxy did not own the origin connection")?;
    assert_eq!(
        peer, expected,
        "origin must see the proxy's exact forwarded source address and port"
    );
    let mut tls = match acceptor().accept(socket).await {
        Ok(tls) => tls,
        Err(_) => return Ok(Origin::Rejected),
    };
    let sni = tls.get_ref().1.server_name();
    if hostname == "localhost" {
        assert_eq!(sni, Some("localhost"));
    } else {
        assert!(
            sni.is_none(),
            "literal IP does not become the proxy hostname SNI"
        );
    }
    let head = request_head(&mut tls).await?;
    assert!(head.starts_with("GET /socks-tls HTTP/1.1\r\n"));
    assert_eq!(
        header(&head, "host"),
        Some(format!("{hostname}:{}", listener.local_addr().unwrap().port()).as_str())
    );
    assert!(
        header(&head, "proxy-authorization").is_none(),
        "proxy auth leaked into origin HTTP"
    );
    let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",BODY.len());
    tls.write_all(response.as_bytes())
        .await
        .map_err(|_| "TLS origin response failed")?;
    tls.shutdown()
        .await
        .map_err(|_| "TLS origin shutdown failed")?;
    // Drain the peer close so dropping a completed TLS origin does not reset a relay.
    let mut byte = [0];
    let closed = tokio::time::timeout(Duration::from_secs(1), tls.read(&mut byte))
        .await
        .map_err(|_| "TLS peer did not close after Connection: close")?;
    if matches!(closed,Ok(count) if count>0) {
        return Err("unexpected origin bytes after Connection: close".into());
    }
    Ok(Origin::Accepted(head))
}

fn client(scheme: &str, proxy: SocketAddr, trusted: bool) -> http::Client {
    let builder = if trusted {
        crate::net::client_builder_with_trust(CERT).unwrap()
    } else {
        crate::net::client_builder()
    };
    let builder = builder.resolve("localhost", "127.0.0.2:0".parse().unwrap());
    let setting = Setting::parse(Some(OsStr::new(&format!("{scheme}://{proxy}/"))));
    setting.check().unwrap();
    setting
        .apply(builder)
        .http1_only()
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
}

fn assert_relay(result: std::io::Result<(u64, u64)>, trusted: bool) {
    match result {
        Ok((sent, received)) => assert!(
            sent > 0 && received > 0,
            "SOCKS tunnel must carry a real TLS exchange"
        ),
        Err(error) => assert!(
            !trusted
                && matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::UnexpectedEof
                ),
            "unexpected relay failure: {error}"
        ),
    }
}

async fn roundtrip(scheme: &str, trusted: bool) {
    let target = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let proxy = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let target_addr = target.local_addr().unwrap();
    let hostname = if scheme == "socks4" {
        "127.0.0.1"
    } else {
        "localhost"
    };
    let (source, source_received) = tokio::sync::oneshot::channel();
    let proxy_peer = Peer::spawn(relay(
        Arc::clone(&proxy),
        target_addr,
        scheme.into(),
        source,
    ));
    let origin_peer = Peer::spawn(origin(
        Arc::clone(&target),
        hostname.into(),
        source_received,
    ));
    let client = client(scheme, proxy.local_addr().unwrap(), trusted);
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let response = client
            .get(format!(
                "https://{hostname}:{}/socks-tls",
                target_addr.port()
            ))
            .send()
            .await?;
        assert_eq!(response.status().as_u16(), 200);
        response.text().await
    })
    .await
    .expect("SOCKS TLS client deadline");
    drop(client);
    let actual = origin_peer.finish().await.unwrap();
    let moved = proxy_peer.finish().await;
    if trusted {
        assert_eq!(result.unwrap(), BODY);
        let Origin::Accepted(head) = actual else {
            panic!("trusted private CA handshake rejected")
        };
        assert!(header(&head, "proxy-authorization").is_none());
    } else {
        assert!(
            result.is_err(),
            "untrusted private CA must fail certificate verification"
        );
        assert!(
            matches!(actual, Origin::Rejected),
            "untrusted origin accepted application HTTP"
        );
    }
    assert_relay(moved, trusted);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), target.accept())
            .await
            .is_err(),
        "client retried by contacting TLS origin directly"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), proxy.accept())
            .await
            .is_err(),
        "unexpected unowned second SOCKS connection"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn trusted_private_ca_tls_reaches_the_origin_through_socks4_socks5_and_5h() {
    for scheme in ["socks4", "socks5", "socks5h"] {
        roundtrip(scheme, true).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn untrusted_private_ca_tls_stops_before_http_and_never_falls_back_to_direct() {
    for scheme in ["socks4", "socks5", "socks5h"] {
        roundtrip(scheme, false).await;
    }
}

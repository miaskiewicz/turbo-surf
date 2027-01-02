use super::*;
use crate::raw_proxy_test_support::{header, Outer, Proxy, Reply, Route, PROXY_CERT};
use ::http::HeaderValue;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn origin() -> (SocketAddr, tokio::task::JoinHandle<SocketAddr>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(4), async {
            let (mut stream, peer) = listener.accept().await.unwrap();
            let mut input = [0; 4];
            stream.read_exact(&mut input).await.unwrap();
            assert_eq!(&input, b"ping");
            stream.write_all(b"pong").await.unwrap();
            stream.shutdown().await.unwrap();
            peer
        })
        .await
        .unwrap()
    });
    (address, task)
}
fn route(proxy: &Proxy, kind: RawKind) -> RawRoute {
    RawRoute {
        kind,
        endpoint: proxy.url().parse().unwrap(),
        auth: Some(HeaderValue::from_static("Basic dXNlcjpwYXNz")),
    }
}
async fn exchange(connection: RawConnection) {
    let mut stream = TokioIo::new(connection);
    let buffers = [io::IoSlice::new(b"pi"), io::IoSlice::new(b"ng")];
    assert_eq!(stream.write_vectored(&buffers).await.unwrap(), 4);
    stream.flush().await.unwrap();
    let mut reply = [0; 4];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"pong");
    stream.shutdown().await.unwrap();
}

#[tokio::test]
async fn direct_https_raw_route_remains_tcp_for_the_outer_verified_tls_owner() {
    let (address, task) = origin().await;
    let mut connector = RawConnector::with_route(None, Mode::Tunnel, Ok(None)).unwrap();
    let connection = connector
        .call(format!("https://{address}/").parse().unwrap())
        .await
        .unwrap();
    assert!(!connection.connected().is_proxied());
    exchange(connection).await;
    task.await.unwrap();
}

#[tokio::test]
async fn http_and_verified_https_connect_keep_explicit_ports_and_auth_off_origin() {
    for outer in [Outer::Plain, Outer::Tls] {
        let (address, task) = origin().await;
        let mut proxy = Proxy::start(
            Route {
                authority: "localhost:80".into(),
                target: address,
            },
            outer,
            Reply::Relay,
        )
        .await;
        let mut connector = RawConnector::with_route(
            Some(PROXY_CERT),
            Mode::Tunnel,
            Ok(Some(route(&proxy, RawKind::Http))),
        )
        .unwrap();
        let connection = connector
            .call("ws://localhost:80/chat".parse().unwrap())
            .await
            .unwrap();
        assert!(!connection.connected().is_proxied());
        let observation = proxy.observed().await;
        assert!(observation
            .head
            .starts_with("CONNECT localhost:80 HTTP/1.1\r\n"));
        assert_eq!(
            header(&observation.head, "proxy-authorization"),
            Some("Basic dXNlcjpwYXNz")
        );
        exchange(connection).await;
        assert_eq!(observation.upstream, Some(task.await.unwrap()));
        let completion = proxy.finish().await.unwrap();
        assert!(completion.peer_eof);
    }
}

#[tokio::test]
async fn denied_and_malformed_connect_fail_without_origin_fallback() {
    for reply in [
        Reply::Reject(407),
        Reply::Bytes(b"HTTP/1.1 nope\r\n\r\n".to_vec()),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut proxy = Proxy::start(
            Route {
                authority: "localhost:443".into(),
                target: listener.local_addr().unwrap(),
            },
            Outer::Plain,
            reply,
        )
        .await;
        let mut connector =
            RawConnector::with_route(None, Mode::Tunnel, Ok(Some(route(&proxy, RawKind::Http))))
                .unwrap();
        let error = connector
            .call("wss://localhost/".parse().unwrap())
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Native raw proxy transport failed");
        assert!(!error.to_string().contains("dXNlcj"));
        assert!(proxy.observed().await.upstream.is_none());
        assert!(proxy.finish().await.unwrap().peer_eof);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn dropping_a_connect_or_proxy_tls_handshake_retires_the_owned_socket() {
    for (outer, reply) in [(Outer::Plain, Reply::Hold), (Outer::HoldTls, Reply::Relay)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut proxy = Proxy::start(
            Route {
                authority: "localhost:443".into(),
                target: listener.local_addr().unwrap(),
            },
            outer,
            reply,
        )
        .await;
        let mut connector = RawConnector::with_route(
            Some(PROXY_CERT),
            Mode::Tunnel,
            Ok(Some(route(&proxy, RawKind::Http))),
        )
        .unwrap();
        let task =
            tokio::spawn(async move { connector.call("wss://localhost/".parse().unwrap()).await });
        let observation = proxy.observed().await;
        assert!(observation.upstream.is_none());
        task.abort();
        assert!(task.await.err().unwrap().is_cancelled());
        let completion = proxy.finish().await.unwrap();
        assert!(completion.peer_eof);
        assert_eq!(completion.accepted, 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn wrong_proxy_trust_fails_before_connect_or_origin_contact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = Proxy::start(
        Route {
            authority: "localhost:443".into(),
            target: listener.local_addr().unwrap(),
        },
        Outer::Tls,
        Reply::Relay,
    )
    .await;
    let mut connector =
        RawConnector::with_route(None, Mode::Tunnel, Ok(Some(route(&proxy, RawKind::Http))))
            .unwrap();
    let error = connector
        .call("wss://localhost/".parse().unwrap())
        .await
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Native raw proxy transport failed");
    assert!(proxy.finish().await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(20), listener.accept())
            .await
            .is_err()
    );
}

async fn http_origin() -> (SocketAddr, tokio::task::JoinHandle<SocketAddr>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(4), async {
            let (mut stream, peer) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let byte = stream.read_u8().await.unwrap();
                head.push(byte);
                assert!(head.len() <= 8192);
            }
            let head = String::from_utf8(head).unwrap();
            assert!(head.starts_with("POST /reports?x HTTP/1.1\r\n"));
            assert_eq!(header(&head, "proxy-authorization"), None);
            assert_eq!(header(&head, "cookie"), Some("origin=only"));
            stream
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
            peer
        })
        .await
        .unwrap()
    });
    (address, task)
}

#[tokio::test]
async fn report_forward_metadata_drives_absolute_form_on_plain_and_tls_proxies() {
    for outer in [Outer::Plain, Outer::Tls] {
        let (address, task) = http_origin().await;
        let mut proxy = Proxy::start(
            Route {
                authority: "localhost:80".into(),
                target: address,
            },
            outer,
            Reply::Relay,
        )
        .await;
        let connector = RawConnector::with_route(
            Some(PROXY_CERT),
            Mode::Report,
            Ok(Some(route(&proxy, RawKind::Http))),
        )
        .unwrap();
        let client =
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build(connector);
        let request = ::http::Request::builder()
            .method("POST")
            .uri("http://localhost:80/reports?x")
            .header("proxy-authorization", "Basic dXNlcjpwYXNz")
            .header("cookie", "origin=only")
            .body(http_body_util::Full::new(bytes::Bytes::new()))
            .unwrap();
        let response = client.request(request).await.unwrap();
        assert_eq!(response.status(), 204);
        drop(response);
        drop(client);
        let observation = proxy.observed().await;
        assert!(observation
            .head
            .starts_with("POST http://localhost:80/reports?x HTTP/1.1\r\n"));
        assert_eq!(
            header(&observation.head, "proxy-authorization"),
            Some("Basic dXNlcjpwYXNz")
        );
        assert_eq!(observation.upstream, Some(task.await.unwrap()));
        assert!(proxy.finish().await.unwrap().peer_eof);
    }
}

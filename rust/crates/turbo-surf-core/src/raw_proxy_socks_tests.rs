use super::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn socks_proxy(kind: RawKind) -> (RawRoute, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (mut stream, _) = listener.accept().await.unwrap();
            if kind == RawKind::Socks4 {
                let mut request = [0; 9];
                stream.read_exact(&mut request).await.unwrap();
                assert_eq!(request, [4, 1, 4, 210, 127, 0, 0, 1, 0]);
                stream.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).await.unwrap();
            } else {
                let mut greeting = [0; 3];
                stream.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting, [5, 1, 0]);
                stream.write_all(&[5, 0]).await.unwrap();
                let mut head = [0; 4];
                stream.read_exact(&mut head).await.unwrap();
                assert_eq!(head, [5, 1, 0, 3]);
                let length = stream.read_u8().await.unwrap() as usize;
                let mut host = vec![0; length];
                stream.read_exact(&mut host).await.unwrap();
                assert_eq!(host, b"raw-route-only.invalid");
                assert_eq!(stream.read_u16().await.unwrap(), 1234);
                stream
                    .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                    .await
                    .unwrap();
            }
            let mut ping = [0; 4];
            stream.read_exact(&mut ping).await.unwrap();
            assert_eq!(&ping, b"ping");
            stream.write_all(b"pong").await.unwrap();
            let mut end = [0; 1];
            assert_eq!(stream.read(&mut end).await.unwrap(), 0);
        })
        .await
        .unwrap();
    });
    (
        RawRoute {
            kind,
            endpoint,
            auth: None,
        },
        task,
    )
}

#[tokio::test]
async fn socks4_sends_local_ipv4_and_socks5_sends_remote_domain_without_extra_bytes() {
    for (kind, target) in [
        (RawKind::Socks4, "ws://localhost:1234/"),
        (RawKind::Socks5, "wss://raw-route-only.invalid:1234/"),
    ] {
        let (route, task) = socks_proxy(kind).await;
        let mut connector = RawConnector::with_route(None, Mode::Tunnel, Ok(Some(route))).unwrap();
        let connection = connector.call(target.parse().unwrap()).await.unwrap();
        assert!(!connection.connected().is_proxied());
        let mut stream = TokioIo::new(connection);
        stream.write_all(b"ping").await.unwrap();
        let mut pong = [0; 4];
        stream.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"pong");
        stream.shutdown().await.unwrap();
        drop(stream);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn socks5_negotiation_denial_is_static_and_does_not_retry_directly() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greeting = [0; 3];
            stream.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 1, 0]);
            stream.write_all(&[5, 255]).await.unwrap();
            let mut end = [0; 1];
            assert_eq!(stream.read(&mut end).await.unwrap(), 0);
        })
        .await
        .unwrap();
    });
    let route = RawRoute {
        kind: RawKind::Socks5,
        endpoint,
        auth: None,
    };
    let mut connector = RawConnector::with_route(None, Mode::Tunnel, Ok(Some(route))).unwrap();
    let error = connector
        .call("wss://raw-route-only.invalid:1234/".parse().unwrap())
        .await
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Native raw proxy transport failed");
    task.await.unwrap();
}

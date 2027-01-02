use super::*;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn modes_define_dns_and_reject_auth() {
    for v in [
        "socks5://proxy.test",
        "socks5h://proxy.test/",
        "SOCKS5://proxy.test:1080/",
    ] {
        assert_eq!(proxy_url(v).unwrap().scheme(), "socks5h");
        validate_value(v).unwrap();
    }
    assert_eq!(proxy_url("socks4://proxy.test").unwrap().scheme(), "socks4");
    for scheme in ["socks4", "socks5", "socks5h"] {
        for auth in [
            "u:privatepass@",
            "u@",
            ":privatepass@",
            "@",
            ":@",
            "u%40n:privatepass@",
        ] {
            let v = format!("{scheme}://{auth}proxy.test/");
            assert_eq!(
                Setting::parse(Some(OsStr::new(&v))).check(),
                Err(SOCKS_AUTH)
            );
            assert!(!validate_value(&v).err().unwrap().contains("privatepass"));
            let mut r = crate::browser_sidecar::SidecarRequest::new("http://127.0.0.1/");
            r.proxy = Some(v);
            assert!(r.validate().is_err());
        }
    }
    assert!(validate_value("socks4a://proxy.test/").is_err());
    let mut r = crate::browser_sidecar::SidecarRequest::new("http://native-650.invalid/");
    r.proxy = Some("socks5h://proxy.test/".into());
    r.validate().unwrap();
    r.proxy = Some("socks4://proxy.test/".into());
    r.url = "http://[::1]/".into();
    assert!(r.validate().err().unwrap().contains("IPv4"));
}
#[test]
fn proxy_hosts_are_canonical_and_keep_the_port() {
    for (s, h) in [
        ("socks5://%65xample.test:80", "example.test"),
        ("socks5://täst.test:80", "xn--tst-qla.test"),
        ("socks4://EXAMPLE.test:80", "example.test"),
    ] {
        let u = proxy_url(s).unwrap();
        assert_eq!(u.host_str(), Some(h));
        assert_eq!(u.port(), Some(80));
    }
    for s in [
        "socks5://%40host/",
        "socks5://%2fhost/",
        "socks4://%23host/",
    ] {
        assert!(proxy_url(s).is_err());
    }
}
async fn head(s: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut b = Vec::new();
        while !b.ends_with(b"\r\n\r\n") {
            assert!(b.len() < 16384);
            b.push(s.read_u8().await.unwrap());
        }
        String::from_utf8(b).unwrap()
    })
    .await
    .unwrap()
}
async fn reply(s: &mut (impl tokio::io::AsyncWrite + Unpin)) {
    s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 15\r\nConnection: close\r\n\r\n<p>socks-ok</p>").await.unwrap();
}
async fn socks4(s: &mut tokio::net::TcpStream) -> (Ipv4Addr, u16) {
    let mut h = [0; 8];
    s.read_exact(&mut h).await.unwrap();
    assert_eq!(&h[..2], &[4, 1]);
    assert_eq!(s.read_u8().await.unwrap(), 0, "no SOCKS4 user ID");
    (
        Ipv4Addr::new(h[4], h[5], h[6], h[7]),
        u16::from_be_bytes([h[2], h[3]]),
    )
}
async fn socks5(s: &mut tokio::net::TcpStream) -> (String, u16) {
    let mut greeting = [0; 3];
    s.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 1, 0]);
    s.write_all(&[5, 0]).await.unwrap();
    let mut h = [0; 4];
    s.read_exact(&mut h).await.unwrap();
    assert_eq!(h, [5, 1, 0, 3], "remote DNS domain expected");
    let n = s.read_u8().await.unwrap() as usize;
    let mut host = vec![0; n];
    s.read_exact(&mut host).await.unwrap();
    let port = s.read_u16().await.unwrap();
    (String::from_utf8(host).unwrap(), port)
}
fn setting(s: &str, a: SocketAddr) -> Setting {
    Setting::parse(Some(OsStr::new(&format!("{s}://{a}/"))))
}

async fn roundtrip4(target: &str, builder: http::ClientBuilder, standard: bool) {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = proxy.local_addr().unwrap();
    let direct = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = direct.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (mut s, _) = proxy.accept().await.unwrap();
        let (ip, p) = socks4(&mut s).await;
        assert_eq!(ip, Ipv4Addr::LOCALHOST);
        assert_eq!(p, port);
        s.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).await.unwrap();
        let actual_head = head(&mut s).await;
        assert!(
            actual_head.starts_with("GET /route HTTP/1.1\r\n"),
            "actual tunneled HTTP head: {actual_head:?}"
        );
        reply(&mut s).await;
    });
    let configured = setting("socks4", endpoint);
    let builder = if standard {
        configured.standard(builder)
    } else {
        configured.apply(builder)
    };
    let client = builder.timeout(Duration::from_secs(5)).build().unwrap();
    let r = client
        .get(format!("http://{target}:{port}/route"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.text().await.unwrap(), "<p>socks-ok</p>");
    peer.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn socks4_standard_factory_handles_literal_and_dual_stack_localhost() {
    for name in ["127.0.0.1", "localhost"] {
        roundtrip4(name, crate::net::client_builder(), true).await;
    }
}
struct PinnedDns(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl http::dns::Resolve for PinnedDns {
    fn resolve(&self, name: http::dns::Name) -> http::dns::Resolving {
        if name.as_str() == "native-local-650.invalid" {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Box::pin(async {
            Ok(
                Box::new(vec!["127.0.0.1:0".parse::<SocketAddr>().unwrap()].into_iter())
                    as http::dns::Addrs,
            )
        })
    }
}
#[tokio::test]
async fn custom_caller_dns_is_preserved_by_generic_apply() {
    let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let builder =
        crate::net::client_builder().dns_resolver(std::sync::Arc::new(PinnedDns(called.clone())));
    roundtrip4("native-local-650.invalid", builder, false).await;
    assert!(called.load(std::sync::atomic::Ordering::SeqCst));
}
#[tokio::test]
async fn socks5_and_alias_send_domain_despite_a_native_host_override() {
    for scheme in ["socks5", "socks5h"] {
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = proxy.local_addr().unwrap();
        let direct = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = direct.local_addr().unwrap().port();
        let peer = tokio::spawn(async move {
            let (mut s, _) = proxy.accept().await.unwrap();
            let (h, p) = socks5(&mut s).await;
            assert_eq!(h, "native-650.invalid");
            assert_eq!(p, port);
            s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            assert!(head(&mut s).await.starts_with("GET /route HTTP/1.1\r\n"));
            reply(&mut s).await;
        });
        let b = crate::net::client_builder()
            .resolve("native-650.invalid", "127.0.0.1:0".parse().unwrap());
        let client = setting(scheme, endpoint)
            .apply(b)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let r = client
            .get(format!("http://native-650.invalid:{port}/route"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.text().await.unwrap(), "<p>socks-ok</p>");
        peer.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), direct.accept())
                .await
                .is_err()
        );
    }
}
#[tokio::test]
async fn denied_method_has_no_app_bytes_or_direct_fallback() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = proxy.local_addr().unwrap();
    let direct = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = direct.local_addr().unwrap().port();
    let peer = tokio::spawn(async move {
        let (mut s, _) = proxy.accept().await.unwrap();
        let mut g = [0; 3];
        s.read_exact(&mut g).await.unwrap();
        assert_eq!(g, [5, 1, 0]);
        s.write_all(&[5, 255]).await.unwrap();
        let mut b = [0; 1];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), s.read(&mut b))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    });
    let c = setting("socks5", endpoint)
        .apply(crate::net::client_builder())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    assert!(c
        .get(format!("http://127.0.0.1:{port}/route"))
        .send()
        .await
        .is_err());
    peer.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn timeout_and_drop_close_the_pending_socks_socket() {
    for cancel in [false, true] {
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = proxy.local_addr().unwrap();
        let (ready, started) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (mut s, _) = proxy.accept().await.unwrap();
            let _ = socks5(&mut s).await;
            ready.send(()).unwrap();
            let mut b = [0; 1];
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(3), s.read(&mut b))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
        });
        let budget = if cancel {
            Duration::from_secs(5)
        } else {
            Duration::from_millis(300)
        };
        let c = setting("socks5", endpoint)
            .apply(crate::net::client_builder())
            .timeout(budget)
            .build()
            .unwrap();
        let request =
            tokio::spawn(async move { c.get("http://native-650.invalid/route").send().await });
        started.await.unwrap();
        if cancel {
            request.abort();
            assert!(request.await.err().unwrap().is_cancelled());
        } else {
            assert!(request.await.unwrap().is_err());
        }
        peer.await.unwrap();
    }
}

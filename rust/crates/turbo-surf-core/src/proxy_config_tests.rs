use super::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn explicit_proxy_values_validate_without_exposing_credentials() {
    for value in [
        "http://proxy.example.test",
        "https://proxy.example.test:8443/",
        "http://user:p%2Bss@proxy.example.test/",
        "http://[::1]:8080/",
    ] {
        assert!(parse_proxy(value).is_ok());
    }
    let invalid = [
        "bad-proxy",
        " http://proxy.test/",
        "http://proxy.test/ ",
        "http://proxy.test/path",
        "http://proxy.test/?q=secret",
        "http://proxy.test/#secret",
        "http://proxy.test:99999/",
        "http://user%0A:privatepass@proxy.test/",
        "http://user%GG:privatepass@proxy.test/",
        "http://user%FF:privatepass@proxy.test/",
        "http://user%3Aname:privatepass@proxy.test/",
        "http://proxy.test/\n",
        "http:\\proxy.test",
        "https://",
        "http://user%:privatepass@proxy.test/",
    ];
    for value in invalid {
        let setting = Setting::parse(Some(OsStr::new(value)));
        assert_eq!(setting.check(), Err(INVALID));
        assert!(!setting.check().err().unwrap().contains("privatepass"));
    }
    assert!(parse_proxy(&format!("http://{}", "a".repeat(4097))).is_err());
    for scheme in ["socks4", "socks4a", "socks5", "socks5h", "ftp", "file"] {
        let value = format!("{scheme}://proxy.example.test/");
        assert_eq!(
            Setting::parse(Some(OsStr::new(&value))).check(),
            Err(UNSUPPORTED)
        );
    }
    assert!(Setting::parse(None).check().is_ok());
    assert!(matches!(
        Setting::parse(Some(OsStr::new(""))),
        Setting::Absent
    ));
}

#[cfg(unix)]
#[test]
fn non_unicode_proxy_settings_fail_closed() {
    use std::os::unix::ffi::OsStringExt;
    let value = std::ffi::OsString::from_vec(vec![0xff]);
    assert_eq!(Setting::parse(Some(&value)).check(), Err(INVALID));
}

#[test]
fn credential_decoding_preserves_plus_and_checks_escapes_and_controls() {
    assert_eq!(credential("user+p%2Bss").unwrap(), "user+p+ss");
    assert_eq!(credential("percent%25ok").unwrap(), "percent%ok");
    assert_eq!(credential("").unwrap(), "");
    for value in ["%", "%2", "%GG", "%0D", "%FF"] {
        assert!(credential(value).is_err());
    }
    assert!(credential(&"x".repeat(1025)).is_err());
}

async fn request_head(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut data = Vec::new();
        while !data.ends_with(b"\r\n\r\n") {
            assert!(data.len() < 16384);
            data.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(data).unwrap()
    })
    .await
    .unwrap()
}

fn proxy_auth(head: &str) -> Option<&str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"))
        .map(|(_, value)| value.trim())
}

async fn proxy_reply(stream: &mut (impl tokio::io::AsyncWrite + Unpin)) {
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 15\r\nConnection: close\r\n\r\n<p>proxy-ok</p>").await.unwrap();
}

fn setting_for(address: std::net::SocketAddr) -> Setting {
    Setting::parse(Some(OsStr::new(&format!("http://alice:p%2Bss@{address}/"))))
}

#[tokio::test]
async fn explicit_http_proxy_owns_the_connection_and_receives_decoded_basic_auth() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let setting = setting_for(listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let head = request_head(&mut socket).await;
        assert!(
            head.starts_with("GET http://never-resolve.invalid/proxy?test=1 HTTP/1.1\r\n"),
            "{head}"
        );
        assert_eq!(proxy_auth(&head), Some("Basic YWxpY2U6cCtzcw=="));
        proxy_reply(&mut socket).await;
    });
    let client = setting
        .apply(crate::net::client_builder())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .get("http://never-resolve.invalid/proxy?test=1")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.text().await.unwrap(), "<p>proxy-ok</p>");
    peer.await.unwrap();
}

#[tokio::test]
async fn https_connect_preserves_private_trust_and_keeps_proxy_auth_out_of_origin_headers() {
    const CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
    const KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_key.der");
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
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
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let setting = setting_for(listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let head = request_head(&mut socket).await;
        assert!(
            head.starts_with("CONNECT 127.0.0.1:443 HTTP/1.1\r\n"),
            "{head}"
        );
        assert_eq!(proxy_auth(&head), Some("Basic YWxpY2U6cCtzcw=="));
        socket
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
        let mut tls = acceptor.accept(socket).await.unwrap();
        let origin_head = request_head(&mut tls).await;
        assert!(
            origin_head.starts_with("GET /proxy HTTP/1.1\r\n"),
            "{origin_head}"
        );
        assert!(!origin_head
            .to_ascii_lowercase()
            .contains("proxy-authorization"));
        proxy_reply(&mut tls).await;
    });
    let client = setting
        .apply(crate::net::client_builder_with_trust(CERT).unwrap())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .get("https://127.0.0.1:443/proxy")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.text().await.unwrap(), "<p>proxy-ok</p>");
    peer.await.unwrap();
}

#[tokio::test]
async fn invalid_proxy_clients_build_without_panicking_and_cannot_dial_literal_ips() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/must-not-arrive", listener.local_addr().unwrap());
    for value in ["not-valid", "socks5://proxy.example.test/"] {
        let setting = Setting::parse(Some(OsStr::new(value)));
        let client = setting
            .apply(crate::net::client_builder())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        assert!(client.get(&url).send().await.is_err());
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "subprocess fixture; invoked by frozen_process_settings with explicit child environment"]
async fn fixed_setting_child() {
    let Ok(case) = std::env::var("TURBO_SURF_PROXY_UNIT_CASE") else {
        return;
    };
    match case.as_str() {
        "unset" => {
            assert!(!configured());
            check().unwrap();
            external_client(true).unwrap();
            raw_transport().unwrap();
            assert_eq!(
                transport_message("ordinary transport error"),
                "ordinary transport error"
            );
        }
        "invalid" => {
            assert!(configured());
            assert_eq!(check(), Err(INVALID));
            assert!(external_client(false).is_err());
            assert!(raw_transport().is_err());
            assert_eq!(
                transport_message("privatepass"),
                "Native proxy transport failed"
            );
            let url = std::env::var("TURBO_SURF_PROXY_UNIT_URL").unwrap();
            assert!(crate::net::build_client()
                .get(&url)
                .timeout(Duration::from_secs(1))
                .send()
                .await
                .is_err());
            let error = crate::net::fetch_html(&url, Default::default())
                .await
                .err()
                .unwrap();
            assert_eq!(error.message, INVALID);
            assert!(request(crate::net::build_client().get(&url)).is_err());
        }
        "valid" => valid_child().await,
        "reports" => report_child().await,
        "failures" => failure_child().await,
        "upload" => upload_child().await,
        "sockets" => socket_child().await,
        _ => panic!("unknown child fixture"),
    }
}

async fn valid_child() {
    assert!(configured());
    check().unwrap();
    assert!(raw_transport().is_err());
    let url = "http://never-resolve.invalid/proxy";
    let client = crate::net::build_client();
    assert_eq!(client.get(url).send().await.unwrap().status().as_u16(), 200);
    assert_eq!(
        crate::net::fetch_html(url, Default::default())
            .await
            .unwrap()
            .status,
        200
    );
    let hints = crate::request_context::ClientHints::with_client_builder(|| {
        Ok(http::Client::builder().no_proxy())
    });
    assert_eq!(
        crate::net::fetch_html(
            url,
            crate::net::FetchOptions {
                client_hints: Some(&hints),
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .status,
        200
    );
    let raw = http::Client::builder().no_proxy().build().unwrap();
    #[cfg(feature = "impersonate")]
    {
        external_client(true).unwrap();
        assert_eq!(
            crate::net::fetch_html(
                url,
                crate::net::FetchOptions {
                    client: Some(&raw),
                    ..Default::default()
                }
            )
            .await
            .unwrap()
            .status,
            200
        );
    }
    #[cfg(not(feature = "impersonate"))]
    {
        assert!(external_client(true).is_err());
        assert!(crate::net::fetch_html(
            url,
            crate::net::FetchOptions {
                client: Some(&raw),
                ..Default::default()
            }
        )
        .await
        .is_err());
    }
    assert!(request(raw.get(url)).is_ok());
}

async fn child(case: &str, proxy: Option<&str>, url: Option<&str>) {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--ignored",
            "--exact",
            "proxy_config::tests::fixed_setting_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("TURBO_SURF_PROXY_UNIT_CASE", case)
        .kill_on_drop(true);
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "TURBO_SURF_ALLOWED_ORIGINS",
    ] {
        command.env_remove(key);
    }
    match proxy {
        Some(value) => {
            command.env(VARIABLE, value);
        }
        None => {
            command.env_remove(VARIABLE);
        }
    }
    if let Some(value) = url {
        command.env("TURBO_SURF_PROXY_UNIT_URL", value);
    }
    let output = tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{case}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn frozen_process_settings_govern_all_native_factories_without_global_env_mutation() {
    child("unset", None, None).await;
    let direct = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/must-not-arrive", direct.local_addr().unwrap());
    child(
        "invalid",
        Some("http://user:privatepass@proxy.example.test/invalid-path"),
        Some(&target),
    )
    .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err()
    );
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let count = if cfg!(feature = "impersonate") { 4 } else { 3 };
        for _ in 0..count {
            let (mut stream, _) = proxy.accept().await.unwrap();
            let head = request_head(&mut stream).await;
            assert!(
                head.starts_with("GET http://never-resolve.invalid/proxy HTTP/1.1\r\n"),
                "{head}"
            );
            proxy_reply(&mut stream).await;
        }
    });
    child("valid", Some(&format!("http://{address}/")), None).await;
    peer.await.unwrap();
}

async fn read_payload(stream: &mut (impl tokio::io::AsyncRead + Unpin), head: &str) -> Vec<u8> {
    let size = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
        .unwrap_or(0);
    assert!(size <= 65536);
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await.unwrap();
    bytes
}

async fn report_child() {
    let client = crate::net::build_report_client();
    let headers = std::collections::BTreeMap::from([(
        "content-type".into(),
        "application/reports+json".into(),
    )]);
    for modern in [false, true] {
        let result = crate::net::send_report_request(
            &client,
            "POST",
            "http://never-resolve.invalid/report",
            &headers,
            b"report".to_vec(),
            modern,
        )
        .await;
        if modern && !cfg!(feature = "impersonate") {
            assert!(result
                .err()
                .unwrap()
                .message
                .contains("native raw transport"));
        } else {
            assert_eq!(result.unwrap().status, 200);
        }
    }
}

#[tokio::test]
async fn native_reports_use_the_proxy_and_rustls_modern_reports_fail_closed() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let count = if cfg!(feature = "impersonate") { 2 } else { 1 };
        for _ in 0..count {
            let (mut stream, _) = proxy.accept().await.unwrap();
            let head = request_head(&mut stream).await;
            assert!(
                head.starts_with("POST http://never-resolve.invalid/report HTTP/1.1\r\n"),
                "{head}"
            );
            assert_eq!(read_payload(&mut stream, &head).await, b"report");
            proxy_reply(&mut stream).await;
        }
        if !cfg!(feature = "impersonate") {
            assert!(
                tokio::time::timeout(Duration::from_millis(100), proxy.accept())
                    .await
                    .is_err()
            );
        }
    });
    child("reports", Some(&format!("http://{address}/")), None).await;
    peer.await.unwrap();
}

async fn failure_child() {
    let error = crate::net::fetch_html("http://never-resolve.invalid/bad-head", Default::default())
        .await
        .err()
        .unwrap();
    assert_eq!(error.message, "Native proxy transport failed");
    assert!(!error.message.contains("privatepass"));
    let mut response = crate::net::fetch_stream(
        "http://never-resolve.invalid/truncated-body",
        Default::default(),
    )
    .await
    .unwrap();
    let mut bytes = Vec::new();
    let error = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match response.body.next_chunk().await {
                Ok(Some(chunk)) => bytes.extend(chunk),
                Ok(None) => panic!("truncated chunked message must fail"),
                Err(error) => break error,
            }
        }
    })
    .await
    .unwrap();
    assert!(bytes.starts_with(b"abc"));
    assert_eq!(error.message, "Native proxy transport failed");
}

#[tokio::test]
async fn malformed_proxy_wire_and_truncated_stream_errors_are_sanitized() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let (mut invalid, _) = proxy.accept().await.unwrap();
        let head = request_head(&mut invalid).await;
        assert!(head.starts_with("GET http://never-resolve.invalid/bad-head HTTP/1.1\r\n"));
        invalid
            .write_all(b"not-http-privatepass\r\n\r\n")
            .await
            .unwrap();
        drop(invalid);
        let (mut truncated, _) = proxy.accept().await.unwrap();
        let head = request_head(&mut truncated).await;
        assert!(head.starts_with("GET http://never-resolve.invalid/truncated-body HTTP/1.1\r\n"));
        truncated.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n6\r\nxy").await.unwrap();
    });
    child(
        "failures",
        Some(&format!("http://user:privatepass@{address}/")),
        None,
    )
    .await;
    peer.await.unwrap();
}

fn local_tls_acceptor() -> tokio_rustls::TlsAcceptor {
    const CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
    const KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_key.der");
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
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
    tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config))
}

async fn upload_child() {
    const CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
    let hints = crate::request_context::ClientHints::with_client_builder(|| {
        crate::net::client_builder_with_trust(CERT)
    });
    let client = hints.upload_client().unwrap();
    let result = client
        .post("https://127.0.0.1:443/upload")
        .body("payload")
        .send()
        .await;
    if cfg!(feature = "impersonate") {
        assert!(
            result.is_err(),
            "HTTP/1-only target must fail upload-pool H2 admission"
        );
    } else {
        assert_eq!(result.unwrap().status().as_u16(), 200);
    }
}

#[tokio::test]
async fn custom_upload_pool_keeps_private_trust_and_proxy_ownership() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let (mut stream, _) = proxy.accept().await.unwrap();
        let head = request_head(&mut stream).await;
        assert!(
            head.starts_with("CONNECT 127.0.0.1:443 HTTP/1.1\r\n"),
            "{head}"
        );
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
        let mut tls = local_tls_acceptor().accept(stream).await.unwrap();
        if cfg!(feature = "impersonate") {
            let mut byte = [0; 1];
            let result = tokio::time::timeout(Duration::from_secs(5), tls.read(&mut byte))
                .await
                .unwrap();
            assert!(
                matches!(result, Ok(0) | Err(_)),
                "upload guard must reject before application bytes"
            );
        } else {
            let head = request_head(&mut tls).await;
            assert!(head.starts_with("POST /upload HTTP/1.1\r\n"));
            assert_eq!(read_payload(&mut tls, &head).await, b"payload");
            assert!(!head.to_ascii_lowercase().contains("proxy-authorization"));
            proxy_reply(&mut tls).await;
        }
    });
    child("upload", Some(&format!("http://{address}/")), None).await;
    peer.await.unwrap();
}

async fn socket_child() {
    use crate::websocket::{open, WsEvent, WsRequest};
    let direct = std::env::var("TURBO_SURF_PROXY_UNIT_URL").unwrap();
    let (handle, mut events) = open(WsRequest {
        url: direct,
        origin: "https://example.test".into(),
        ..Default::default()
    });
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap(),
        Some(WsEvent::Failed)
    ));
    drop(handle);
    let (handle, mut events) = open(WsRequest {
        url: "wss://127.0.0.1:443/socket".into(),
        origin: "https://example.test".into(),
        trust_anchor: Some(include_bytes!("../tests/fixtures/proxy_tls_cert.der").to_vec()),
        ..Default::default()
    });
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap();
    if cfg!(feature = "impersonate") {
        assert!(matches!(first, Some(WsEvent::Open(_))), "{first:?}");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap(),
            Some(WsEvent::Text("hi".into()))
        );
    } else {
        assert_eq!(first, Some(WsEvent::Failed));
    }
    drop(handle);
}

#[tokio::test]
async fn raw_sockets_fail_closed_and_supported_wss_uses_the_proxy() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let direct = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("ws://{}/must-not-arrive", direct.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        if !cfg!(feature = "impersonate") {
            assert!(
                tokio::time::timeout(Duration::from_millis(500), proxy.accept())
                    .await
                    .is_err()
            );
            return;
        }
        let (mut stream, _) = proxy.accept().await.unwrap();
        let head = request_head(&mut stream).await;
        assert!(
            head.starts_with("CONNECT 127.0.0.1:443 HTTP/1.1\r\n"),
            "{head}"
        );
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
        let mut tls = local_tls_acceptor().accept(stream).await.unwrap();
        let head = request_head(&mut tls).await;
        assert!(head.starts_with("GET /socket HTTP/1.1\r\n"));
        let key = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("sec-websocket-key"))
            .unwrap()
            .1
            .trim();
        let accept = crate::websocket::accept_key(key);
        tls.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).await.unwrap();
        tls.write_all(&[0x81, 2, b'h', b'i']).await.unwrap();
    });
    child(
        "sockets",
        Some(&format!("http://{address}/")),
        Some(&target),
    )
    .await;
    peer.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.accept())
            .await
            .is_err()
    );
}

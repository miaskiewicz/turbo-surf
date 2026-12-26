use super::*;

#[test]
fn destinations_keep_explicit_ports_and_normalize_only_transport_schemes() {
    for (input, expected) in [
        ("http://host/path", "http://host:80/"),
        ("https://host/path", "https://host:443/"),
        ("ws://host/path", "http://host:80/"),
        ("wss://host:80/path", "https://host:80/"),
        ("http://host:443/path", "http://host:443/"),
        ("http://[::1]:81/path", "http://[::1]:81/"),
        ("https://[::1]/path", "https://[::1]:443/"),
    ] {
        assert_eq!(
            destination(&input.parse().unwrap()).unwrap().to_string(),
            expected
        );
    }
}
#[test]
fn malformed_explicit_ports_and_userinfo_are_rejected_before_dial() {
    for input in [
        "http://host:abc/",
        "http://host:65536/",
        "http://host:/",
        "http://[::1]:abc/",
        "http://[::1]:65536/",
        "http://user:secret@host/",
        "ftp://host/",
        "/path",
    ] {
        assert!(destination(&input.parse().unwrap()).is_err(), "{input}");
    }
}
#[tokio::test]
async fn invalid_trust_and_frozen_route_fail_without_a_direct_connection() {
    assert!(RawConnector::with_route(Some(b"invalid"), Mode::Tunnel, Ok(None)).is_err());
    let mut connector = RawConnector::with_route(
        None,
        Mode::Tunnel,
        Err("Invalid TURBO_SURF_PROXY configuration"),
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let error = connector.call(uri).await.err().unwrap();
    assert_eq!(error.to_string(), "Invalid TURBO_SURF_PROXY configuration");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn socks4_preserves_port_and_uses_only_local_ipv4() {
    let uri = destination(&"ws://localhost:1234/path".parse().unwrap()).unwrap();
    let resolved = socks4_destination(&uri).await.unwrap();
    assert!(resolved
        .host()
        .unwrap()
        .parse::<std::net::Ipv4Addr>()
        .is_ok());
    assert_eq!(resolved.port_u16(), Some(1234));
    assert!(socks4_destination(&"http://[::1]:1234/".parse().unwrap())
        .await
        .is_err());
}

#[path = "raw_proxy_socket_tests.rs"]
mod socket_tests;

#[path = "raw_proxy_socks_tests.rs"]
mod socks_tests;

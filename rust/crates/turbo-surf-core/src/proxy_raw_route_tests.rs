use super::*;

#[test]
fn routes_keep_exact_endpoint_ports_and_strip_userinfo() {
    for (input, expected, kind) in [
        (
            "http://u:p@localhost",
            "http://localhost:80/",
            RawKind::Http,
        ),
        (
            "https://u:p@localhost:80",
            "https://localhost:80/",
            RawKind::Http,
        ),
        ("https://localhost", "https://localhost:443/", RawKind::Http),
        (
            "socks4://localhost:80",
            "http://localhost:80/",
            RawKind::Socks4,
        ),
        (
            "socks5://localhost",
            "http://localhost:1080/",
            RawKind::Socks5,
        ),
        ("socks5h://[::1]:80", "http://[::1]:80/", RawKind::Socks5),
    ] {
        let route = Setting::parse(Some(OsStr::new(input)))
            .route()
            .unwrap()
            .unwrap();
        assert_eq!(route.endpoint.to_string(), expected);
        assert!(route.kind == kind);
        assert!(!route.endpoint.to_string().contains('@'));
    }
}

#[test]
fn route_auth_is_sensitive_decoded_once_and_not_part_of_the_endpoint() {
    let route = Setting::parse(Some(OsStr::new("http://user:p%40ss@localhost:9")))
        .route()
        .unwrap()
        .unwrap();
    assert_eq!(route.endpoint.to_string(), "http://localhost:9/");
    let auth = route.auth.unwrap();
    assert!(auth.is_sensitive());
    assert_eq!(auth.as_bytes(), b"Basic dXNlcjpwQHNz");
    assert!(!format!("{auth:?}").contains("dXNlcj"));
    assert!(Setting::parse(Some(OsStr::new("http://localhost:9")))
        .route()
        .unwrap()
        .unwrap()
        .auth
        .is_none());
}

#[test]
fn absent_and_invalid_routes_never_become_a_direct_configured_route() {
    assert!(Setting::parse(None).route().unwrap().is_none());
    assert!(Setting::parse(Some(OsStr::new("")))
        .route()
        .unwrap()
        .is_none());
    assert!(
        Setting::parse(Some(OsStr::new("http://user:private@localhost/bad")))
            .route()
            .is_err()
    );
    assert!(Setting::parse(Some(OsStr::new("socks4://@localhost")))
        .route()
        .is_err());
}

use super::*;

fn record() -> Cookie {
    Cookie {
        name: "session".into(),
        value: "server-value".into(),
        domain: "app.example.com".into(),
        host_only: true,
        path: "/".into(),
        secure: true,
        http_only: true,
        same_site: "lax".into(),
        expires_at: 4000.125,
    }
}

#[test]
fn exact_import_preserves_flags_fractional_expiry_and_request_writes() {
    let mut jar = CookieJar::new();
    jar.import_cookies(vec![record()], 1000.0).unwrap();
    let stored = jar.cookies_for("https://app.example.com/", 4000.0);
    assert_eq!(stored.len(), 1);
    assert!(stored[0].secure && stored[0].http_only && stored[0].host_only);
    assert_eq!(stored[0].expires_at, 4000.125);
    assert!(jar
        .cookies_for("https://app.example.com/", 4000.125)
        .is_empty());
    assert!(jar
        .cookies_for("https://child.app.example.com/", 1000.0)
        .is_empty());
    assert!(jar
        .cookies_for("http://app.example.com/", 1000.0)
        .is_empty());
    let mut request = jar.fork_for_request();
    let mut changed = record();
    changed.value = "updated".into();
    request.import_cookies(vec![changed], 1000.0).unwrap();
    jar.merge_request_changes(request);
    assert_eq!(
        jar.cookie_header("https://app.example.com/", 1000.0),
        "session=updated"
    );
    let mut request = jar.fork_for_request();
    let mut expired = record();
    expired.expires_at = 1000.0;
    request.import_cookies(vec![expired], 1000.0).unwrap();
    jar.merge_request_changes(request);
    assert_eq!(jar.size(), 0);
}

#[test]
fn invalid_batch_is_atomic() {
    let mut jar = CookieJar::new();
    jar.import_cookies(vec![record()], 0.0).unwrap();
    let before = jar.storage_state();
    for clock in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(jar.import_cookies(vec![], clock).is_err());
    }
    assert!(jar.import_cookies(vec![record(); 3001], 0.0).is_err());
    assert!(jar.import_cookies(vec![record(), record()], 0.0).is_err());
    let mut invalid = record();
    invalid.name.clear();
    let mut changed = record();
    changed.value = "would-change".into();
    assert!(jar.import_cookies(vec![changed, invalid], 0.0).is_err());
    assert_eq!(jar.storage_state(), before);
    jar.import_cookies(vec![], 0.0).unwrap();
}

#[test]
fn malformed_records_are_rejected() {
    let cases: &[fn(&mut Cookie)] = &[
        |c| c.name = "bad name".into(),
        |c| c.name = "é".into(),
        |c| c.value = "bad;value".into(),
        |c| c.value = "bad,value".into(),
        |c| c.value = "\"quoted\"".into(),
        |c| c.value = "line\r\n".into(),
        |c| c.value = "x".repeat(4096),
        |c| c.domain = "x".repeat(254),
        |c| c.domain = "[bad".into(),
        |c| c.domain = "APP.EXAMPLE.COM".into(),
        |c| c.domain = ".app.example.com".into(),
        |c| c.domain = "app.example.com.".into(),
        |c| c.domain = "app.example.com/path".into(),
        |c| c.domain = "user@app.example.com".into(),
        |c| c.path = "relative".into(),
        |c| c.path = "/bad;path".into(),
        |c| c.path = "/bad\npath".into(),
        |c| c.expires_at = f64::NAN,
        |c| c.expires_at = f64::NEG_INFINITY,
        |c| c.same_site = "unknown".into(),
        |c| {
            c.same_site = "none".into();
            c.secure = false;
        },
        |c| {
            c.host_only = false;
            c.domain = "com".into();
        },
        |c| {
            c.host_only = false;
            c.domain = "127.0.0.1".into();
        },
        |c| {
            c.host_only = false;
            c.domain = "[::1]".into();
        },
        |c| {
            c.name = "__Secure-id".into();
            c.secure = false;
        },
        |c| {
            c.name = "__Host-id".into();
            c.host_only = false;
        },
        |c| {
            c.name = "__Host-id".into();
            c.path = "/child".into();
        },
        |c| {
            c.name = "__Host-id".into();
            c.secure = false;
        },
        |c| {
            c.name = "__Http-id".into();
            c.http_only = false;
        },
        |c| {
            c.name = "__Http-id".into();
            c.secure = false;
        },
        |c| {
            c.name = "__Host-Http-id".into();
            c.http_only = false;
        },
    ];
    for (index, change) in cases.iter().enumerate() {
        let mut cookie = record();
        change(&mut cookie);
        let mut jar = CookieJar::new();
        assert!(
            jar.import_cookies(vec![cookie], 1000.0).is_err(),
            "case {index}"
        );
        assert_eq!(jar.size(), 0, "case {index}");
    }
}

#[test]
fn valid_variants_and_cookie_octet_edges_remain_exact() {
    for name in [
        "a",
        "!#$%&'*+-.^_`|~",
        "__Secure-id",
        "__Host-id",
        "__Http-id",
        "__Host-Http-id",
    ] {
        let mut cookie = record();
        cookie.name = name.into();
        cookie.value = "!#'+-:<>[]~".into();
        let mut jar = CookieJar::new();
        jar.import_cookies(vec![cookie], 1000.0).unwrap();
        assert_eq!(jar.size(), 1);
    }
    for domain in [
        "app.example.com",
        "localhost",
        "com",
        "127.0.0.1",
        "[::1]",
        "xn--caf-dma.example",
    ] {
        let mut cookie = record();
        cookie.domain = domain.into();
        cookie.value.clear();
        cookie.expires_at = f64::INFINITY;
        cookie.same_site = "strict".into();
        let mut jar = CookieJar::new();
        jar.import_cookies(vec![cookie], 0.0).unwrap();
        assert_eq!(jar.size(), 1, "{domain}");
    }
    let mut domain_cookie = record();
    domain_cookie.host_only = false;
    domain_cookie.domain = "example.com".into();
    domain_cookie.same_site = "none".into();
    let mut jar = CookieJar::new();
    jar.import_cookies(vec![domain_cookie], 1000.0).unwrap();
    assert_eq!(
        jar.cookie_header("https://child.example.com/", 1000.0),
        "session=server-value"
    );
}

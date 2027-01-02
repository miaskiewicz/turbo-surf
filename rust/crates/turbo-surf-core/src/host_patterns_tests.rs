use super::*;
fn patterns(entries: &[&str]) -> HostPatterns {
    HostPatterns::parse(
        &entries
            .iter()
            .map(|entry| (*entry).into())
            .collect::<Vec<_>>(),
    )
    .unwrap()
}
#[test]
fn exact_hosts_use_url_authority_and_canonical_case_root_dot_and_idna() {
    let hosts = patterns(&["EXAMPLE.COM.", "BÜCHER.example", "localhost"]);
    for url in [
        "https://example.com/",
        "HTTP://EXAMPLE.COM.:8080/path",
        "wss://example.com/socket",
        "https://bücher.example/",
        "https://xn--bcher-kva.example/",
        "http://localhost/",
    ] {
        assert!(hosts.matches_url(url), "{url}");
    }
    for url in [
        "https://sub.example.com/",
        "https://example.com.evil.test/",
        "https://evil-example.com/",
        "https://example.com@evil.test/",
        "https://evil.test/example.com?host=example.com",
        "https://elsewhere.test/#example.com",
        "https://example.com../",
    ] {
        assert!(!hosts.matches_url(url), "{url}");
    }
    assert!(hosts
        .clone()
        .matches_url("https://user:password@example.com:444/"));
}
#[test]
fn wildcard_includes_bare_domain_and_only_dot_boundary_descendants() {
    let hosts = patterns(&["*.EXAMPLE.COM.", "*.bücher.example"]);
    for url in [
        "https://example.com/",
        "https://a.example.com/",
        "https://deep.a.example.com.:9000/",
        "https://xn--bcher-kva.example/",
        "https://child.bücher.example/",
    ] {
        assert!(hosts.matches_url(url), "{url}");
    }
    for url in [
        "https://notexample.com/",
        "https://example.com.evil/",
        "https://example.org/",
        "https://a..example.com/",
        "https://a.bücher.example.evil/",
        "http://127.0.0.1/",
        "http://[::1]/",
    ] {
        assert!(!hosts.matches_url(url), "{url}");
    }
}
#[test]
fn exact_ip_rules_use_url_canonical_ipv4_and_ipv6_without_wildcard_ips() {
    let hosts = patterns(&["127.0.0.1", "[2001:0DB8:0:0:0:0:0:1]", "[::1]"]);
    for url in [
        "http://127.0.0.1:8000/",
        "http://127.1/",
        "http://2130706433/",
        "http://0x7f000001/",
        "http://0177.0.0.1/",
        "https://[2001:db8::1]:8443/",
        "http://[0:0:0:0:0:0:0:1]/",
    ] {
        assert!(hosts.matches_url(url), "{url}");
    }
    for url in [
        "http://127.0.0.2/",
        "https://[2001:db8::2]/",
        "http://[::ffff:127.0.0.1]/",
    ] {
        assert!(!hosts.matches_url(url), "{url}");
    }
    for entry in [
        "*.127.0.0.1",
        "*.127.1",
        "*.2130706433",
        "*.0x7f000001",
        "*.0177.0.0.1",
        "*.[::1]",
    ] {
        assert!(HostPatterns::parse(&[entry.into()]).is_err(), "{entry}");
    }
    assert!(patterns(&["127.1"]).matches_url("https://127.0.0.1/"));
}
#[test]
fn pattern_syntax_rejects_urls_credential_ports_paths_and_hidden_characters() {
    for entry in [
        "",
        "*",
        "*.",
        "a.*.example",
        "**.example",
        "example.*",
        "https://example.com",
        "http:example.com",
        "user@example.com",
        "example.com:443",
        "[::1]:443",
        "::1",
        "example.com/path",
        "example.com?query",
        "example.com#hash",
        "example.com\\evil",
        " example.com",
        "example.com ",
        "exam\nple.com",
        "exam\tple.com",
        "exam\0ple.com",
        "example.com\u{00a0}",
        "%65xample.com",
        "[]",
        "[not-ip]",
        ".",
        "example..com",
        ".example.com",
        "example.com..",
    ] {
        let error = HostPatterns::parse(&[entry.into()]).unwrap_err();
        assert!(!error.contains("user@"));
    }
}
#[test]
fn pattern_list_and_canonical_domain_limits_are_bounded_before_allocation() {
    assert!(HostPatterns::parse(&[]).is_err());
    assert!(HostPatterns::parse(&vec!["example.com".into(); 256]).is_ok());
    assert!(HostPatterns::parse(&vec!["example.com".into(); 257]).is_err());
    assert!(HostPatterns::parse(&["a".repeat(4097)]).is_err());
    assert!(HostPatterns::parse(&vec!["a".repeat(4096); 17])
        .unwrap_err()
        .contains("total"));
    let valid = [
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61),
    ]
    .join(".");
    assert_eq!(valid.len(), 253);
    assert!(HostPatterns::parse(std::slice::from_ref(&valid)).is_ok());
    assert!(patterns(&[&valid]).matches_url(&format!("https://{valid}/")));
    assert!(HostPatterns::parse(&[format!("{valid}e")]).is_err());
    assert!(HostPatterns::parse(&[format!("{}.example", "a".repeat(64))]).is_err());
}
#[test]
fn url_normalization_does_not_treat_path_userinfo_or_hostless_urls_as_authority() {
    let hosts = patterns(&["example.com"]);
    for url in [
        "not a URL",
        "data:text/plain,https://example.com",
        "about:blank",
        "blob:https://example.com/id",
        "file:///example.com",
        "https://[invalid]/",
        "https://",
        "https://.example.com/",
    ] {
        assert!(!hosts.matches_url(url), "{url}");
    }
    assert!(hosts.matches_url("https://%65xample.com/"));
    assert!(hosts.matches_url("https://example。com/"));
    assert!(patterns(&["EXAMPLE。COM。"]).matches_url("https://example.com/"));
}

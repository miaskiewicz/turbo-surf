use super::*;

fn signals() -> Signals {
    turbo_surf_page::strategy::inspect(turbo_surf_page::strategy::Response {
        url: "https://ordinary.test/app",
        status: 200,
        headers: &[],
        cookie_names: &[],
        html: "<div id=app></div><script src=/app.js></script>",
    })
    .unwrap()
}
fn different() -> Profile {
    let baseline = fingerprint::default_profile();
    (0..fingerprint::pool_size())
        .map(fingerprint::profile_at)
        .find(|profile| !same_wire_identity(profile, &baseline))
        .unwrap()
}
fn reason(signals: &Signals, lock: Option<&'static str>, rate: bool) -> &'static str {
    let decision = decide(signals, &different(), lock, rate).unwrap();
    assert_eq!(decision.action, Action::Retained);
    assert!(!decision.applied && !decision.committed && !decision.attempted_compatibility_retry);
    decision.reason
}
#[test]
fn ordinary_mismatch_selects_only_existing_validated_native_baseline() {
    let signals = signals();
    let decision = decide(&signals, &different(), None, false).unwrap();
    assert_eq!(decision.action, Action::Selected);
    assert_eq!(decision.reason, "implicit-profile-mismatch");
    assert_eq!(decision.origin, "https://ordinary.test");
    assert!(!decision.applied && !decision.committed && !decision.attempted_compatibility_retry);
    let json = serde_json::to_value(decision).unwrap();
    assert_eq!(json["retryLimit"], 1);
    assert_eq!(
        json["registryMajor"],
        fingerprint::default_profile().chrome_major
    );
    assert_eq!(json["crossEngineCoherenceCertified"], false);
}
#[test]
fn already_matching_wire_identity_retains_even_if_unused_pool_hardware_differs() {
    let mut baseline = fingerprint::default_profile();
    baseline.hardware_concurrency = 4;
    let decision = decide(&signals(), &baseline, None, false).unwrap();
    assert_eq!(decision.action, Action::Retained);
    assert_eq!(decision.reason, "already-native-baseline");
}
#[test]
fn caller_usable_rate_access_control_and_unknown_evidence_never_enable_retries() {
    let mut evidence = signals();
    assert_eq!(
        reason(&evidence, Some("explicit-user-agent"), false),
        "explicit-user-agent"
    );
    evidence.meaningful_text_chars = 100;
    evidence.vendors = vec!["cloudflare".into()];
    assert_eq!(reason(&evidence, None, false), "usable-response");
    evidence.meaningful_text_chars = 0;
    evidence.vendors.clear();
    assert_eq!(reason(&evidence, None, true), "retry-after-or-rate-limit");
    for status in [401, 403, 407, 429, 451, 503] {
        evidence.status = status;
        evidence.denied = matches!(status, 403 | 429 | 503);
        assert_eq!(
            reason(&evidence, None, false),
            if status == 429 {
                "retry-after-or-rate-limit"
            } else {
                "access-control-not-compatibility"
            }
        );
    }
    evidence.status = 200;
    evidence.denied = false;
    evidence.challenge = true;
    assert_eq!(
        reason(&evidence, None, false),
        "access-control-not-compatibility"
    );
    evidence.challenge = false;
    for vendors in [
        vec!["unknown".into()],
        vec!["cloudflare".into()],
        vec!["cloudflare".into(), "akamai".into()],
    ] {
        evidence.vendors = vendors;
        assert_eq!(
            reason(&evidence, None, false),
            "vendor-evidence-not-identity-proof"
        );
    }
    evidence.vendors.clear();
    evidence.status = 302;
    assert_eq!(
        reason(&evidence, None, false),
        "ordinary-render-evidence-unavailable"
    );
    evidence.status = 200;
    evidence.scripts = 0;
    assert_eq!(
        reason(&evidence, None, false),
        "ordinary-render-evidence-unavailable"
    );
}
#[test]
fn exact_origins_reject_invalid_urls_without_echoing_credentials() {
    assert_eq!(
        origin("https://EXAMPLE.test:443/a?secret=yes#x").unwrap(),
        "https://example.test"
    );
    assert_eq!(origin("http://[::1]:8080/a").unwrap(), "http://[::1]:8080");
    for value in [
        "bad",
        "file:///a",
        "https:///",
        "https://user:secret@example.test/",
        "https://:secret@example.test/",
        "https://example.test\\path",
        "https://example.test/\n",
    ] {
        assert_eq!(
            origin(value).unwrap_err(),
            "Invalid compatibility profile URL"
        );
    }
    assert!(origin(&format!("https://example.test/{}", "x".repeat(16384))).is_err());
    let mut evidence = signals();
    evidence.url = "data:secret".into();
    assert!(decide(&evidence, &different(), None, false).is_err());
}
#[test]
fn unsupported_application_has_an_explicit_unavailable_result() {
    let mut decision = decide(&signals(), &different(), None, false).unwrap();
    decision.unavailable("profile-application-unavailable");
    assert_eq!(decision.action, Action::Unavailable);
    assert_eq!(decision.reason, "profile-application-unavailable");
    assert!(!decision.applied);
}

#[test]
fn each_supported_wire_difference_is_detected_before_ordinary_compatibility() {
    let baseline = fingerprint::default_profile();
    let mut cases = Vec::new();
    let mut value = baseline.clone();
    value.chrome_major += 1;
    cases.push(value);
    let mut value = baseline.clone();
    value.full_version = "1.2.3.4";
    cases.push(value);
    let mut value = baseline.clone();
    value.sec_ch_ua.push_str(r#", "Other";v="1""#);
    cases.push(value);
    let mut value = baseline.clone();
    value.sec_ch_ua_platform = r#""Other""#;
    cases.push(value);
    let mut value = baseline.clone();
    value.accept_language = "zz-ZZ";
    cases.push(value);
    let mut value = baseline.clone();
    value.device_memory += 1;
    cases.push(value);
    for value in cases {
        let decision = decide(&signals(), &value, None, false).unwrap();
        assert_eq!(decision.action, Action::Selected);
        assert_eq!(decision.reason, "implicit-profile-mismatch");
        assert!(!decision.applied && !decision.committed);
        let retained = decide(&signals(), &value, Some("explicit-user-agent"), false).unwrap();
        assert_eq!(retained.action, Action::Retained);
        assert_eq!(retained.reason, "explicit-user-agent");
    }
}

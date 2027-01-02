use super::*;
use turbo_surf_core::fingerprint;

fn map(rows: &[(&str, &str)]) -> BTreeMap<String, String> {
    rows.iter()
        .map(|(key, value)| ((*key).into(), (*value).into()))
        .collect()
}
fn lease(rows: &[(&str, &str)], expires_at_ms: f64) -> OriginHeaderLease {
    OriginHeaderLease {
        headers: map(rows),
        expires_at_ms,
    }
}
fn snapshot(
    base: BTreeMap<String, String>,
    leases: BTreeMap<String, OriginHeaderLease>,
) -> DiagnosticRequestSnapshot {
    DiagnosticRequestSnapshot::new(
        base,
        leases,
        DiagnosticProfileSelection::RegistryDefault,
        100.0,
    )
    .unwrap()
}

#[test]
fn per_hop_identity_is_origin_bound_and_never_restores_native_stripped_credentials() {
    let owner = snapshot(
        map(&[
            ("User-Agent", "selected"),
            ("Authorization", "secret"),
            ("Cookie", "host-cookie"),
            ("x-owner", "same"),
        ]),
        BTreeMap::from([(
            "https://a.test".into(),
            lease(
                &[
                    ("user-agent", "leased-a"),
                    ("accept-language", "fr"),
                    ("accept", "application/json"),
                ],
                200.0,
            ),
        )]),
    );
    let initial = owner
        .initial_headers(&map(&[
            ("user-agent", "context"),
            ("accept-language", "de"),
            ("accept", "*/*"),
        ]))
        .unwrap();
    assert_eq!(initial["user-agent"], "selected");
    let mut current = initial.clone();
    owner
        .hop_headers("https://a.test/script.js", &initial, &mut current, 101.0)
        .unwrap();
    assert_eq!(current["user-agent"], "leased-a");
    assert_eq!(current["accept"], "application/json");
    assert_eq!(current["accept-language"], "fr");
    // The native redirect/CORS loop owns this stripping, not the snapshot.
    current.remove("authorization");
    current.remove("cookie");
    owner
        .hop_headers("https://b.test/import.js", &initial, &mut current, 102.0)
        .unwrap();
    assert_eq!(current["user-agent"], "selected");
    assert_eq!(current["accept-language"], "de");
    assert_eq!(current["accept"], "*/*");
    assert!(!current.contains_key("authorization") && !current.contains_key("cookie"));
    assert_eq!(current["x-owner"], "same");
    owner
        .hop_headers("https://a.test/again.js", &initial, &mut current, 200.0)
        .unwrap();
    assert_eq!(current["user-agent"], "selected");
    assert_eq!(current["accept-language"], "de");
    assert!(!current.contains_key("authorization") && !current.contains_key("cookie"));
}

#[test]
fn absent_defaults_are_removed_and_destination_leases_expire_at_each_actual_hop() {
    let owner = snapshot(
        BTreeMap::new(),
        BTreeMap::from([
            (
                "https://a.test".into(),
                lease(&[("user-agent", "a")], 150.0),
            ),
            (
                "https://b.test:8443".into(),
                lease(&[("accept-language", "b")], f64::INFINITY),
            ),
            (
                "https://expired.test".into(),
                lease(&[("accept", "expired")], 100.0),
            ),
        ]),
    );
    assert_eq!(owner.lease_count(), 2);
    let initial = owner.initial_headers(&BTreeMap::new()).unwrap();
    let mut current = initial.clone();
    owner
        .hop_headers("https://a.test/mod.js", &initial, &mut current, 149.0)
        .unwrap();
    assert_eq!(current["user-agent"], "a");
    owner
        .hop_headers("https://b.test:8443/mod.js", &initial, &mut current, 151.0)
        .unwrap();
    assert!(!current.contains_key("user-agent"));
    assert_eq!(current["accept-language"], "b");
    owner
        .hop_headers("https://b.test/mod.js", &initial, &mut current, 151.0)
        .unwrap();
    assert!(current.is_empty());
    owner
        .hop_headers("https://a.test/mod.js", &initial, &mut current, 150.0)
        .unwrap();
    assert!(current.is_empty());
    let copy = owner.clone();
    assert_eq!(copy.lease_count(), 2);
}

#[test]
fn constructor_rejects_bad_origins_duplicates_expiry_and_unsupported_lease_headers_atomically() {
    for key in [
        "not-url",
        "file:///tmp/x",
        "https://user@a.test",
        "https://:secret@a.test",
        "https://a.test/path",
        "https://a.test?q=1",
        "https://a.test#frag",
        "https://a.test\\bad",
        "https://a.test/\n",
    ] {
        assert!(
            DiagnosticRequestSnapshot::new(
                BTreeMap::new(),
                BTreeMap::from([(key.into(), lease(&[("user-agent", "x")], 200.0))]),
                DiagnosticProfileSelection::RegistryDefault,
                100.0
            )
            .is_err(),
            "{key}"
        );
    }
    let duplicate = BTreeMap::from([
        ("https://A.test:443/".into(), lease(&[], 200.0)),
        ("https://a.test".into(), lease(&[], 200.0)),
    ]);
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        duplicate,
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    for expiry in [f64::NAN, f64::NEG_INFINITY, -1.0] {
        assert!(DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::from([("https://a.test".into(), lease(&[], expiry))]),
            DiagnosticProfileSelection::RegistryDefault,
            100.0
        )
        .is_err());
    }
    for name in [
        "authorization",
        "cookie",
        "proxy-authorization",
        "sec-ch-ua",
        "x-extra",
        "",
    ] {
        assert!(DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::from([("https://a.test".into(), lease(&[(name, "x")], 200.0))]),
            DiagnosticProfileSelection::RegistryDefault,
            100.0
        )
        .is_err());
    }
    let repeated = lease(&[("User-Agent", "one"), ("user-agent", "two")], 200.0);
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::from([("https://a.test".into(), repeated)]),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    // Even expired entries must validate; they cannot hide malformed host state.
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::from([("https://a.test".into(), lease(&[("cookie", "secret")], 0.0))]),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
}

#[test]
fn header_validation_keeps_native_case_order_and_rejects_controls_and_all_byte_bounds() {
    let owner = snapshot(
        map(&[
            ("X-Proof", "one"),
            ("x-proof", "two"),
            ("X-Tab", "a\tb"),
            ("X-Unicode", "café"),
        ]),
        BTreeMap::new(),
    );
    let initial = owner.initial_headers(&BTreeMap::new()).unwrap();
    assert_eq!(initial["x-proof"], "two");
    assert_eq!(initial["x-tab"], "a\tb");
    for (name, value) in [
        ("", "x"),
        ("x bad", "x"),
        ("x-ümlaut", "x"),
        ("x-test", "a\rb"),
        ("x-test", "a\nb"),
        ("x-test", "\u{7f}"),
    ] {
        assert!(DiagnosticRequestSnapshot::new(
            map(&[(name, value)]),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            100.0
        )
        .is_err());
    }
    assert!(DiagnosticRequestSnapshot::new(
        map(&[(&"x".repeat(129), "v")]),
        BTreeMap::new(),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    let large = map(&[("x-large", &"x".repeat(MAX_HEADER_BYTES))]);
    assert!(DiagnosticRequestSnapshot::new(
        large,
        BTreeMap::new(),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    let many = (0..257)
        .map(|id| (format!("x-{id}"), String::new()))
        .collect();
    assert!(DiagnosticRequestSnapshot::new(
        many,
        BTreeMap::new(),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    for value in ["x".repeat(8193), "a\tb".into(), "a\u{85}b".into()] {
        assert!(DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::from([("https://a.test".into(), lease(&[("accept", &value)], 200.0))]),
            DiagnosticProfileSelection::RegistryDefault,
            100.0
        )
        .is_err());
    }
}

#[test]
fn origin_and_aggregate_lease_limits_fail_without_truncating_the_snapshot() {
    let many = (0..129)
        .map(|id| (format!("https://h{id}.test"), lease(&[], 200.0)))
        .collect();
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        many,
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    let bytes = (0..128)
        .map(|id| {
            (
                format!("https://h{id}.test"),
                lease(&[("user-agent", &"x".repeat(8192))], 200.0),
            )
        })
        .collect();
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        bytes,
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
    let long = format!("https://a.test/{}", "x".repeat(16_384));
    assert!(DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::from([(long, lease(&[], 200.0))]),
        DiagnosticProfileSelection::RegistryDefault,
        100.0
    )
    .is_err());
}

#[test]
fn bad_hop_inputs_return_errors_without_partial_header_mutation() {
    let owner = snapshot(map(&[("user-agent", "selected")]), BTreeMap::new());
    let initial = owner.initial_headers(&BTreeMap::new()).unwrap();
    let original = map(&[("x-current", "kept")]);
    for now in [f64::NAN, f64::INFINITY, -1.0] {
        let mut current = original.clone();
        assert!(owner
            .hop_headers("https://a.test/", &initial, &mut current, now)
            .is_err());
        assert_eq!(current, original);
        assert!(DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            now
        )
        .is_err());
    }
    for target in ["ftp://a.test", "bad", "https://user:secret@a.test/"] {
        let mut current = original.clone();
        assert!(owner
            .hop_headers(target, &initial, &mut current, 101.0)
            .is_err());
        assert_eq!(current, original);
    }
    let mut current = original.clone();
    let bad = map(&[("bad name", "value")]);
    assert!(owner
        .hop_headers("https://a.test/", &bad, &mut current, 101.0)
        .is_err());
    assert_eq!(current, original);
    let mut current = bad.clone();
    assert!(owner
        .hop_headers("https://a.test/", &initial, &mut current, 101.0)
        .is_err());
    assert_eq!(current, bad);
    assert!(owner
        .initial_headers(&map(&[("bad name", "value")]))
        .is_err());
}

#[test]
fn final_hop_overlay_is_checked_against_total_header_bound_before_commit() {
    let owner = snapshot(
        BTreeMap::new(),
        BTreeMap::from([(
            "https://a.test".into(),
            lease(&[("user-agent", &"x".repeat(8192))], 200.0),
        )]),
    );
    let initial = map(&[("x-padding", &"x".repeat(60 * 1024))]);
    let mut current = initial.clone();
    assert!(owner
        .hop_headers("https://a.test/mod.js", &initial, &mut current, 101.0)
        .is_err());
    assert_eq!(current, initial);
}

#[test]
fn profile_selection_matches_the_frozen_native_selector_for_each_destination() {
    let registry = snapshot(BTreeMap::new(), BTreeMap::new());
    assert_eq!(
        registry.profile_for("https://a.test/").user_agent,
        fingerprint::default_profile().user_agent
    );
    let hosts = DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::new(),
        DiagnosticProfileSelection::HostSelected,
        100.0,
    )
    .unwrap();
    for (url, key) in [
        ("https://a.test/a", "a.test"),
        ("https://b.test/b", "b.test"),
        ("bad", "bad"),
    ] {
        assert_eq!(
            hosts.profile_for(url).user_agent,
            fingerprint::select(key).user_agent
        );
    }
}

#[test]
fn selected_profiles_are_frozen_for_exact_origins_without_changing_header_precedence() {
    let mut choices = ProfileOverrides::default();
    choices.select_baseline("https://one.test/path").unwrap();
    let snapshot = DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::new(),
        DiagnosticProfileSelection::HostSelected,
        1.0,
    )
    .unwrap()
    .with_profile_overrides(choices.clone());
    choices.select_baseline("https://two.test/").unwrap();
    assert_eq!(
        snapshot.profile_for("https://one.test/"),
        turbo_surf_core::fingerprint::default_profile()
    );
    assert_eq!(
        snapshot.profile_for("https://two.test/"),
        turbo_surf_core::fingerprint::select("two.test")
    );
    let initial = BTreeMap::from([("user-agent".into(), "Caller/1".into())]);
    let mut current = initial.clone();
    snapshot
        .hop_headers("https://one.test/", &initial, &mut current, 2.0)
        .unwrap();
    assert_eq!(current["user-agent"], "Caller/1");
}

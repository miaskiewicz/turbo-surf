//! The snapshot owns copied leases, not a live managed-browser registration.
use super::*;

#[test]
fn all_origin_header_snapshot_has_own_values_and_keeps_real_expiry_without_managed_ownership() {
    let mut session = Session::new();
    session.sidecar.headers.insert(
        "https://a.test".into(),
        HeaderLease {
            headers: BTreeMap::from([("user-agent".into(), "a-original".into())]),
            expires_at: 200.0,
        },
    );
    session.sidecar.headers.insert(
        "https://b.test".into(),
        HeaderLease {
            headers: BTreeMap::from([("accept-language".into(), "b-original".into())]),
            expires_at: f64::INFINITY,
        },
    );
    session.sidecar.headers.insert(
        "https://expired.test".into(),
        HeaderLease {
            headers: BTreeMap::from([("accept".into(), "expired".into())]),
            expires_at: 50.0,
        },
    );
    let owners = Arc::strong_count(&session.sidecar.managed);
    let leases = session.sidecar.diagnostic_header_leases();
    assert_eq!(Arc::strong_count(&session.sidecar.managed), owners);
    assert_eq!(leases.len(), 3);
    assert_eq!(leases["https://a.test"].expires_at_ms, 200.0);
    assert!(leases["https://b.test"].expires_at_ms.is_infinite());
    session.sidecar.headers.clear();
    assert_eq!(leases["https://a.test"].headers["user-agent"], "a-original");
    let snapshot = turbo_surf_render::diagnostic_request::DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        leases,
        turbo_surf_render::diagnostic_request::DiagnosticProfileSelection::RegistryDefault,
        100.0,
    )
    .unwrap();
    assert_eq!(snapshot.lease_count(), 2);
    let initial = snapshot.initial_headers(&BTreeMap::new()).unwrap();
    let mut current = initial.clone();
    snapshot
        .hop_headers(
            "https://a.test/new-dynamic-import.js",
            &initial,
            &mut current,
            150.0,
        )
        .unwrap();
    assert_eq!(current["user-agent"], "a-original");
    snapshot
        .hop_headers(
            "https://b.test/redirected.js",
            &initial,
            &mut current,
            201.0,
        )
        .unwrap();
    assert!(!current.contains_key("user-agent"));
    assert_eq!(current["accept-language"], "b-original");
    assert!(!session.sidecar.configured());
}

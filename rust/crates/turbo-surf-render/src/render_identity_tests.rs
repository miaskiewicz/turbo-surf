use super::*;

#[test]
fn selected_ua_and_fingerprint_ua_have_explicit_distinct_sources() {
    let identity = RenderIdentity::new(Some("Session/A Chrome/158.0.0.0"), Some(r#"{"userAgent":"Navigator/A Chrome/158.0.0.0","platform":"Win32","hardwareConcurrency":12,"languages":["fr-FR","fr"]}"#)).unwrap();
    assert_eq!(identity.user_agent(), "Navigator/A Chrome/158.0.0.0");
    assert_eq!(
        identity.request_user_agent(),
        Some("Session/A Chrome/158.0.0.0")
    );
    let provenance = identity.provenance();
    assert_eq!(provenance["effectiveNavigatorUA"], identity.user_agent());
    assert_eq!(
        provenance["requestUA"],
        identity.request_user_agent().unwrap()
    );
    assert_eq!(provenance["requestUASource"], "session-user-agent");
    assert_eq!(
        provenance["fieldSources"]["userAgent"],
        "fingerprint-override"
    );
    assert_eq!(provenance["userAgentConflict"], true);
    assert_eq!(provenance["requestUAObserved"], false);
    assert_eq!(provenance["globalOverrides"], "excluded");
}

#[test]
fn defaults_and_session_only_identity_keep_registry_fields() {
    let registry = turbo_surf_core::fingerprint::default_profile();
    for user_agent in [None, Some("")] {
        let identity = RenderIdentity::new(user_agent, None).unwrap();
        assert_eq!(identity, RenderIdentity::default());
        assert_eq!(identity.user_agent(), registry.user_agent);
        assert_eq!(identity.request_user_agent(), None);
        assert_eq!(
            identity.provenance()["requestUASource"],
            "native-registry-fallback"
        );
        assert_eq!(identity.provenance()["userAgentConflict"], false);
    }
    let identity = RenderIdentity::new(Some("Session/B Chrome/158.0.0.0"), None).unwrap();
    assert_eq!(identity.user_agent(), "Session/B Chrome/158.0.0.0");
    let fingerprint: Value = serde_json::from_str(&identity.fingerprint(None)).unwrap();
    assert_eq!(fingerprint["platform"], registry.nav_platform);
    assert_eq!(
        identity.provenance()["fieldSources"]["userAgent"],
        "session-user-agent"
    );
    assert_eq!(identity.provenance()["userAgentConflict"], false);
}

#[test]
fn locale_overlay_is_final_and_does_not_mutate_the_frozen_identity() {
    let identity = RenderIdentity::new(
        None,
        Some(r#"{"languages":["fr-FR","fr"],"locale":"fr-FR"}"#),
    )
    .unwrap();
    let original = identity.fingerprint(None);
    let applied: Value = serde_json::from_str(&identity.fingerprint(Some("de-DE"))).unwrap();
    assert_eq!(applied["languages"], json!(["de-DE"]));
    assert_eq!(applied["locale"], "de-DE");
    assert_eq!(identity.fingerprint(None), original);
    let provenance = identity.provenance_with_locale(Some("de-DE"));
    assert_eq!(provenance["fieldSources"]["languages"], "context-locale");
    assert_eq!(provenance["fieldSources"]["locale"], "context-locale");
    assert_eq!(provenance["localeOverride"], "de-DE");
    assert_eq!(identity.provenance()["localeOverride"], Value::Null);
}

#[test]
fn invalid_selected_inputs_fail_without_changing_an_existing_identity() {
    let identity = RenderIdentity::default();
    let before = identity.fingerprint(None);
    for input in [
        "[]",
        "null",
        "{",
        r#"{"userAgent":1}"#,
        r#"{"userAgent":""}"#,
        r#"{"languages":"en-US"}"#,
        r#"{"hardwareConcurrency":-1}"#,
    ] {
        assert!(RenderIdentity::new(None, Some(input)).is_err(), "{input}");
    }
    assert!(RenderIdentity::new(Some("bad\r\nUA"), None).is_err());
    assert_eq!(identity.fingerprint(None), before);
}

#[test]
fn cache_identity_owner_checks_keep_legacy_and_same_owner_reuse_only() {
    use std::sync::Arc;
    let first = Some(Arc::new(RenderIdentity::default()));
    let clone = first.clone();
    let second = Some(Arc::new(RenderIdentity::default()));
    let same_owner = super::super::same_identity_owner;
    assert!(same_owner(&first, &clone));
    assert!(!same_owner(&first, &second));
    assert!(same_owner(&None, &None));
    assert!(!same_owner(&first, &None));
    assert!(!same_owner(&None, &first));
}

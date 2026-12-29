use super::*;

fn profile() -> crate::browser_profile::BrowserProfileV1 {
    let registry = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&registry, None, None).unwrap();
    crate::browser_profile::BrowserProfileV1::build(
        &registry,
        &identity,
        &std::collections::BTreeMap::new(),
        None,
        None,
    )
    .unwrap()
}
fn response(profile: &crate::browser_profile::BrowserProfileV1) -> Value {
    json!({"protocol":"managed-legacy-v1","finalUrl":"https://a.test/page",
        "identity":{"browserVersion":profile.native.full_version,"browserMajor":profile.native.chrome_major,
        "nativeMajor":profile.native.chrome_major,"profileMatch":false,"requestedUserAgent":profile.user_agent,
        "profileApplication":{"version":1,"certified":false}}})
}

#[test]
fn profiled_legacy_admission_uses_the_same_missing_evidence_comparison() {
    let profile = profile();
    let response = response(&profile);
    let actual = admitted_profile_report(&response, Some(&profile))
        .unwrap()
        .unwrap();
    let mut expected: crate::browser_sidecar::SidecarIdentity =
        serde_json::from_value(response["identity"].clone()).unwrap();
    crate::browser_profile_observation::apply(&profile, &mut expected, "https://a.test/page")
        .unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[test]
fn legacy_byo_without_profile_stays_untouched_and_malformed_new_schema_fails_only_profiled() {
    let profile = profile();
    let mut response = response(&profile);
    response["identity"]["profileApplication"]["observed"] =
        json!({"clientHints":{"requests":"not-an-array","truncated":false}});
    assert!(admitted_profile_report(&response, None).unwrap().is_none());
    assert!(admitted_profile_report(&response, Some(&profile)).is_err());
    response["identity"]["profileApplication"]
        .as_object_mut()
        .unwrap()
        .remove("observed");
    response.as_object_mut().unwrap().remove("finalUrl");
    assert!(admitted_profile_report(&response, Some(&profile)).is_err());
}

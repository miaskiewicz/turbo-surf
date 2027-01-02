use super::*;

fn recorded_field_status<'a>(report: &'a serde_json::Value, field: &str) -> &'a str {
    report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["field"] == field)
        .unwrap()["status"]
        .as_str()
        .unwrap()
}

fn check_recorded_mode(mode: &str, report: &serde_json::Value) {
    assert_eq!(
        recorded_field_status(report, "clientHints.sec-ch-ua"),
        "match"
    );
    match mode {
        "low" => {
            assert_eq!(
                recorded_field_status(report, "userAgentData.high.architecture"),
                "match"
            );
            assert_eq!(
                recorded_field_status(report, "userAgentData.high.uaFullVersion"),
                "mismatch"
            );
            assert_eq!(
                recorded_field_status(report, "clientHints.sec-ch-ua-arch"),
                "unavailable"
            );
        }
        "high" => {
            for field in [
                "clientHints.sec-ch-ua-arch",
                "clientHints.sec-ch-ua-full-version-list",
                "clientHints.sec-ch-ua-wow64",
            ] {
                assert_eq!(recorded_field_status(report, field), "match");
            }
            assert_eq!(
                recorded_field_status(report, "clientHints.sec-ch-ua-full-version"),
                "mismatch"
            );
        }
        "realm" => {
            assert_eq!(recorded_field_status(report, "basic.platform"), "mismatch");
            assert_eq!(
                recorded_field_status(report, "userAgentData.low.platform"),
                "match"
            );
        }
        "missing" => {
            for field in [
                "userAgentData.collection",
                "userAgentData.low.brands",
                "userAgentData.high.architecture",
            ] {
                assert_eq!(recorded_field_status(report, field), "unavailable");
            }
        }
        "partial" => {
            for field in [
                "userAgentData.collection",
                "userAgentData.low.brands",
                "userAgentData.high.architecture",
            ] {
                assert_eq!(recorded_field_status(report, field), "match");
            }
            for field in [
                "userAgentData.high.bitness",
                "userAgentData.high.uaFullVersion",
                "userAgentData.high.wow64",
            ] {
                assert_eq!(recorded_field_status(report, field), "unavailable");
            }
        }
        _ => panic!("unknown recorded case"),
    }
}

#[test]
fn recorded_actual_chrome159_observations_pass_real_admission_without_claiming_native158_parity() {
    // Verbatim objects from report SHA fb322a5d501cf232f73f55c6f7920134f88439a3ca8428fd0bd5206019cdb820.
    let captured: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/browser-profile-chrome159-r3.json"
    ))
    .unwrap();
    let cases = captured.as_array().unwrap();
    assert_eq!(cases.len(), 5);
    let mut modes = BTreeSet::new();
    for case in cases {
        let mode = case["mode"].as_str().unwrap();
        assert!(modes.insert(mode));
        let profile: crate::browser_profile::BrowserProfileV1 =
            serde_json::from_value(case["requestedProfile"].clone()).unwrap();
        let mut response: SidecarResponse =
            serde_json::from_value(case["response"].clone()).unwrap();
        assert_eq!(
            case["requestedProfile"],
            case["response"]["identity"]["profileApplication"]["requested"]
        );
        let observed = case["response"]["identity"]["profileApplication"]["observed"].clone();
        assert_eq!(observed["observationRealm"], "page-main");
        if mode == "realm" {
            assert_eq!(observed["platform"], "OwnedMainRealm648");
            assert_ne!(observed["platform"], case["requestedProfile"]["platform"]);
        }
        assert_eq!(response.identity.browser_version, "159.0.8154.112");
        assert_eq!(response.identity.browser_major, 159);
        assert_eq!(response.identity.native_major, 158);
        assert_eq!(profile.native.chrome_major, 158);
        let mut request = SidecarRequest::new(&response.final_url);
        request.user_agent = response.identity.requested_user_agent.clone();
        request.profile = Some(profile);
        request.validate().unwrap();
        admit_response(&request, &mut response).unwrap();
        let application = &response.identity.details["profileApplication"];
        let coherence = &application["coherence"];
        assert_eq!(application["observed"], observed);
        assert_eq!(application["certified"], false);
        assert_eq!(coherence["certified"], false);
        assert_eq!(coherence["supportedContractMatch"], false);
        assert_eq!(coherence["status"], "mismatched");
        assert_eq!(
            coherence["majors"],
            serde_json::json!({"physicalBrowser":159,"native":158,"requestedUserAgent":158,"navigatorUserAgent":158,"wireUserAgent":158})
        );
        assert_eq!(
            recorded_field_status(coherence, "physicalBrowserMajor"),
            "mismatch"
        );
        assert_eq!(
            recorded_field_status(coherence, "physicalBrowserFullVersion"),
            "mismatch"
        );
        assert_eq!(
            recorded_field_status(coherence, "wireAcceptLanguage"),
            "mismatch"
        );
        assert!(!response.identity.profile_match);
        assert_eq!(response.identity.details["majorMatch"], false);
        check_recorded_mode(mode, coherence);
    }
    assert_eq!(
        modes,
        BTreeSet::from(["low", "high", "realm", "missing", "partial"])
    );
}

fn profile() -> crate::browser_profile::BrowserProfileV1 {
    let registry = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&registry, None, None).unwrap();
    crate::browser_profile::BrowserProfileV1::build(
        &registry,
        &identity,
        &BTreeMap::new(),
        None,
        None,
    )
    .unwrap()
}
fn response(profile: &crate::browser_profile::BrowserProfileV1) -> SidecarResponse {
    serde_json::from_value(serde_json::json!({"version":1,"status":200,"finalUrl":"https://a.test/page",
        "cookies":[],"headers":{},"evidence":{"navigation":true,"challengePresent":false,"cookieCount":0},
        "identity":{"browserVersion":profile.native.full_version,"browserMajor":profile.native.chrome_major,
        "nativeMajor":profile.native.chrome_major,"profileMatch":false,"requestedUserAgent":profile.user_agent,
        "actualUserAgent":profile.user_agent,"profileApplication":{"version":1,"certified":false}}})).unwrap()
}

#[test]
fn managed_profile_admission_uses_shared_comparator_and_keeps_old_missing_evidence_incomplete() {
    let profile = profile();
    let mut request = SidecarRequest::new("https://a.test/page");
    request.profile = Some(profile.clone());
    let mut response = response(&profile);
    admit_response(&request, &mut response).unwrap();
    let coherence = &response.identity.details["profileApplication"]["coherence"];
    assert_eq!(coherence["status"], "incomplete");
    assert_eq!(coherence["supportedContractMatch"], false);
    assert_eq!(coherence["certified"], false);
    assert!(!response.identity.profile_match);
}

#[test]
fn no_profile_managed_contract_is_unchanged_but_new_malformed_profile_evidence_is_rejected() {
    let profile = profile();
    let mut request = SidecarRequest::new("https://a.test/page");
    let mut response = response(&profile);
    response.identity.details.insert("profileApplication".into(),serde_json::json!({"version":1,"certified":false,"observed":{"userAgentData":{"status":"invented"}}}));
    let before = serde_json::to_value(&response).unwrap();
    admit_response(&request, &mut response).unwrap();
    assert_eq!(serde_json::to_value(&response).unwrap(), before);
    request.profile = Some(profile);
    assert!(admit_response(&request, &mut response).is_err());
    assert_eq!(serde_json::to_value(&response).unwrap(), before);
}

#[test]
fn managed_navigation_validation_still_precedes_profile_comparison() {
    let profile = profile();
    let mut request = SidecarRequest::new("https://a.test/page");
    request.profile = Some(profile.clone());
    let mut response = response(&profile);
    response.final_url = "https://foreign.test/".into();
    assert!(admit_response(&request, &mut response)
        .unwrap_err()
        .contains("cross-origin"));
    assert!(response.identity.details["profileApplication"]
        .get("coherence")
        .is_none());
}

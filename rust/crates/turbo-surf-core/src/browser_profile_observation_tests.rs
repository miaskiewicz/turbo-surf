use super::*;

#[test]
fn observed_brand_string_limits_and_true_boolean_contracts_are_checked_without_truncation() {
    let mut profile = fixture_profile();
    profile.user_agent_data.mobile = true;
    profile.user_agent_data.wow64 = true;
    let mut identity = fixture_identity(&profile);
    let result = report(&profile, &mut identity);
    assert_eq!(result["status"], "matched");
    assert_eq!(status(&result, "clientHints.sec-ch-ua-mobile"), "match");
    assert_eq!(status(&result, "clientHints.sec-ch-ua-wow64"), "match");
    assert!(!identity.profile_match);
    for (field, value, expected) in [
        ("brand", "x".repeat(256), "mismatch"),
        ("brand", "x".repeat(257), "invalid"),
        ("brand", "😀".repeat(128), "mismatch"),
        ("brand", "😀".repeat(129), "invalid"),
        ("version", "x".repeat(256), "mismatch"),
        ("version", "x".repeat(257), "invalid"),
        ("version", "bad\nversion".into(), "invalid"),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"]
            ["low"]["brands"][0][field] = json!(value);
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "userAgentData.low.brands"), expected);
        assert_eq!(result["supportedContractMatch"], false);
    }
}

#[test]
fn valid_full_version_observations_stay_unavailable_when_contract_has_no_engine_brand() {
    let mut profile = fixture_profile();
    profile
        .user_agent_data
        .full_version_list
        .retain(|brand| !matches!(brand.brand.as_str(), "Chromium" | "Google Chrome"));
    profile.validate().unwrap();
    assert!(full_version(&profile).is_null());
    let mut identity = fixture_identity(&profile);
    let observed = &mut identity.details.get_mut("profileApplication").unwrap()["observed"];
    observed["userAgentData"]["high"]["uaFullVersion"] = json!(profile.native.full_version);
    observed["clientHints"]["requests"][0]["headers"]["sec-ch-ua-full-version"] =
        json!(json!(profile.native.full_version).to_string());
    let result = report(&profile, &mut identity);
    assert_eq!(
        status(&result, "userAgentData.high.uaFullVersion"),
        "unavailable"
    );
    assert_eq!(
        status(&result, "clientHints.sec-ch-ua-full-version"),
        "unavailable"
    );
    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["supportedContractMatch"], false);
}

#[test]
fn unknown_high_fields_and_excess_declared_paths_fail_new_observation_admission() {
    let profile = fixture_profile();
    for mode in ["high-key", "excess-paths"] {
        let mut identity = fixture_identity(&profile);
        let agent = &mut identity.details.get_mut("profileApplication").unwrap()["observed"]
            ["userAgentData"];
        if mode == "high-key" {
            agent["high"]["future-field"] = json!("unsupported");
        } else {
            agent["invalid"] = json!(vec!["high.model"; 11]);
        }
        let before = serde_json::to_value(&identity).unwrap();
        assert!(apply(&profile, &mut identity, "https://a.test/page").is_err());
        assert_eq!(serde_json::to_value(&identity).unwrap(), before);
    }
}

#[test]
fn actual_request_url_limits_controls_scheme_and_password_only_userinfo_are_rejected() {
    let profile = fixture_profile();
    let prefix = "https://a.test/";
    let exact = format!("{prefix}{}", "x".repeat(16384 - prefix.len()));
    for (target, accepted) in [
        (exact.clone(), true),
        (format!("{exact}x"), false),
        ("https://a.test/p\tage".into(), false),
        ("data:text/javascript,navigator.userAgent".into(), false),
        ("https://:secret@a.test/asset".into(), false),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["clientHints"]
            ["requests"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "url":target,"phase":"same-origin-resource","headers":{}
            }));
        let before = serde_json::to_value(&identity).unwrap();
        let result = apply(&profile, &mut identity, "https://a.test/page");
        if accepted {
            result.unwrap();
            assert_eq!(
                identity.details["profileApplication"]["coherence"]["status"],
                "matched"
            );
        } else {
            assert!(result.is_err());
            assert_eq!(serde_json::to_value(&identity).unwrap(), before);
        }
    }
}

fn fixture_profile() -> BrowserProfileV1 {
    let registry = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&registry, None, None).unwrap();
    BrowserProfileV1::build(&registry, &identity, &BTreeMap::new(), None, None).unwrap()
}
fn brand_header(value: &Value) -> String {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|brand| format!("{};v={}", brand["brand"], brand["version"]))
        .collect::<Vec<_>>()
        .join(", ")
}
fn headers(profile: &BrowserProfileV1) -> Value {
    let expected = expected_data(profile);
    let mut result = Map::new();
    for (header, field) in HINTS {
        let value = match *field {
            "brands" | "fullVersionList" => brand_header(&expected[field]),
            "mobile" | "wow64" => {
                if expected[field] == true {
                    "?1".into()
                } else {
                    "?0".into()
                }
            }
            _ => expected[field].to_string(),
        };
        result.insert((*header).into(), json!(value));
    }
    Value::Object(result)
}
fn application(profile: &BrowserProfileV1) -> Value {
    let expected = expected_data(profile);
    let low: Map<_, _> = LOW
        .iter()
        .map(|key| ((*key).into(), expected[key].clone()))
        .collect();
    let high: Map<_, _> = HIGH
        .iter()
        .map(|key| ((*key).into(), expected[key].clone()))
        .collect();
    let mut observed = basic_expected(profile);
    observed["userAgent"] = json!(profile.user_agent);
    observed["requestHeaders"] =
        json!({"user-agent":profile.user_agent,"accept-language":profile.accept_language});
    observed["userAgentData"] =
        json!({"status":"observed","low":low,"high":high,"invalid":[],"unavailable":[]});
    observed["clientHints"] = json!({"requests":[{"url":"https://a.test/page","phase":"navigation","headers":headers(profile)}],"truncated":false});
    json!({"version":1,"certified":false,"unsupported":[],"mismatched":[],"unavailable":[],"observed":observed})
}
fn fixture_identity(profile: &BrowserProfileV1) -> SidecarIdentity {
    SidecarIdentity {
        browser_version: profile.native.full_version.clone(),
        browser_major: profile.native.chrome_major,
        requested_user_agent: Some(profile.user_agent.clone()),
        actual_user_agent: Some(profile.user_agent.clone()),
        native_major: profile.native.chrome_major,
        profile_match: true,
        details: BTreeMap::from([("profileApplication".into(), application(profile))]),
    }
}
fn report(profile: &BrowserProfileV1, identity: &mut SidecarIdentity) -> Value {
    apply(profile, identity, "https://a.test/page").unwrap();
    identity.details["profileApplication"]["coherence"].clone()
}
fn status<'a>(report: &'a Value, field: &str) -> &'a str {
    report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["field"] == field)
        .unwrap()["status"]
        .as_str()
        .unwrap()
}

#[test]
fn complete_matching_contract_is_measured_but_never_certified() {
    let profile = fixture_profile();
    let mut identity = fixture_identity(&profile);
    let raw = identity.details["profileApplication"]["observed"].clone();
    let result = report(&profile, &mut identity);
    assert_eq!(result["status"], "matched");
    assert_eq!(result["supportedContractMatch"], true);
    assert_eq!(result["certified"], false);
    assert!(!identity.profile_match);
    assert_eq!(identity.details["profileApplication"]["observed"], raw);
    assert!(result["fields"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["status"] == "match"));
    assert!(result["majors"]
        .as_object()
        .unwrap()
        .values()
        .all(|value| *value == profile.native.chrome_major));
    assert_eq!(
        result["brandComparison"],
        "exact-brand-version-multiset; order ignored; no brands omitted"
    );
}

#[test]
fn physical159_native158_mismatch_survives_matching_spoofed_ua_and_metadata() {
    let profile = fixture_profile();
    assert_eq!(profile.native.chrome_major, 158);
    let mut identity = fixture_identity(&profile);
    identity.browser_major = 159;
    identity.browser_version = "159.0.0.1".into();
    let result = report(&profile, &mut identity);
    assert_eq!(result["status"], "mismatched");
    assert_eq!(result["supportedContractMatch"], false);
    assert_eq!(status(&result, "physicalBrowserMajor"), "mismatch");
    assert_eq!(status(&result, "physicalBrowserFullVersion"), "mismatch");
    assert_eq!(
        result["majors"],
        json!({"physicalBrowser":159,"native":158,"requestedUserAgent":158,"navigatorUserAgent":158,"wireUserAgent":158})
    );
    assert!(!identity.profile_match);
}

#[test]
fn wire_language_is_checked_even_when_claimed_warning_arrays_are_empty() {
    let profile = fixture_profile();
    for (actual, expected) in [
        (json!("fr"), "mismatch"),
        (Value::Null, "unavailable"),
        (json!(false), "invalid"),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["requestHeaders"]
            ["accept-language"] = actual;
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "wireAcceptLanguage"), expected, "{result}");
        assert_eq!(result["supportedContractMatch"], false);
        assert!(identity.details["profileApplication"]["mismatched"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}

#[test]
fn known_uncarried_profile_overrides_cannot_be_erased_by_sidecar_warning_arrays() {
    let registry = crate::fingerprint::default_profile();
    for raw in [
        json!({"userAgentData":{"formFactors":["Desktop"]}}),
        json!({"userAgentData":{"uaFullVersion":"158.0.0.1"}}),
    ] {
        let selected =
            crate::browser_profile::resolve_identity(&registry, None, Some(&raw.to_string()))
                .unwrap();
        let profile =
            BrowserProfileV1::build(&registry, &selected, &BTreeMap::new(), None, None).unwrap();
        assert!(!profile.unsupported.is_empty());
        let mut identity = fixture_identity(&profile);
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "profile.unsupported"), "unavailable");
        assert_eq!(result["status"], "incomplete");
        assert_eq!(result["supportedContractMatch"], false);
        assert!(identity.details["profileApplication"]["unsupported"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}

#[test]
fn basic_facts_are_recomputed_despite_false_empty_report_warning_arrays() {
    let mut profile = fixture_profile();
    profile.viewport = Some(crate::browser_profile::Viewport {
        width: 800,
        height: 600,
    });
    profile.locale = Some("fr-FR".into());
    for (field, actual, expected) in [
        ("platform", json!("wrong-platform"), "mismatch"),
        ("deviceScaleFactor", json!(2.5), "mismatch"),
        ("language", json!("wrong-language"), "mismatch"),
        ("languages", json!(["wrong-language"]), "mismatch"),
        ("hardwareConcurrency", json!("eight"), "invalid"),
        ("vendor", Value::Null, "unavailable"),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"][field] = actual;
        let result = report(&profile, &mut identity);
        assert_eq!(
            status(&result, &format!("basic.{field}")),
            expected,
            "{result}"
        );
        assert_eq!(result["supportedContractMatch"], false);
    }
    let mut identity = fixture_identity(&profile);
    identity.details.get_mut("profileApplication").unwrap()["observed"]["viewport"]["width"] =
        json!(801);
    assert_eq!(
        status(&report(&profile, &mut identity), "basic.viewport.width"),
        "mismatch"
    );
    let mut identity = fixture_identity(&profile);
    identity.details.get_mut("profileApplication").unwrap()["observed"]["deviceScaleFactor"] =
        json!(profile.device_scale_factor as u64);
    assert_eq!(
        status(&report(&profile, &mut identity), "basic.deviceScaleFactor"),
        "match"
    );
}

#[test]
fn old_missing_observations_and_absent_application_are_explicitly_incomplete() {
    let profile = fixture_profile();
    for application in [Some(json!({"version":1,"certified":false})), None] {
        let mut identity = fixture_identity(&profile);
        identity.details.clear();
        if let Some(value) = application {
            identity.details.insert("profileApplication".into(), value);
        }
        let result = report(&profile, &mut identity);
        assert_eq!(result["status"], "incomplete");
        assert_eq!(result["supportedContractMatch"], false);
        assert_eq!(status(&result, "userAgentData.low.mobile"), "unavailable");
        assert_eq!(status(&result, "clientHints.sec-ch-ua"), "unavailable");
        assert_eq!(result["majors"]["navigatorUserAgent"], Value::Null);
    }
}

#[test]
fn every_api_field_reports_real_mismatch_invalid_and_missing_values() {
    let profile = fixture_profile();
    for (section, keys) in [("low", LOW), ("high", HIGH)] {
        for field in keys {
            for mode in ["mismatch", "invalid", "missing"] {
                let mut identity = fixture_identity(&profile);
                let values = &mut identity.details.get_mut("profileApplication").unwrap()
                    ["observed"]["userAgentData"][section];
                match mode {
                    "missing" => {
                        values.as_object_mut().unwrap().remove(*field);
                    }
                    "invalid" => values[field] = Value::Null,
                    _ => {
                        values[field] = match *field {
                            "brands" | "fullVersionList" => json!([]),
                            "mobile" | "wow64" => json!(!values[field].as_bool().unwrap()),
                            _ => json!("different"),
                        };
                    }
                }
                let result = report(&profile, &mut identity);
                assert_eq!(
                    status(&result, &format!("userAgentData.{section}.{field}")),
                    if mode == "missing" {
                        "unavailable"
                    } else {
                        mode
                    },
                    "{field}/{mode}: {result}"
                );
                assert_eq!(result["supportedContractMatch"], false);
            }
        }
    }
}

#[test]
fn declared_api_errors_and_per_field_unavailability_never_certify_values() {
    let profile = fixture_profile();
    for (state, expected) in [
        ("observed", "match"),
        ("unavailable", "unavailable"),
        ("error", "unavailable"),
        ("invalid", "invalid"),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"]
            ["status"] = json!(state);
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "userAgentData.collection"), expected);
    }
    for (list, expected) in [("unavailable", "unavailable"), ("invalid", "invalid")] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"]
            [list] = json!(["low.mobile"]);
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "userAgentData.low.mobile"), expected);
        assert_eq!(result["supportedContractMatch"], false);
    }
}

#[test]
fn brand_comparison_keeps_all_pairs_and_duplicates_but_ignores_order() {
    let profile = fixture_profile();
    let mut identity = fixture_identity(&profile);
    let values =
        &mut identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"];
    values["low"]["brands"].as_array_mut().unwrap().reverse();
    values["high"]["fullVersionList"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(report(&profile, &mut identity)["status"], "matched");
    for mode in ["remove", "duplicate"] {
        let mut identity = fixture_identity(&profile);
        let entries = identity.details.get_mut("profileApplication").unwrap()["observed"]
            ["userAgentData"]["low"]["brands"]
            .as_array_mut()
            .unwrap();
        if mode == "remove" {
            entries.remove(0);
        } else {
            entries.push(entries[0].clone());
        }
        assert_eq!(
            status(&report(&profile, &mut identity), "userAgentData.low.brands"),
            "mismatch"
        );
    }
}

#[test]
fn structured_header_parser_checks_typed_values_quotes_parameters_and_lists() {
    for (field, raw, expected) in [
        ("mobile", "?0", json!(false)),
        ("wow64", "?1", json!(true)),
        ("platform", r#""a\"b\\c""#, json!("a\"b\\c")),
        ("model", r#""""#, json!("")),
        (
            "brands",
            r#""A\"B";v="1", "GREASE";v="0""#,
            json!([{"brand":"A\"B","version":"1"},{"brand":"GREASE","version":"0"}]),
        ),
    ] {
        assert_eq!(parse_hint(field, raw), Some(expected), "{field}: {raw}");
    }
    for (field, raw) in [
        ("mobile", r#""false""#),
        ("mobile", "0"),
        ("platform", "?0"),
        ("platform", r#""Linux";x=1"#),
        ("brands", r#"("A");v="1""#),
        ("brands", r#"A;v="1""#),
        ("brands", r#""A""#),
        ("brands", r#""A";v=1"#),
        ("brands", r#""A";v="1";x=1"#),
        ("brands", "not valid !!!"),
        ("platform", "unterminated\""),
    ] {
        assert!(parse_hint(field, raw).is_none(), "{field}: {raw}");
    }
    assert!(parse_hint("brands", &[r#""A";v="1""#; 9].join(",")).is_none());
}

#[test]
fn wire_comparison_handles_all_hint_types_and_missing_or_contradictory_evidence() {
    let profile = fixture_profile();
    for (header, field) in HINTS {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["clientHints"]
            ["requests"][0]["headers"]
            .as_object_mut()
            .unwrap()
            .remove(*header);
        let result = report(&profile, &mut identity);
        assert_eq!(
            status(&result, &format!("clientHints.{header}")),
            "unavailable"
        );
        let mut identity = fixture_identity(&profile);
        let raw = match *field {
            "mobile" | "wow64" => "?1",
            "brands" | "fullVersionList" => r#""Different";v="1""#,
            _ => r#""different""#,
        };
        identity.details.get_mut("profileApplication").unwrap()["observed"]["clientHints"]
            ["requests"][0]["headers"][header] = json!(raw);
        assert_eq!(
            status(
                &report(&profile, &mut identity),
                &format!("clientHints.{header}")
            ),
            "mismatch"
        );
    }
    let mut identity = fixture_identity(&profile);
    identity.details.get_mut("profileApplication").unwrap()["observed"]["clientHints"]
        ["requests"][0]["headers"]["sec-ch-ua-mobile"] = json!("not-a-boolean");
    assert_eq!(report(&profile, &mut identity)["status"], "invalid");
}

#[test]
fn separate_wire_requests_keep_provenance_and_never_hide_contradictions() {
    let profile = fixture_profile();
    let mut identity = fixture_identity(&profile);
    let mut natural = json!({"url":"https://a.test/asset","phase":"same-origin-resource","headers":{"sec-ch-ua-mobile":"?1"}});
    let requests = identity.details.get_mut("profileApplication").unwrap()["observed"]
        ["clientHints"]["requests"]
        .as_array_mut()
        .unwrap();
    requests.push(natural.clone());
    let result = report(&profile, &mut identity);
    assert_eq!(status(&result, "clientHints.sec-ch-ua-mobile"), "mismatch");
    let row = result["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["field"] == "clientHints.sec-ch-ua-mobile")
        .unwrap();
    assert_eq!(row["provenance"], "wire.requests[0,1]");
    let mut identity = fixture_identity(&profile);
    natural["headers"] = json!({});
    identity.details.get_mut("profileApplication").unwrap()["observed"]["clientHints"]["requests"]
        .as_array_mut()
        .unwrap()
        .push(natural);
    assert_eq!(report(&profile, &mut identity)["status"], "matched");
}

#[test]
fn wire_truncation_empty_or_non_navigation_ledger_is_incomplete() {
    let profile = fixture_profile();
    for mode in ["truncated", "empty", "no-navigation", "missing"] {
        let mut identity = fixture_identity(&profile);
        let observed = &mut identity.details.get_mut("profileApplication").unwrap()["observed"];
        match mode {
            "truncated" => observed["clientHints"]["truncated"] = json!(true),
            "empty" => observed["clientHints"]["requests"] = json!([]),
            "missing" => {
                observed.as_object_mut().unwrap().remove("clientHints");
            }
            _ => observed["clientHints"]["requests"][0]["phase"] = json!("same-origin-resource"),
        }
        let result = report(&profile, &mut identity);
        assert_eq!(status(&result, "clientHints.collection"), "unavailable");
        assert_eq!(result["supportedContractMatch"], false);
    }
}

#[test]
fn malformed_new_schema_and_foreign_wire_records_are_rejected_atomically() {
    let profile = fixture_profile();
    for mode in [
        "unknown-status",
        "unknown-agent",
        "unknown-low",
        "unknown-path",
        "duplicate-path",
        "agent-null",
        "hints-null",
        "bad-phase",
        "foreign",
        "credentials",
        "bad-url",
        "wrong-port",
        "bad-header",
        "large-header",
        "control-header",
        "large-ledger",
    ] {
        let mut identity = fixture_identity(&profile);
        let observed = &mut identity.details.get_mut("profileApplication").unwrap()["observed"];
        match mode {
            "unknown-status" => observed["userAgentData"]["status"] = json!("pretend"),
            "unknown-agent" => observed["userAgentData"]["extra"] = json!(true),
            "unknown-low" => observed["userAgentData"]["low"]["extra"] = json!(true),
            "unknown-path" => observed["userAgentData"]["invalid"] = json!(["low.extra"]),
            "duplicate-path" => {
                observed["userAgentData"]["unavailable"] = json!(["low.mobile", "low.mobile"])
            }
            "agent-null" => observed["userAgentData"] = Value::Null,
            "hints-null" => observed["clientHints"] = Value::Null,
            "bad-phase" => observed["clientHints"]["requests"][0]["phase"] = json!("invented"),
            "foreign" => {
                observed["clientHints"]["requests"][0]["url"] = json!("https://other.test/x")
            }
            "credentials" => {
                observed["clientHints"]["requests"][0]["url"] = json!("https://user:pass@a.test/x")
            }
            "bad-url" => observed["clientHints"]["requests"][0]["url"] = json!("not-a-url"),
            "wrong-port" => {
                observed["clientHints"]["requests"][0]["url"] = json!("https://a.test:444/x")
            }
            "bad-header" => {
                observed["clientHints"]["requests"][0]["headers"]["cookie"] = json!("secret")
            }
            "large-header" => {
                observed["clientHints"]["requests"][0]["headers"]["sec-ch-ua-model"] =
                    json!("x".repeat(1025))
            }
            "control-header" => {
                observed["clientHints"]["requests"][0]["headers"]["sec-ch-ua-model"] =
                    json!("x\r\ny")
            }
            _ => {
                let entry = observed["clientHints"]["requests"][0].clone();
                observed["clientHints"]["requests"] = json!(vec![entry; 9]);
            }
        }
        let before = serde_json::to_value(&identity).unwrap();
        assert!(
            apply(&profile, &mut identity, "https://a.test/page").is_err(),
            "{mode}"
        );
        assert_eq!(serde_json::to_value(&identity).unwrap(), before, "{mode}");
    }
}

#[test]
fn scalar_brand_and_application_bounds_do_not_become_truncated_matches() {
    let profile = fixture_profile();
    for value in [json!("x".repeat(257)), json!("bad\nvalue"), json!(17)] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"]
            ["high"]["model"] = value;
        assert_eq!(
            status(&report(&profile, &mut identity), "userAgentData.high.model"),
            "invalid"
        );
    }
    for value in [
        json!([{"brand":"","version":"1"}]),
        json!([{"brand":"A","version":""}]),
        json!([{"brand":"A","version":"1","extra":true}]),
        json!(vec![json!({"brand":"A","version":"1"}); 9]),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgentData"]
            ["low"]["brands"] = value;
        assert_eq!(
            status(&report(&profile, &mut identity), "userAgentData.low.brands"),
            "invalid"
        );
    }
    for oversize_before in [true, false] {
        let mut identity = fixture_identity(&profile);
        let application = identity.details.get_mut("profileApplication").unwrap();
        application["padding"] = json!("");
        let initial_size = serde_json::to_vec(application).unwrap().len();
        let padding = if oversize_before {
            MAX_APPLICATION
        } else {
            MAX_APPLICATION - initial_size - 1
        };
        application["padding"] = json!("x".repeat(padding));
        assert_eq!(
            serde_json::to_vec(application).unwrap().len() > MAX_APPLICATION,
            oversize_before
        );
        let before = serde_json::to_value(&identity).unwrap();
        assert!(apply(&profile, &mut identity, "https://a.test/page").is_err());
        assert_eq!(serde_json::to_value(&identity).unwrap(), before);
    }
}

#[test]
fn missing_ambiguous_full_version_and_nonchrome_ua_stay_uncertified() {
    let mut profile = fixture_profile();
    for brand in &mut profile.user_agent_data.full_version_list {
        brand.brand = "Unspecified".into();
    }
    assert!(full_version(&profile).is_null());
    let mut profile = fixture_profile();
    for brand in &mut profile.user_agent_data.full_version_list {
        if brand.brand == "Chromium" {
            brand.version = "different".into();
        }
    }
    assert!(full_version(&profile).is_null());
    for value in [
        None,
        Some("plain-agent"),
        Some("Chrome/nope"),
        Some("Chromium/0"),
        Some("Chrome/65536"),
    ] {
        assert_eq!(major(value), None);
    }
    assert_eq!(major(Some("Example Chromium/158.1")), Some(158));
    let profile = fixture_profile();
    let mut identity = fixture_identity(&profile);
    identity.requested_user_agent = None;
    identity.details.get_mut("profileApplication").unwrap()["observed"]["userAgent"] =
        json!("Other/158");
    let result = report(&profile, &mut identity);
    assert_eq!(status(&result, "requestedUserAgentMajor"), "unavailable");
    assert_eq!(status(&result, "navigatorUserAgentMajor"), "unavailable");
    assert_eq!(status(&result, "navigatorUserAgent"), "mismatch");
    assert_eq!(result["supportedContractMatch"], false);
}

#[test]
fn prior_basic_mismatches_and_missing_or_malformed_reports_remain_visible() {
    let profile = fixture_profile();
    for (key, expected) in [
        ("mismatched", "mismatch"),
        ("unavailable", "unavailable"),
        ("unsupported", "unavailable"),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()[key] = json!(["existing.field"]);
        assert_eq!(
            status(
                &report(&profile, &mut identity),
                &format!("profileApplication.{key}")
            ),
            expected
        );
    }
    for bad in [
        json!(null),
        json!([1]),
        json!(["x".repeat(257)]),
        json!(vec!["field"; 129]),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.get_mut("profileApplication").unwrap()["mismatched"] = bad;
        assert!(apply(&profile, &mut identity, "https://a.test/page").is_err());
    }
    for bad in [
        json!([]),
        json!({"version":2,"certified":false}),
        json!({"version":1,"certified":true}),
    ] {
        let mut identity = fixture_identity(&profile);
        identity.details.insert("profileApplication".into(), bad);
        assert!(apply(&profile, &mut identity, "https://a.test/page").is_err());
    }
    let mut invalid_profile = profile.clone();
    invalid_profile.version = 2;
    assert!(apply(
        &invalid_profile,
        &mut fixture_identity(&profile),
        "https://a.test/page"
    )
    .is_err());
}

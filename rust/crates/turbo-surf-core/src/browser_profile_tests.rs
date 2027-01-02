use super::*;

fn resolved(raw: &Value) -> ResolvedIdentity {
    resolve_identity(
        &fingerprint::default_profile(),
        None,
        Some(&raw.to_string()),
    )
    .unwrap()
}
fn profile(raw: &Value) -> BrowserProfileV1 {
    let base = fingerprint::default_profile();
    let identity = resolved(raw);
    let wire = BTreeMap::from([(
        "user-agent".into(),
        identity.fingerprint["userAgent"].as_str().unwrap().into(),
    )]);
    BrowserProfileV1::build(&base, &identity, &wire, None, None).unwrap()
}

#[test]
fn selected_registry_drives_every_literal_default_without_process_global_state() {
    for registry in [
        fingerprint::default_profile(),
        fingerprint::profile_at(1),
        fingerprint::profile_at(25),
    ] {
        let value = resolve_identity(&registry, None, None).unwrap();
        assert_eq!(value.fingerprint["userAgent"], registry.user_agent);
        assert_eq!(value.fingerprint["fullVersion"], registry.full_version);
        assert_eq!(value.fingerprint["platform"], registry.nav_platform);
        assert_eq!(value.fingerprint["deviceMemory"], registry.device_memory);
        assert_eq!(
            value.fingerprint["screen"]["height"],
            registry.screen_height
        );
        assert!(value.provenance.values().all(|source| source == "registry"));
        assert!(value.unsupported.is_empty());
        assert_eq!(
            resolve_identity(&registry, Some(""), Some("")).unwrap(),
            value
        );
    }
}

#[test]
fn navigator_precedence_and_partial_screen_overlay_are_explicit() {
    let base = fingerprint::default_profile();
    let selected = resolve_identity(&base, Some("Session-agent"), None).unwrap();
    assert_eq!(selected.fingerprint["userAgent"], "Session-agent");
    assert_eq!(selected.provenance["userAgent"], "session-user-agent");
    let fp = resolve_identity(
        &base,
        Some("Session-agent"),
        Some(r#"{"userAgent":"FP-agent","screen":{"width":2560},"hardwareConcurrency":16}"#),
    )
    .unwrap();
    assert_eq!(fp.fingerprint["userAgent"], "FP-agent");
    assert_eq!(fp.provenance["userAgent"], "fingerprint-override");
    assert_eq!(fp.fingerprint["screen"]["width"], 2560);
    assert_eq!(fp.fingerprint["screen"]["height"], base.screen_height);
    assert_eq!(selected.fingerprint["screen"]["width"], base.screen_width);
    assert_eq!(base, fingerprint::default_profile());
}

#[test]
fn bounded_unknown_literals_are_reported_and_never_treated_as_code() {
    let value =
        resolved(&json!({"futureField":{"enabled":true,"literal":"globalThis.shouldNotRun=true"}}));
    assert_eq!(value.unsupported, vec!["fingerprint.futureField"]);
    assert_eq!(
        value.fingerprint["futureField"]["literal"],
        "globalThis.shouldNotRun=true"
    );
    let wire = profile(
        &json!({"futureField":1,"connection":{"rtt":12},"outerWidth":1600,"pdfViewerEnabled":false}),
    );
    assert!(wire.unsupported.contains(&"fingerprint.futureField".into()));
    assert!(wire.unsupported.contains(&"fingerprint.connection".into()));
    assert!(wire.unsupported.contains(&"fingerprint.outerWidth".into()));
    assert!(wire
        .unsupported
        .contains(&"fingerprint.pdfViewerEnabled".into()));
}

#[test]
fn malformed_json_shape_depth_keys_and_bytes_fail_before_use() {
    let base = fingerprint::default_profile();
    for raw in [
        "[",
        "null",
        "[]",
        "true",
        "1",
        r#"{"constructor":1}"#,
        r#"{"x":{"__proto__":{}}}"#,
        r#"{"x":{"prototype":1}}"#,
        r#"{"odd key":1}"#,
        r#"{"0key":1}"#,
        r#"{"_key":1}"#,
        r#"{"x":{"x":{"x":{"x":{"x":1}}}}}"#,
    ] {
        assert!(resolve_identity(&base, None, Some(raw)).is_err(), "{raw}");
    }
    assert!(resolve_identity(&base, None, Some(&" ".repeat(MAX_PROFILE_BYTES + 1))).is_err());
    assert!(resolve_identity(
        &base,
        None,
        Some(&json!({"field":"x".repeat(1025)}).to_string())
    )
    .is_err());
    assert!(resolve_identity(&base, None, Some(&json!({"field":vec![0;33]}).to_string())).is_err());
    let values: serde_json::Map<String, Value> =
        (0..33).map(|i| (format!("field{i}"), json!(i))).collect();
    assert!(resolve_identity(&base, None, Some(&Value::Object(values).to_string())).is_err());
    let values: serde_json::Map<String, Value> =
        (0..20).map(|i| (format!("field{i}"), json!(i))).collect();
    assert!(resolve_identity(&base, None, Some(&Value::Object(values).to_string())).is_err());
    assert!(resolve_identity(&base, Some("bad\r\nagent"), None).is_err());
}

#[test]
fn every_known_override_rejects_wrong_type_or_out_of_range_value() {
    let cases = [
        json!({"userAgent":""}),
        json!({"userAgent":"🦀"}),
        json!({"platform":1}),
        json!({"vendor":"bad\n"}),
        json!({"hardwareConcurrency":0}),
        json!({"hardwareConcurrency":257}),
        json!({"hardwareConcurrency":1.5}),
        json!({"deviceMemory":0.1}),
        json!({"deviceMemory":33}),
        json!({"maxTouchPoints":33}),
        json!({"devicePixelRatio":0}),
        json!({"devicePixelRatio":8.1}),
        json!({"devicePixelRatio":null}),
        json!({"innerWidth":-1}),
        json!({"availLeft":-32769}),
        json!({"colorDepth":65}),
        json!({"chromeMajor":0}),
        json!({"chromeMajor":65535}),
        json!({"chromeMajor":"158"}),
        json!({"fullVersion":"158.0.0"}),
        json!({"fullVersion":"158.no.0.0"}),
        json!({"defaultMajor":158}),
        json!({"defaultUserAgent":"x"}),
        json!({"languages":true}),
        json!({"languages":[1]}),
        json!({"languages":[""]}),
        json!({"languages":vec!["en";9]}),
        json!({"screen":true}),
        json!({"screen":{"width":0}}),
        json!({"screen":{"unknown":1}}),
        json!({"userAgentData":true}),
        json!({"userAgentData":{"unknown":1}}),
        json!({"userAgentData":{"mobile":1}}),
        json!({"pdfViewerEnabled":1}),
        json!({"connection":[]}),
        json!({"locale":""}),
        json!({"locale":"fr_FR"}),
        json!({"locale":"fr-"}),
    ];
    for input in cases {
        assert!(
            resolve_identity(
                &fingerprint::default_profile(),
                None,
                Some(&input.to_string())
            )
            .is_err(),
            "{input}"
        );
    }
}

#[test]
fn supported_overrides_keep_all_min_max_and_optional_observation_values() {
    let value = resolved(
        &json!({"hardwareConcurrency":256,"deviceMemory":0.25,"maxTouchPoints":32,"devicePixelRatio":8,
        "innerWidth":0,"innerHeight":32768,"outerWidth":0,"outerHeight":32768,"availLeft":-32768,"availTop":32768,
        "availWidth":0,"availHeight":32768,"colorDepth":1,"pixelDepth":64,"pdfViewerEnabled":true,"languages":[],
        "screen":{"width":32768,"height":1,"availWidth":0,"availHeight":32768,"availLeft":-10,"availTop":10,"colorDepth":24,"pixelDepth":24}}),
    );
    assert_eq!(value.fingerprint["deviceMemory"], 0.25);
    assert_eq!(value.fingerprint["screen"]["height"], 1);
    assert!(version("158.0.8127.108"));
    assert!(!version("1.2.3.4.5"));
    assert!(!version("158..8127.108"));
    assert!(!version(&"1".repeat(65)));
    assert!(!version("4294967296.1.1.1"));
    assert!(valid_key("Field.path_name-v1"));
    assert!(!valid_key("a[b]"));
}

#[test]
fn ua_data_lists_flags_and_literal_values_are_validated() {
    let mut input = json!({"userAgentData":{"brands":[{"brand":"Example","version":"1"}],"fullVersionList":[{"brand":"Example","version":"1.0.0.0"}],
        "mobile":false,"platform":"Linux","platformVersion":"6.0.0","architecture":"x86","bitness":"64","model":"","wow64":false,"uaFullVersion":"158.0.8127.108","formFactors":["Desktop"]}});
    resolve_identity(
        &fingerprint::default_profile(),
        None,
        Some(&input.to_string()),
    )
    .unwrap();
    for bad in [
        json!(true),
        json!([{}]),
        json!([{"brand":"x","version":1}]),
        json!([{"brand":"x","version":"1","extra":true}]),
        json!(vec![json!({"brand":"x","version":"1"}); 9]),
    ] {
        input["userAgentData"]["brands"] = bad;
        assert!(resolve_identity(
            &fingerprint::default_profile(),
            None,
            Some(&input.to_string())
        )
        .is_err());
    }
}

#[test]
fn browser_contract_round_trips_required_fields_and_rejects_unknown_version_or_key() {
    let base = fingerprint::default_profile();
    let result = profile(&json!({}));
    result.validate().unwrap();
    assert_eq!(result.native.chrome_major, base.chrome_major);
    assert_eq!(result.native.full_version, base.full_version);
    assert_eq!(
        result.device_scale_factor,
        f64::from(fingerprint::DEVICE_PIXEL_RATIO)
    );
    let encoded = serde_json::to_value(&result).unwrap();
    assert!(encoded.get("viewport").is_none());
    assert!(encoded.get("locale").is_none());
    assert_eq!(
        serde_json::from_value::<BrowserProfileV1>(encoded.clone()).unwrap(),
        result
    );
    let mut invalid = encoded.clone();
    invalid["unknown"] = json!(1);
    assert!(serde_json::from_value::<BrowserProfileV1>(invalid).is_err());
    let mut invalid = encoded;
    invalid.as_object_mut().unwrap().remove("native");
    assert!(serde_json::from_value::<BrowserProfileV1>(invalid).is_err());
    let mut result = result;
    result.version = 2;
    assert!(result.validate().is_err());
}

#[test]
fn wire_headers_and_context_locale_have_distinct_explicit_provenance() {
    let base = fingerprint::default_profile();
    let resolved = resolve_identity(&base, Some("session-UA"), None).unwrap();
    let wire = BTreeMap::from([
        ("user-agent".into(), "leased-UA".into()),
        ("accept-language".into(), "de-DE".into()),
    ]);
    let out =
        BrowserProfileV1::build(&base, &resolved, &wire, Some([900, 700]), Some("fr-FR")).unwrap();
    assert_eq!(out.user_agent, "leased-UA");
    assert_eq!(out.accept_language, "de-DE");
    assert_eq!(out.locale.as_deref(), Some("fr-FR"));
    assert_eq!(out.requested.languages, Some(vec!["fr-FR".into()]));
    assert_eq!(out.provenance["requestUA"], "native-request-headers");
    assert_eq!(out.provenance["effectiveNavigatorUA"], "session-user-agent");
    assert_eq!(out.provenance["languages"], "context-locale");
    assert_eq!(out.provenance["locale"], "context-locale");
    let out =
        BrowserProfileV1::build(&base, &resolved, &BTreeMap::new(), None, Some("fr-FR")).unwrap();
    assert_eq!(out.user_agent, base.user_agent);
    assert_eq!(out.accept_language, base.accept_language);
    assert_eq!(out.locale.as_deref(), Some("fr-FR"));
    assert_eq!(out.provenance["requestUA"], "registry-wire-default");
    assert_eq!(out.provenance["acceptLanguage"], "registry-wire-default");
    assert_eq!(
        profile(&json!({})).provenance["acceptLanguage"],
        "registry-wire-default"
    );
}

#[test]
fn explicit_wire_and_fingerprint_ua_conflict_fails_without_mutating_inputs() {
    let base = fingerprint::default_profile();
    let identity = resolved(&json!({"userAgent":"fp-UA"}));
    let before = identity.clone();
    let wire = BTreeMap::from([("user-agent".into(), "wire-UA".into())]);
    assert!(BrowserProfileV1::build(&base, &identity, &wire, None, None)
        .unwrap_err()
        .contains("conflicts"));
    assert_eq!(identity, before);
    assert!(
        BrowserProfileV1::build(&base, &identity, &BTreeMap::new(), None, None)
            .unwrap_err()
            .contains("conflicts")
    );
    assert!(BrowserProfileV1::build(
        &base,
        &identity,
        &BTreeMap::from([("user-agent".into(), "fp-UA".into())]),
        None,
        None
    )
    .is_ok());
}

#[test]
fn declared_ua_metadata_overlays_and_derived_major_follow_native_resolution() {
    let out = profile(
        &json!({"userAgent":"Mozilla Chrome/159.0.0.0","userAgentData":{"mobile":true,"platform":"Custom"}}),
    );
    assert!(out.user_agent_data.mobile);
    assert_eq!(out.user_agent_data.platform, "Custom");
    assert!(out
        .user_agent_data
        .brands
        .iter()
        .any(|b| b.brand == "Chromium" && b.version == "159"));
    let major = crate::browser::RELEASES[0].major;
    let out = profile(
        &json!({"userAgent":"Chrome/159.0.0.0","chromeMajor":major,"fullVersion":crate::browser::RELEASES[0].full_version}),
    );
    assert!(out
        .user_agent_data
        .brands
        .iter()
        .any(|b| b.brand == "Chromium" && b.version == major.to_string()));
    let out = profile(
        &json!({"userAgent":"plain-agent","locale":"fr-FR","colorDepth":24,"pixelDepth":24}),
    );
    assert_eq!(out.locale.as_deref(), Some("fr-FR"));
    assert_eq!(out.requested.color_depth, Some(24));
}

#[test]
fn typed_contract_rejects_all_numeric_text_list_and_native_version_errors() {
    let changes: &[fn(&mut BrowserProfileV1)] = &[
        |p| p.native.chrome_major = 1,
        |p| p.native.full_version = "158.0.0.1".into(),
        |p| p.user_agent.clear(),
        |p| p.user_agent = "é".into(),
        |p| p.accept_language = "é".into(),
        |p| p.platform = "x".repeat(257),
        |p| {
            p.viewport = Some(Viewport {
                width: 0,
                height: 1,
            })
        },
        |p| {
            p.viewport = Some(Viewport {
                width: 1,
                height: 16385,
            })
        },
        |p| p.locale = Some("fr_FR".into()),
        |p| p.device_scale_factor = f64::NAN,
        |p| p.device_scale_factor = 0.0,
        |p| {
            p.user_agent_data.brands = vec![ProfileBrand {
                brand: String::new(),
                version: "1".into(),
            }]
        },
        |p| {
            p.user_agent_data.full_version_list = vec![
                ProfileBrand {
                    brand: "x".into(),
                    version: "1".into()
                };
                9
            ]
        },
        |p| p.user_agent_data.model = "x".repeat(257),
        |p| p.requested.languages = Some(vec!["en".into(); 9]),
        |p| p.requested.hardware_concurrency = Some(0),
        |p| p.requested.device_memory = Some(33.0),
        |p| p.requested.max_touch_points = Some(33),
        |p| p.requested.color_depth = Some(0),
        |p| p.requested.pixel_depth = Some(65),
        |p| {
            p.requested.screen = Some(Screen {
                width: 32769,
                height: 1,
            })
        },
        |p| p.unsupported = vec!["x".into(); 65],
        |p| {
            p.provenance
                .insert("bad key".into(), "x".into())
                .map(|_| ())
                .unwrap_or(())
        },
    ];
    for change in changes {
        let mut p = profile(&json!({}));
        change(&mut p);
        assert!(p.validate().is_err(), "{p:?}");
    }
    let mut p = profile(&json!({}));
    p.requested = RequestedValues::default();
    p.validate().unwrap();
}

#[test]
fn locale_tags_reject_malformed_structure_without_rewriting_valid_spelling() {
    for valid in [
        "fr",
        "fR-fr",
        "zh-Hant-TW",
        "de-DE-u-co-phonebk",
        "en-x-a",
        "sl-rozaj-biske-1994",
        "abcde",
        "es-419",
    ] {
        assert!(valid_locale(valid), "{valid}");
        let profile = profile(&json!({"locale":valid,"platform":""}));
        assert_eq!(profile.locale.as_deref(), Some(valid));
        assert_eq!(profile.platform, "");
    }
    for invalid in [
        "",
        "fr-",
        "fr--FR",
        "a",
        "123",
        "en-a",
        "en-a-abc-a-def",
        "en-1901-1901",
        "en-ABCD-EF-GH",
        "en-x",
        "en-abcdefghijkl",
        "en-A1",
    ] {
        assert!(!valid_locale(invalid), "{invalid}");
        assert!(resolve_identity(
            &fingerprint::default_profile(),
            None,
            Some(&json!({"locale":invalid}).to_string())
        )
        .is_err());
        let mut wire = profile(&json!({}));
        wire.locale = Some(invalid.into());
        assert!(wire.validate().is_err());
    }
}

#[test]
fn resolved_output_limits_apply_after_registry_expansion_and_safe_key_admission() {
    let base = fingerprint::default_profile();
    let key = "a".repeat(128);
    let accepted = resolve_identity(
        &base,
        None,
        Some(&serde_json::to_string(&BTreeMap::from([(key.clone(), true)])).unwrap()),
    )
    .unwrap();
    assert_eq!(accepted.fingerprint[key.as_str()], true);
    let too_long = "a".repeat(129);
    let error = resolve_identity(
        &base,
        None,
        Some(&serde_json::to_string(&BTreeMap::from([(too_long, true)])).unwrap()),
    )
    .unwrap_err();
    assert!(error.contains("forbidden property"));
    // Input fits. Registry defaults still count toward the resolved output cap.
    let raw = json!({"payload":vec!["x".repeat(508);32]}).to_string();
    assert!(raw.len() <= MAX_PROFILE_BYTES);
    let error = resolve_identity(&base, None, Some(&raw)).unwrap_err();
    assert_eq!(error, "Resolved identity exceeds 16 KiB");
}

#[test]
fn wire_envelope_and_provenance_caps_are_independent() {
    let mut oversized = profile(&json!({}));
    oversized.provenance = (0..64)
        .map(|i| (format!("field{i}"), "x".repeat(256)))
        .collect();
    assert!(oversized
        .validate()
        .unwrap_err()
        .contains("Browser profile exceeds 16 KiB"));
    let mut too_many = profile(&json!({}));
    too_many.provenance = (0..65)
        .map(|i| (format!("field{i}"), "unit".into()))
        .collect();
    assert!(too_many
        .validate()
        .unwrap_err()
        .contains("provenance exceeds bounds"));
    let mut at_limit = profile(&json!({}));
    at_limit.provenance = (0..64)
        .map(|i| (format!("field{i}"), "unit".into()))
        .collect();
    at_limit.validate().unwrap();
}

#[test]
fn unavailable_high_entropy_literals_are_reported_without_replacing_supported_metadata() {
    let base = fingerprint::default_profile();
    let wire =
        profile(&json!({"userAgentData":{"uaFullVersion":"1.2.3.4","formFactors":["Desktop"]}}));
    assert!(wire
        .unsupported
        .contains(&"fingerprint.userAgentData.uaFullVersion".into()));
    assert!(wire
        .unsupported
        .contains(&"fingerprint.userAgentData.formFactors".into()));
    assert!(wire
        .user_agent_data
        .full_version_list
        .iter()
        .any(|brand| brand.brand == "Chromium" && brand.version == base.full_version));
    assert!(!wire.user_agent_data.mobile);
}

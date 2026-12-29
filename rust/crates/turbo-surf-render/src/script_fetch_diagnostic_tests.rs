//! Pure source admission/decoding controls. No DOM, network or browser fixture.
use super::*;

fn script_context() -> RequestContext {
    RequestContext::resource(
        "https://a.test/document",
        turbo_surf_core::request_context::Destination::Script,
        RequestMode::Cors,
    )
}

#[test]
fn diagnostic_redirect_resolves_relative_urls_and_rejects_bad_or_excess_hops() {
    let owner = owner_with_remaining(8);
    let base = url::Url::parse("https://a.test/scripts/start.js").unwrap();
    assert_eq!(
        redirect_target(&base, "../end.js#part", &owner, 19).unwrap(),
        "https://a.test/end.js#part"
    );
    assert_eq!(
        redirect_target(&base, "/end.js", &owner, 20).unwrap_err(),
        "Script redirect limit exceeded"
    );
    assert!(redirect_target(&base, "http://[", &owner, 0).is_err());
    assert!(!owner.seed.budget().is_cancelled());
    assert_eq!(owner.seed.budget().snapshot().unwrap().sources.len(), 1);
}

#[test]
fn diagnostic_redirect_preserves_same_origin_auth_and_strips_cross_origin_auth() {
    let mut context = script_context();
    let mut headers = BTreeMap::from([
        ("Authorization".into(), "Bearer one".into()),
        ("authorization".into(), "Bearer two".into()),
        ("x-fixture".into(), "kept".into()),
    ]);
    apply_redirect(
        &mut context,
        &mut headers,
        "https://a.test/start.js",
        "https://a.test/second.js",
        &[],
    );
    assert_eq!(headers.len(), 3);
    assert!(!context.origin_tainted);
    assert_eq!(context.redirect_site.as_deref(), Some("same-origin"));
    apply_redirect(
        &mut context,
        &mut headers,
        "https://a.test/second.js",
        "https://b.test/final.js",
        &[("ReFeRrEr-PoLiCy".into(), "no-referrer".into())],
    );
    assert_eq!(
        headers,
        BTreeMap::from([("x-fixture".into(), "kept".into())])
    );
    assert!(!context.origin_tainted);
    assert_eq!(context.redirect_site.as_deref(), Some("cross-site"));
    assert_eq!(
        context.referrer_policy,
        turbo_surf_core::referrer_policy::ReferrerPolicy::NoReferrer
    );
    apply_redirect(
        &mut context,
        &mut headers,
        "https://b.test/final.js",
        "https://a.test/return.js",
        &[],
    );
    assert!(context.origin_tainted);
    assert_eq!(context.redirect_site.as_deref(), Some("cross-site"));
    assert_eq!(
        headers,
        BTreeMap::from([("x-fixture".into(), "kept".into())])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn diagnostic_data_fetch_admits_decodes_and_registers_exact_classic_source() {
    let target = "data:text/javascript;charset=windows-1252,%E9#ignored";
    let mut owner = owner_with_remaining(2);
    owner.kind = SourceKind::Classic;
    owner.identity = target.into();
    let hints = ClientHints::default();
    let mut jar = CookieJar::default();
    let response = fetch(
        target,
        script_context(),
        BTreeMap::new(),
        &hints,
        &mut jar,
        ScriptPolicies::default(),
        ("", owner.clone()),
    )
    .await
    .unwrap();
    assert_eq!(response.response.html, "é");
    assert_eq!(response.response.body_bytes, [0xe9]);
    assert_eq!(
        response.response.final_url,
        target.split('#').next().unwrap()
    );
    let snapshot = owner.seed.budget().snapshot().unwrap();
    assert_eq!(snapshot.decoded_source_bytes, MAX_SOURCE_BYTES);
    assert_eq!(snapshot.network_charged_bytes, 0);
    assert_eq!(snapshot.network_reserved_bytes, 0);
    assert_eq!(snapshot.sources.len(), 2);
    assert_eq!(snapshot.sources[1].decoded_bytes, Some(2));
    assert!(owner.seed.errors().unwrap().is_empty());
    owner
        .seed
        .take_classic(&response.response.final_url, "é")
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn diagnostic_data_fetch_failures_cancel_and_record_actual_source_error() {
    for (target, remaining, expected) in [
        (
            "data:text/javascript;base64,%%%%",
            8,
            "Script data: URL is invalid or exceeds remaining byte budget",
        ),
        (
            "data:text/javascript;charset=windows-1252,%E9",
            1,
            "Diagnostic decoded source exceeds remaining byte budget",
        ),
    ] {
        let mut owner = owner_with_remaining(remaining);
        owner.identity = target.into();
        let hints = ClientHints::default();
        let mut jar = CookieJar::default();
        let error = fetch(
            target,
            script_context(),
            BTreeMap::new(),
            &hints,
            &mut jar,
            ScriptPolicies::default(),
            ("", owner.clone()),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error, expected, "{target}");
        assert_eq!(owner.seed.errors().unwrap(), vec![expected.to_owned()]);
        let snapshot = owner.seed.budget().snapshot().unwrap();
        assert!(snapshot.cancelled);
        assert_eq!(snapshot.fatal_reason.as_deref(), Some(expected));
        assert_eq!(snapshot.decoded_source_bytes, MAX_SOURCE_BYTES - remaining);
        assert_eq!(snapshot.network_charged_bytes, 0);
        assert_eq!(snapshot.sources[1].decoded_bytes, None);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn diagnostic_csp_rejection_precedes_local_source_admission_and_decode() {
    let owner = owner_with_remaining(8);
    let deny = |_target: &str, _redirected: bool| false;
    let policies = ScriptPolicies {
        request: Some(&deny),
        ..Default::default()
    };
    let hints = ClientHints::default();
    let mut jar = CookieJar::default();
    let error = fetch(
        "data:text/javascript,should_not_decode",
        script_context(),
        BTreeMap::new(),
        &hints,
        &mut jar,
        policies,
        ("", owner.clone()),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error, "Script blocked by Content Security Policy");
    let snapshot = owner.seed.budget().snapshot().unwrap();
    assert_eq!(snapshot.sources.len(), 1);
    assert_eq!(snapshot.decoded_source_bytes, MAX_SOURCE_BYTES - 8);
    assert_eq!(snapshot.network_charged_bytes, 0);
    assert!(!snapshot.cancelled);
    assert!(owner.seed.errors().unwrap().is_empty());
}

#[test]
fn percent_data_obeys_decoded_byte_bounds_and_keeps_literal_invalid_escapes() {
    let fixtures: &[(&str, &[u8], &str)] = &[
        ("data:,", b"", "text/plain;charset=US-ASCII"),
        ("data:text/javascript,a%3D1", b"a=1", "text/javascript"),
        ("data:,%00%FF", b"\x00\xff", "text/plain;charset=US-ASCII"),
        ("data:,%zz%", b"%zz%", "text/plain;charset=US-ASCII"),
    ];
    for &(url, expected, mime) in fixtures {
        let (bytes, actual_mime) = bounded_data(url, expected.len()).unwrap();
        assert_eq!(bytes.as_slice(), expected, "{url}");
        assert_eq!(actual_mime, mime, "{url}");
        if !expected.is_empty() {
            assert!(bounded_data(url, expected.len() - 1).is_err(), "{url}");
            assert!(bounded_data(url, 0).is_err(), "{url}");
        }
    }
}

#[test]
fn forgiving_base64_accepts_exact_output_bounds_padding_whitespace_and_trailing_bits() {
    let fixtures: &[(&str, &[u8])] = &[
        ("data:;base64,", b""),
        ("data:;base64,%20%0A%09", b""),
        ("data:text/javascript;base64,YQ==", b"a"),
        ("data:text/javascript;base64,YQ", b"a"),
        ("data:text/javascript;BASE64,Y%20Q%0A=%09=", b"a"),
        ("data:text/javascript;base64,YR==", b"a"),
        ("data:text/javascript;base64,YWI=", b"ab"),
        ("data:text/javascript;base64,YWI", b"ab"),
        ("data:text/javascript;base64,YWJj", b"abc"),
        ("data:text/javascript;base64,YWJjZA==", b"abcd"),
        ("data:text/javascript;base64,//8=", b"\xff\xff"),
    ];
    for &(url, expected) in fixtures {
        let (bytes, _) = bounded_data(url, expected.len())
            .unwrap_or_else(|error| panic!("exact base64 bound {url}: {error}"));
        assert_eq!(bytes.as_slice(), expected, "{url}");
        if !expected.is_empty() {
            assert!(bounded_data(url, expected.len() - 1).is_err(), "{url}");
        }
    }
}

#[test]
fn malformed_data_and_base64_never_become_empty_success() {
    for url in [
        "",
        "https://a.test/",
        "data:",
        "data:text/javascript",
        "data:;base64,A",
        "data:;base64,%%%%",
        "data:;base64,=YQ=",
        "data:;base64,Y===",
        "data:;base64,YQ===",
    ] {
        assert!(bounded_data(url, 16).is_err(), "{url}");
    }
}

#[test]
fn bounded_decoder_accepts_exact_utf8_length_and_rejects_one_byte_less() {
    let fixtures: &[(&[u8], &str, &str)] = &[
        (b"", "text/javascript", ""),
        (b"abc", "text/javascript", "abc"),
        (b"\xe9", "text/javascript;charset=windows-1252", "é"),
        (b"\x80", "text/javascript; Charset = windows-1252", "€"),
        (b"\x82\xa0", "text/javascript;charset=shift_jis", "あ"),
        (b"\xff", "text/javascript;charset=utf-8", "�"),
        (b"\xe2\x82", "text/javascript", "�"),
        (b"\xc0\xaf", "text/javascript", "��"),
        (b"\x00\xe9", "text/javascript;charset=utf-16be", "é"),
        (b"\x00\xd8", "text/javascript;charset=utf-16le", "�"),
        (b"\xff", "text/javascript;charset=not-a-charset", "�"),
    ];
    for &(bytes, mime, expected) in fixtures {
        let decoded = decode_bounded(bytes, mime, expected.len())
            .unwrap_or_else(|error| panic!("exact decoded bound {mime} {bytes:?}: {error}"));
        assert_eq!(decoded, expected, "{mime} {bytes:?}");
        if !expected.is_empty() {
            assert!(
                decode_bounded(bytes, mime, expected.len() - 1).is_err(),
                "{mime} {bytes:?}"
            );
            assert!(decode_bounded(bytes, mime, 0).is_err(), "{mime} {bytes:?}");
        }
    }
}

#[test]
fn bom_overrides_charset_and_does_not_consume_output_allowance() {
    let fixtures: &[(&[u8], &str, &str)] = &[
        (b"\xef\xbb\xbf", "text/javascript", ""),
        (b"\xff\xfe", "text/javascript", ""),
        (
            b"\xef\xbb\xbf\xc3\xa9",
            "text/javascript;charset=windows-1252",
            "é",
        ),
        (b"\xff\xfe\xe9\x00", "text/javascript;charset=utf-8", "é"),
        (
            b"\xfe\xff\x00A",
            "text/javascript;charset=windows-1252",
            "A",
        ),
        (b"\xff\xfe\x3d\xd8\x00\xde", "text/javascript", "😀"),
    ];
    for &(bytes, mime, expected) in fixtures {
        assert_eq!(
            decode_bounded(bytes, mime, expected.len()).unwrap(),
            expected
        );
        if !expected.is_empty() {
            assert!(decode_bounded(bytes, mime, expected.len() - 1).is_err());
        }
    }
}

#[test]
fn admitted_data_matches_actual_normal_script_fetch_mime_bytes_and_source_text() {
    for raw in [
        "data:,a%3D1",
        "data:,%zz",
        "data:,%C3%A9",
        "data:text/javascript,a%3D1#ignored",
        "data:;charset=utf-8,%C3%A9",
        "data:;base64,YQ==",
        "data:text/javascript;charset=windows-1252,%E9",
        "data:text/javascript;charset=utf-8,%C3%A9",
        "data:text/javascript;base64,YT0x",
        "data:text/javascript;BASE64,YQ==",
        "data:text/javascript;base64,YQ",
        "data:text/javascript;base64,YR==",
        "data:text/javascript;base64,Y%20Q%0A=%09=",
        "data:text/javascript;charset=utf-16le,%FF%FEa%00",
        "data:text/javascript;charset=unknown,%FF",
        "data:text/javascript;charset=windows-1252,%EF%BB%BFx",
    ] {
        let original = url::Url::parse(raw).unwrap();
        let normal = super::super::data_response(original.clone(), "")
            .unwrap_or_else(|error| panic!("normal admitted fixture {raw}: {error}"));
        let mut canonical = original;
        canonical.set_fragment(None);
        let (bytes, mime) = bounded_data(canonical.as_str(), normal.response.body_bytes.len())
            .unwrap_or_else(|error| panic!("bounded admitted fixture {raw}: {error}"));
        assert_eq!(bytes, normal.response.body_bytes, "{raw}");
        assert_eq!(mime, normal.response.content_type, "{raw}");
        let decoded = decode_bounded(&bytes, &mime, normal.response.html.len())
            .unwrap_or_else(|error| panic!("bounded source fixture {raw}: {error}"));
        assert_eq!(decoded, normal.response.html, "{raw}");
    }
}

fn owner_with_remaining(remaining: usize) -> ScriptRequest {
    let snapshot = crate::diagnostic_request::DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::new(),
        crate::diagnostic_request::DiagnosticProfileSelection::RegistryDefault,
        0.0,
    )
    .unwrap();
    let seed = crate::runtime::diagnostic::Seed::new(snapshot);
    let prior = seed
        .budget()
        .admit(SourceKind::Classic, "prior-inline")
        .unwrap();
    prior.charge_decoded(MAX_SOURCE_BYTES - remaining).unwrap();
    seed.request(SourceKind::Module, "blob:https://a.test/owned".into())
}

#[test]
fn owned_blob_lookup_checks_remaining_bytes_before_copy_and_strips_fragment() {
    let target = "blob:https://a.test/owned";
    for (bytes, remaining, accepted) in [
        (&b"abc"[..], 3, true),
        (&b"abcd"[..], 3, false),
        (&b""[..], 0, true),
    ] {
        let owner = owner_with_remaining(remaining);
        let held: Rc<[u8]> = Rc::from(bytes);
        let lookup = |url: &str| (url == target).then(|| (held.clone(), "text/javascript".into()));
        let policies = ScriptPolicies {
            blob: Some(&lookup),
            ..Default::default()
        };
        let parsed = url::Url::parse(&format!("{target}#fragment")).unwrap();
        let result = local_response(parsed.clone(), &policies, &owner);
        if accepted {
            let response = result.unwrap();
            let normal = super::super::blob_response(parsed, &lookup, "").unwrap();
            assert_eq!(response.body_bytes, bytes);
            assert_eq!(response.body_bytes, normal.response.body_bytes);
            assert_eq!(response.content_type, normal.response.content_type);
            assert_eq!(response.final_url, target);
            assert!(!owner.seed.budget().is_cancelled());
        } else {
            assert!(result.err().unwrap().contains("remaining byte budget"));
            assert!(owner.seed.budget().is_cancelled());
        }
        assert_eq!(
            owner.seed.budget().snapshot().unwrap().decoded_source_bytes,
            MAX_SOURCE_BYTES - remaining
        );
    }
}

#[test]
fn absent_or_foreign_blob_cannot_be_substituted_from_an_owned_lookup() {
    let owner = owner_with_remaining(3);
    let target = url::Url::parse("blob:https://foreign.test/unknown").unwrap();
    assert!(local_response(target.clone(), &ScriptPolicies::default(), &owner).is_err());
    let lookup = |_url: &str| None;
    let policies = ScriptPolicies {
        blob: Some(&lookup),
        ..Default::default()
    };
    assert!(local_response(target, &policies, &owner).is_err());
    assert_eq!(
        owner.seed.budget().snapshot().unwrap().decoded_source_bytes,
        MAX_SOURCE_BYTES - 3
    );
}

#[test]
fn bounded_decoder_streams_across_fixed_scratch_chunks_without_false_limit_errors() {
    let fixtures = [
        (vec![b'a'; 10_000], "text/javascript", "a".repeat(10_000)),
        (
            vec![0xe9; 4097],
            "text/javascript;charset=windows-1252",
            "é".repeat(4097),
        ),
        (vec![0xff; 1367], "text/javascript", "�".repeat(1367)),
    ];
    for (bytes, mime, expected) in fixtures {
        assert_eq!(
            decode_bounded(&bytes, mime, expected.len()).unwrap(),
            expected
        );
        assert!(decode_bounded(&bytes, mime, expected.len() - 1).is_err());
    }
    let mut utf16 = vec![0xff, 0xfe];
    for _ in 0..1025 {
        utf16.extend_from_slice(&[0x3d, 0xd8, 0x00, 0xde]);
    }
    let expected = "😀".repeat(1025);
    assert_eq!(
        decode_bounded(&utf16, "text/javascript", expected.len()).unwrap(),
        expected
    );
    assert!(decode_bounded(&utf16, "text/javascript", expected.len() - 1).is_err());
}

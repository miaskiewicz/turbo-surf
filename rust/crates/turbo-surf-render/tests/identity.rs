use serde_json::{json, Value};
use std::sync::Arc;
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::*;

async fn page(identity: Option<Arc<RenderIdentity>>, storage: BrowserStorage) -> PageSession {
    PageSession::open_with_document_response_and_options(
        "<script>globalThis.bootIdentity={ua:navigator.userAgent,platform:navigator.platform,cores:navigator.hardwareConcurrency,languages:Array.from(navigator.languages)}</script><iframe id=child srcdoc='<p>child</p>'></iframe>",
        "https://identity.test/main", "", "constructor-UA", 5000, "",
        ClientHints::default(), &[], storage, DocumentResponseMetadata::default(), None,
        PageSessionOptions { identity, ..Default::default() },
    ).await.unwrap()
}
async fn observed(page: &mut PageSession) -> Value {
    serde_json::from_str(
        &page
            .eval_expression("JSON.stringify(bootIdentity)")
            .await
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn independent_runtime_identities_are_installed_before_scripts_and_shared_by_child_realms() {
    let first = Arc::new(RenderIdentity::new(Some("Request/A Chrome/158.0.0.0"), Some(r#"{"userAgent":"Navigator/A Chrome/158.0.0.0","platform":"Win32","hardwareConcurrency":12,"languages":["fr-FR","fr"]}"#)).unwrap());
    let second = Arc::new(
        RenderIdentity::new(
            Some("Request/B Chrome/158.0.0.0"),
            Some(r#"{"platform":"Linux x86_64","hardwareConcurrency":4,"languages":["de-DE"]}"#),
        )
        .unwrap(),
    );
    let mut a = page(Some(first), BrowserStorage::default()).await;
    let mut b = page(Some(second), BrowserStorage::default()).await;
    let expected_a = json!({"ua":"Navigator/A Chrome/158.0.0.0","platform":"Win32","cores":12,"languages":["fr-FR","fr"]});
    let expected_b = json!({"ua":"Request/B Chrome/158.0.0.0","platform":"Linux x86_64","cores":4,"languages":["de-DE"]});
    assert_eq!(observed(&mut a).await, expected_a);
    assert_eq!(observed(&mut b).await, expected_b);
    assert_eq!(observed(&mut a).await, expected_a);
    assert_eq!(
        a.eval_expression("document.querySelector('#child').contentWindow.navigator.userAgent")
            .await
            .unwrap(),
        "Navigator/A Chrome/158.0.0.0"
    );
    assert_eq!(
        b.eval_expression("document.querySelector('#child').contentWindow.navigator.userAgent")
            .await
            .unwrap(),
        "Request/B Chrome/158.0.0.0"
    );
    a.close();
    b.close();
}

#[tokio::test(flavor = "current_thread")]
async fn context_locale_is_the_final_navigator_overlay_and_provenance_source() {
    let identity =
        Arc::new(RenderIdentity::new(None, Some(r#"{"languages":["fr-FR","fr"]}"#)).unwrap());
    let storage = BrowserStorage::default();
    assert_eq!(storage.identity_locale(), None);
    storage
        .configure_emulation(r#"{"locale":"de-DE"}"#)
        .unwrap();
    assert_eq!(storage.identity_locale().as_deref(), Some("de-DE"));
    let before = identity.provenance();
    let mut selected = page(Some(identity.clone()), storage.clone()).await;
    assert_eq!(observed(&mut selected).await["languages"], json!(["de-DE"]));
    assert_eq!(identity.provenance(), before);
    assert_eq!(
        identity.provenance_with_locale(storage.identity_locale().as_deref())["fieldSources"]
            ["languages"],
        "context-locale"
    );
    selected.close();
}

#[tokio::test(flavor = "current_thread")]
async fn failed_guest_evaluation_and_canceled_open_release_only_their_owned_identity() {
    let identity = Arc::new(RenderIdentity::new(Some("Owned/A Chrome/158.0.0.0"), None).unwrap());
    let weak = Arc::downgrade(&identity);
    let mut selected = page(Some(identity), BrowserStorage::default()).await;
    assert!(selected
        .eval("throw new Error('owned failure')")
        .await
        .is_err());
    assert_eq!(
        selected
            .eval_expression("navigator.userAgent")
            .await
            .unwrap(),
        "Owned/A Chrome/158.0.0.0"
    );
    selected.close();
    assert!(weak.upgrade().is_none());

    let identity = Arc::new(RenderIdentity::default());
    let weak = Arc::downgrade(&identity);
    let canceled = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let result = PageSession::open_with_document_response_and_auxiliary_services(
        "<script>while(true){}</script>",
        "https://identity.test/cancel",
        "",
        "",
        5000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            identity: Some(identity),
            ..Default::default()
        },
        "",
        None,
        AuxiliaryHostServices {
            initial_cancel: Some(canceled),
            ..Default::default()
        },
    )
    .await;
    if let Ok(selected) = result {
        assert!(selected.hydration_diagnostics().budget_exceeded);
        selected.close();
    }
    assert!(weak.upgrade().is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn async_eval_and_cookie_capture_options_use_the_same_frozen_identity() {
    let identity = Arc::new(RenderIdentity::new(Some("Options/A Chrome/158.0.0.0"), None).unwrap());
    let options = PageSessionOptions {
        identity: Some(identity),
        ..Default::default()
    };
    let result = eval_async_with_options(
        "<p>owner</p>",
        "https://identity.test/",
        "globalThis.__RESULT=navigator.userAgent",
        options.clone(),
    )
    .await
    .unwrap();
    assert_eq!(result, "Options/A Chrome/158.0.0.0");
    let (html, cookies) = render_capture_cookies_with_options(
        "<p id=result></p>",
        "https://identity.test/",
        "legacy-constructor-UA",
        "",
        "document.querySelector('#result').textContent=navigator.userAgent",
        5000,
        options,
    )
    .await
    .unwrap();
    assert!(html.contains("Options/A Chrome/158.0.0.0"));
    assert_eq!(cookies, "[]");
}

#[test]
fn explicit_runtime_identity_excludes_legacy_global_defaults_in_fresh_process() {
    const MARKER: &str = "TURBO_SURF_RUNTIME_IDENTITY_CHILD";
    const NAME: &str = "explicit_runtime_identity_excludes_legacy_global_defaults_in_fresh_process";
    if std::env::var_os(MARKER).is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env(MARKER, "1")
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "native identity child: {status}");
                return;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("native identity child did not finish");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        set_fingerprint(
            r#"{"platform":"LegacyPlatform","hardwareConcurrency":31,"userAgent":"Legacy/A"}"#,
        );
        let mut legacy = page(None, BrowserStorage::default()).await;
        let mut selected = page(
            Some(Arc::new(RenderIdentity::default())),
            BrowserStorage::default(),
        )
        .await;
        assert_eq!(observed(&mut legacy).await["platform"], "LegacyPlatform");
        assert_eq!(legacy.identity_provenance().unwrap(), None);
        let expected = turbo_surf_core::fingerprint::default_profile();
        assert_eq!(observed(&mut selected).await["ua"], expected.user_agent);
        assert_eq!(
            observed(&mut selected).await["platform"],
            expected.nav_platform
        );
        assert_eq!(
            eval_async(
                "<p>legacy</p>",
                "https://identity.test/",
                "globalThis.__RESULT=navigator.platform"
            )
            .await
            .unwrap(),
            "LegacyPlatform"
        );
        set_fingerprint(r#"{"platform":"NextLegacy"}"#);
        assert_eq!(observed(&mut legacy).await["platform"], "LegacyPlatform");
        assert_eq!(
            selected
                .eval_expression("navigator.platform")
                .await
                .unwrap(),
            expected.nav_platform
        );
        let mut next = page(None, BrowserStorage::default()).await;
        assert_eq!(observed(&mut next).await["platform"], "NextLegacy");
        legacy.close();
        selected.close();
        next.close();
    });
}

#[tokio::test(flavor = "current_thread")]
async fn literal_ua_data_overrides_keep_brands_receivers_and_high_entropy_method() {
    let requested = json!({
        "brands":[{"brand":"Requested","version":"158"}],"mobile":true,"platform":"Linux",
        "architecture":"x86","bitness":"32","model":"device","wow64":true,
        "platformVersion":"9.0.0","uaFullVersion":"158.1.2.3",
        "fullVersionList":[{"brand":"Requested","version":"158.1.2.3"}],"formFactors":["Mobile"]
    });
    let fingerprint = json!({"userAgentData":requested});
    let identity = Arc::new(RenderIdentity::new(None, Some(&fingerprint.to_string())).unwrap());
    let mut selected = page(Some(identity), BrowserStorage::default()).await;
    let low: Value = serde_json::from_str(
        &selected
            .eval_json_expression("navigator.userAgentData.toJSON()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        low,
        json!({"brands":requested["brands"],"mobile":true,"platform":"Linux"})
    );
    let high: Value = serde_json::from_str(&selected.eval_json_expression("navigator.userAgentData.getHighEntropyValues(['architecture','bitness','model','wow64','platformVersion','uaFullVersion','fullVersionList','formFactors','unknown'])").await.unwrap()).unwrap();
    assert_eq!(high, requested);
    assert_eq!(
        selected
            .eval_expression("Object.prototype.toString.call(navigator.userAgentData)")
            .await
            .unwrap(),
        "[object NavigatorUAData]"
    );
    assert_eq!(selected.eval_expression("(()=>{try{Reflect.get(NavigatorUAData.prototype,'platform',{});return false}catch(e){return e instanceof TypeError}})()").await.unwrap(), "true");
    selected.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_startup_identity_record_does_not_run_guest_getters_or_claim_pending_locale() {
    let identity = Arc::new(RenderIdentity::default());
    let weak = Arc::downgrade(&identity);
    let storage = BrowserStorage::default();
    storage
        .configure_emulation(r#"{"locale":"de-DE"}"#)
        .unwrap();
    let mut selected = page(Some(identity), storage.clone()).await;
    let before = selected.identity_provenance().unwrap().unwrap();
    assert_eq!(before["binding"], "runtime-first-bootstrap");
    assert_eq!(before["localeOverride"], "de-DE");
    selected.eval("Object.defineProperty(navigator,'userAgent',{get(){throw new Error('guest getter must not run')}})").await.unwrap();
    storage
        .configure_emulation(r#"{"locale":"fr-FR"}"#)
        .unwrap();
    assert_eq!(selected.identity_provenance().unwrap().unwrap(), before);
    assert_eq!(
        selected
            .eval_expression("navigator.language")
            .await
            .unwrap(),
        "de-DE"
    );
    selected.eval("const later=document.createElement('iframe');later.id='later';later.srcdoc='<p>later</p>';document.body.appendChild(later)").await.unwrap();
    assert_eq!(
        selected
            .eval_expression("document.querySelector('#later').contentWindow.navigator.language")
            .await
            .unwrap(),
        "fr-FR"
    );
    assert_eq!(selected.identity_provenance().unwrap().unwrap(), before);

    selected.close();
    assert!(weak.upgrade().is_none());
}

#[test]
fn equal_profile_contexts_never_share_cached_guest_globals_or_navigator_overrides() {
    let first = Arc::new(RenderIdentity::default());
    let second = Arc::new(RenderIdentity::default());
    assert_eq!(first, second);
    assert!(!Arc::ptr_eq(&first, &second));
    let a = PageSessionOptions {
        identity: Some(first),
        ..Default::default()
    };
    let b = PageSessionOptions {
        identity: Some(second),
        ..Default::default()
    };
    let html = "<p>same source</p>";
    assert_eq!(run_with_dom_and_options(html, "globalThis.cacheMarker='A';Object.defineProperty(navigator,'userAgent',{get(){return 'guest-A'}});'seeded'", a.clone()).unwrap(), "seeded");
    assert_eq!(
        run_with_dom_and_options(html, "cacheMarker+'|'+navigator.userAgent", a.clone()).unwrap(),
        "A|guest-A"
    );
    let expected = turbo_surf_core::fingerprint::default_profile().user_agent;
    assert_eq!(
        run_with_dom_and_options(
            html,
            "typeof cacheMarker+'|'+navigator.userAgent",
            b.clone()
        )
        .unwrap(),
        format!("undefined|{expected}")
    );
    assert_eq!(
        run_with_dom_and_options(html, "globalThis.cacheMarker='B';cacheMarker", b).unwrap(),
        "B"
    );
    assert_eq!(
        run_with_dom_and_options(html, "typeof cacheMarker+'|'+navigator.userAgent", a).unwrap(),
        format!("undefined|{expected}")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn async_probe_explicit_and_legacy_wrappers_return_actual_identity_reads_and_owned_cookies() {
    use turbo_surf_core::cookies::CookieJar;
    let url = "https://probe-wrapper.test/path/page";
    let mut original = CookieJar::new();
    original.set_from_response(
        url,
        &[
            "seed=one; Path=/path".into(),
            "secret=private-secret; HttpOnly; Path=/".into(),
        ],
        0.0,
    );
    let seed = original.storage_state();
    for (explicit, expected) in [(true, "Navigator/Explicit"), (false, "Legacy/Probe")] {
        let script = format!("if(navigator.userAgent==={expected:?})navigator.wrapperIdentityMatched;else navigator.wrapperIdentityWrong;document.cookie='owned=yes; Path=/path';navigator.userAgent;");
        let (report, cookies) = if explicit {
            let identity = Arc::new(
                RenderIdentity::new(
                    Some("Request/Explicit"),
                    Some(r#"{"userAgent":"Navigator/Explicit"}"#),
                )
                .unwrap(),
            );
            probe_page_async_with_options(
                "<body>explicit</body>",
                url,
                "constructor-UA",
                &seed,
                &script,
                5000,
                PageSessionOptions {
                    identity: Some(identity),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
        } else {
            probe_page_async("<body>legacy</body>", url, expected, &seed, &script, 5000)
                .await
                .unwrap()
        };
        assert!(report
            .accesses
            .iter()
            .any(|row| row.target == "navigator" && row.prop == "userAgent" && row.defined));
        assert!(report
            .shim_needed
            .contains(&"navigator.wrapperIdentityMatched".to_owned()));
        assert!(!report
            .accesses
            .iter()
            .any(|row| row.prop == "wrapperIdentityWrong"));
        assert!(!serde_json::to_string(&report)
            .unwrap()
            .contains("private-secret"));
        let output = CookieJar::from_storage_state(&cookies);
        let native = output.cookie_header(url, 0.0);
        assert!(native.contains("owned=yes"));
        assert!(native.contains("seed=one"));
        assert!(native.contains("secret=private-secret"));
        assert!(!output.document_cookie(url, 0.0).contains("secret="));
    }
    assert_eq!(original.storage_state(), seed);
    assert!(!original.cookie_header(url, 0.0).contains("owned="));
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_request_state_capture_and_eval_defaults_preserve_actual_native_values() {
    use turbo_surf_core::cookies::CookieJar;
    let url = "https://capture-wrapper.test/path/page";
    let mut seed = CookieJar::new();
    seed.set_from_response(
        url,
        &[
            "seed=one; Path=/path".into(),
            "secret=private-secret; HttpOnly; Path=/".into(),
        ],
        0.0,
    );
    let (html, cookies) = render_capture_cookies_with_request_state(
        "<body><p id=result></p></body>", url, "Legacy/Capture", &seed.storage_state(),
        "document.querySelector('#result').textContent=navigator.userAgent+'|'+document.cookie;document.cookie='owned=yes; Path=/path';",
        5000, ClientHints::default(),
    ).await.unwrap();
    assert!(html.contains("Legacy/Capture|seed=one"));
    assert!(!html.contains("private-secret"));
    let output = CookieJar::from_storage_state(&cookies);
    assert!(output.cookie_header(url, 0.0).contains("owned=yes"));
    assert!(output
        .cookie_header(url, 0.0)
        .contains("secret=private-secret"));
    assert!(!seed.cookie_header(url, 0.0).contains("owned="));
    let expected = turbo_surf_core::fingerprint::default_profile().user_agent;
    assert_eq!(
        eval_async(
            "<p>legacy evaluation</p>",
            url,
            "globalThis.__RESULT=navigator.userAgent"
        )
        .await
        .unwrap(),
        expected
    );
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_runtime_locale_overlay_still_uses_selected_native_preferences() {
    let storage = BrowserStorage::default();
    storage
        .configure_emulation(r#"{"locale":"de-DE"}"#)
        .unwrap();
    let mut legacy = page(None, storage).await;
    assert_eq!(observed(&mut legacy).await["languages"], json!(["de-DE"]));
    assert_eq!(
        legacy
            .eval_expression("Intl.DateTimeFormat().resolvedOptions().locale")
            .await
            .unwrap(),
        "de-DE"
    );
    assert_eq!(legacy.identity_provenance().unwrap(), None);
    legacy.close();
}

fn bounded_diagnostic(options: PageSessionOptions) -> ProbeContext {
    ProbeContext {
        html: "<body>owned diagnostic</body>".into(),
        url: "https://diagnostic-guard.test/path/page".into(),
        cookies: "[]".into(),
        ua: String::new(),
        program: "navigator.userAgent;".into(),
        client_hints: ClientHints::default(),
        response_headers: Vec::new(),
        storage: BrowserStorage::default(),
        response_metadata: DocumentResponseMetadata::default(),
        options,
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(10),
        event_log: None,
    }
}
fn invalid_timezone_options() -> (PageSessionOptions, std::sync::Weak<RenderIdentity>) {
    let identity = Arc::new(RenderIdentity::default());
    let weak = Arc::downgrade(&identity);
    (
        PageSessionOptions {
            identity: Some(identity),
            timezone: Some("Not/A_Real_Zone".into()),
            ..Default::default()
        },
        weak,
    )
}

#[tokio::test(flavor = "current_thread")]
async fn native_constructor_errors_release_identity_in_eval_capture_and_diagnostic_owners() {
    let (options, weak) = invalid_timezone_options();
    let error = eval_async_with_options(
        "<p>inert</p>",
        "https://error-wrapper.test/",
        "throw new Error('must not execute')",
        options,
    )
    .await
    .unwrap_err();
    assert!(error.to_ascii_lowercase().contains("timezone"), "{error}");
    assert!(weak.upgrade().is_none());
    let (options, weak) = invalid_timezone_options();
    let error = render_capture_cookies_with_options(
        "<p>inert</p>",
        "https://error-wrapper.test/",
        "",
        "[]",
        "throw new Error('must not execute')",
        5000,
        options,
    )
    .await
    .unwrap_err();
    assert!(error.to_ascii_lowercase().contains("timezone"), "{error}");
    assert!(weak.upgrade().is_none());
    let (options, weak) = invalid_timezone_options();
    let error = probe_globals_with_context(bounded_diagnostic(options))
        .await
        .unwrap_err();
    assert!(error.to_ascii_lowercase().contains("timezone"), "{error}");
    assert!(weak.upgrade().is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn expired_diagnostic_input_rejects_before_authored_entry_and_retires_owned_input() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let identity = Arc::new(RenderIdentity::default());
    let weak = Arc::downgrade(&identity);
    let entered = Arc::new(AtomicBool::new(false));
    let observed = entered.clone();
    let log = NetworkEventLog::default();
    log.set_observer(Some(Arc::new(move |_| {
        observed.store(true, Ordering::Release);
    })));
    let mut context = bounded_diagnostic(PageSessionOptions {
        identity: Some(identity),
        ..Default::default()
    });
    context.program = "console.log('unexpected diagnostic entry');".into();
    context.event_log = Some(log);
    context.deadline = std::time::Instant::now();
    let error = probe_globals_with_context(context).await.unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    assert!(!entered.load(Ordering::Acquire));
    assert!(weak.upgrade().is_none());
}

//! Protocol fixtures prove host orchestration, not real-browser acceptance.
use super::*;

#[cfg(unix)]
#[test]
fn provisioned_managed_solver_owns_a_fresh_profile_and_leaves_byo_absence_alone() {
    let url = "https://app.test/";
    let mut session = Session::default();
    assert!(managed_profile_solver(&session, url).unwrap().is_none());
    let fixture = fixture(&response(url), false);
    managed(&mut session, &fixture);
    assert!(managed_profile_solver(&session, url).unwrap().is_none());
    let command =
        managed_browser_command(session.sidecar.managed.lock().unwrap().as_ref().unwrap());
    session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
        command.clone(),
    )));
    session.ua = Some("owned-agent".into());
    session.fingerprint = r#"{"hardwareConcurrency":12}"#.into();
    let before = session.fingerprint.clone();
    let call = managed_profile_solver(&session, url).unwrap().unwrap();
    assert_eq!(call.context.user_agent, "owned-agent");
    assert_eq!(
        turbo_surf_core::challenge::ChallengeSolver::browser_command(&call.solver),
        Some(command.as_str())
    );
    assert_eq!(
        turbo_surf_core::challenge::ChallengeSolver::name(&call.solver),
        "browser"
    );
    assert_eq!(session.fingerprint, before);
    assert!(!fixture.request.exists());
    session.fingerprint = r#"{"userAgent":"conflict"}"#.into();
    assert!(managed_profile_solver(&session, url).is_err());
    assert!(!fixture.request.exists());
}

#[test]
fn managed_profile_uses_selected_fingerprint_and_actual_viewport_without_global_reads() {
    let mut session = Session {
        ua: Some("selected-wire".into()),
        fingerprint: r#"{"hardwareConcurrency":16,"deviceMemory":4,"screen":{"width":2560}}"#
            .into(),
        ..Default::default()
    };
    session.viewport.width = 900;
    session.viewport.height = 700;
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    let profile = request.profile.unwrap();
    assert_eq!(profile.user_agent, "selected-wire");
    assert_eq!(profile.requested.hardware_concurrency, Some(16));
    assert_eq!(profile.requested.device_memory, Some(4.0));
    assert_eq!(
        profile.viewport,
        Some(turbo_surf_core::browser_profile::Viewport {
            width: 900,
            height: 700
        })
    );
    assert_eq!(profile.requested.screen.unwrap().width, 2560);
    assert_eq!(request.headers.get("user-agent").unwrap(), "selected-wire");
    assert_eq!(request.user_agent.as_deref(), Some("selected-wire"));
    let sibling = Session::default();
    let other = sidecar_request(&sibling, &json!({}), "https://app.test/").unwrap();
    assert_ne!(
        other.profile.unwrap().requested.hardware_concurrency,
        Some(16)
    );
}

#[test]
fn profile_bridge_rejects_explicit_wire_fp_conflict_and_accepts_one_fp_ua_choice() {
    let mut session = Session {
        fingerprint: r#"{"userAgent":"fingerprint-agent"}"#.into(),
        ..Default::default()
    };
    assert!(sidecar_request(&session, &json!({}), "https://app.test/")
        .err()
        .unwrap()
        .contains("conflicts"));
    session.ua = Some("wire-agent".into());
    assert!(sidecar_request(&session, &json!({}), "https://app.test/")
        .err()
        .unwrap()
        .contains("conflicts"));
    session.ua = Some("fingerprint-agent".into());
    assert!(sidecar_request(&session, &json!({}), "https://app.test/").is_ok());
}

#[test]
fn current_header_lease_is_authoritative_and_expired_or_cleared_lease_is_not() {
    let mut session = Session {
        ua: Some("selected-agent".into()),
        ..Default::default()
    };
    session.sidecar.headers.insert(
        "https://app.test".into(),
        HeaderLease {
            headers: BTreeMap::from([
                ("user-agent".into(), "leased-agent".into()),
                ("accept-language".into(), "de-DE".into()),
            ]),
            expires_at: now_ms() + 60000.0,
        },
    );
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    let profile = request.profile.unwrap();
    assert_eq!(profile.user_agent, "leased-agent");
    assert_eq!(profile.accept_language, "de-DE");
    assert_eq!(profile.provenance["requestUA"], "native-request-headers");
    session
        .sidecar
        .headers
        .get_mut("https://app.test")
        .unwrap()
        .expires_at = 1.0;
    assert_eq!(
        sidecar_request(&session, &json!({}), "https://app.test/")
            .unwrap()
            .user_agent
            .as_deref(),
        Some("selected-agent")
    );
    session.sidecar.clear_headers();
    assert!(session.sidecar.headers.is_empty());
}

#[test]
fn context_locale_is_final_for_navigator_but_explicit_wire_language_stays_separate() {
    let mut session = Session {
        fingerprint: r#"{"languages":["de-DE"],"locale":"de-DE"}"#.into(),
        ..Default::default()
    };
    session
        .browsing_storage
        .configure_emulation(r#"{"locale":"fr-FR"}"#)
        .unwrap();
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    let profile = request.profile.unwrap();
    assert_eq!(profile.locale.as_deref(), Some("fr-FR"));
    assert_eq!(profile.requested.languages, Some(vec!["fr-FR".into()]));
    assert_eq!(
        profile.accept_language,
        session.profile_for("https://app.test/").accept_language
    );
    assert_eq!(
        profile.provenance["acceptLanguage"],
        "registry-wire-default"
    );
    session
        .headers
        .insert("accept-language".into(), "en-GB".into());
    assert_eq!(
        sidecar_request(&session, &json!({}), "https://app.test/")
            .unwrap()
            .profile
            .unwrap()
            .accept_language,
        "en-GB"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn malformed_selected_profile_fails_before_configured_protocol_process() {
    let url = "http://127.0.0.1:1/never-contact";
    let fixture = fixture(&response(url), false);
    let mut session = Session::default();
    seed(&mut session, url);
    managed(&mut session, &fixture);
    session.fingerprint = r#"{"hardwareConcurrency":0}"#.into();
    let before = session.jar.storage_state();
    assert!(mint(&mut session, &json!({"url":url})).await.is_err());
    assert!(!fixture.request.exists());
    assert!(session.requests.is_empty());
    assert_eq!(session.jar.storage_state(), before);
}
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use turbo_surf_core::cookies::Cookie;

fn cookie(name: &str) -> Cookie {
    Cookie {
        name: name.into(),
        value: "server-issued".into(),
        domain: "app.test".into(),
        host_only: true,
        path: "/".into(),
        secure: true,
        http_only: true,
        same_site: "strict".into(),
        expires_at: 4_102_444_800_125.0,
    }
}

#[test]
fn origin_is_scheme_host_and_port_scoped_and_refuses_credentials() {
    assert_eq!(
        origin("https://APP.test:443/path?q=1#f").unwrap(),
        "https://app.test"
    );
    assert_eq!(
        origin("http://127.0.0.1:8080/path").unwrap(),
        "http://127.0.0.1:8080"
    );
    for url in [
        "",
        "not a URL",
        "file:///tmp/x",
        "ftp://app.test/",
        "https://user@www.test/",
        "https://user:secret@app.test/",
        "https://",
    ] {
        assert!(origin(url).is_err(), "{url}");
    }
    assert!(now_ms().is_finite());
    assert!(now_ms() > 1_700_000_000_000.0);
}

#[test]
fn strict_number_and_boolean_args_cover_defaults_boundaries_and_wrong_types() {
    assert_eq!(bounded_u64(&json!({}), "count", 7, 1, 10).unwrap(), 7);
    for count in [1, 10] {
        assert_eq!(
            bounded_u64(&json!({"count":count}), "count", 7, 1, 10).unwrap(),
            count
        );
    }
    for count in [
        json!(0),
        json!(11),
        json!(-1),
        json!(1.5),
        json!("2"),
        json!(true),
        Value::Null,
        json!([]),
        json!({}),
    ] {
        assert!(bounded_u64(&json!({"count":count}), "count", 7, 1, 10).is_err());
    }
    assert!(boolean(&json!({}), "value", true).unwrap());
    assert!(!boolean(&json!({}), "value", false).unwrap());
    for value in [true, false] {
        assert_eq!(
            boolean(&json!({"value":value}), "value", true).unwrap(),
            value
        );
    }
    for value in [Value::Null, json!(0), json!("true"), json!([]), json!({})] {
        assert!(boolean(&json!({"value":value}), "value", false).is_err());
    }
}

#[test]
fn header_leases_are_exact_origin_scoped_and_expire_at_boundary() {
    let mut state = State::default();
    assert!(!state.configured());
    assert!(state.headers_for("invalid", 0.0).is_empty());
    assert!(state.headers_for("https://app.test/", 0.0).is_empty());
    let headers = BTreeMap::from([("accept-language".into(), "fr-FR".into())]);
    state.headers.insert(
        "https://app.test".into(),
        HeaderLease {
            headers: headers.clone(),
            expires_at: 2000.125,
        },
    );
    assert_eq!(state.headers_for("https://app.test/path", 2000.0), headers);
    for url in [
        "https://sub.app.test/",
        "http://app.test/",
        "https://app.test:444/",
        "https://other.test/",
    ] {
        assert!(state.headers_for(url, 0.0).is_empty());
    }
    assert!(state.headers_for("https://app.test/", 2000.125).is_empty());
    assert!(state.headers_for("https://app.test/", 2001.0).is_empty());
    state
        .headers
        .get_mut("https://app.test")
        .unwrap()
        .expires_at = f64::INFINITY;
    assert_eq!(state.headers_for("https://app.test/", now_ms()), headers);
}

#[test]
fn request_cookie_projection_keeps_scope_flags_and_exact_expiry() {
    let mut session = Session::default();
    let mut values = [
        cookie("strict"),
        cookie("lax"),
        cookie("none"),
        cookie("fallback"),
        cookie("session"),
        cookie("other"),
        cookie("expired"),
    ];
    values[1].same_site = "lax".into();
    values[2].same_site = "none".into();
    values[3].same_site = "unknown".into();
    values[4].expires_at = f64::INFINITY;
    values[5].domain = "other.test".into();
    values[6].expires_at = 1.0;
    // import validates supported values; fallback exercises the projection's
    // conservative default through the jar's documented storage-state seam.
    let records: Vec<_> = values
        .iter()
        .map(|c| {
            json!({"name":c.name,"value":c.value,"domain":c.domain,"host_only":c.host_only,
        "path":c.path,"secure":c.secure,"http_only":c.http_only,"same_site":c.same_site,
        "expires_at":c.expires_at.is_finite().then_some(c.expires_at)})
        })
        .collect();
    session.jar = turbo_surf_core::cookies::CookieJar::from_storage_state(
        &serde_json::to_string(&records).unwrap(),
    );
    let projected = request_cookies(&session, "https://app.test/", 1000.0);
    assert_eq!(projected.len(), 5);
    for value in &projected {
        assert_eq!(value.domain, "app.test");
        assert_eq!(value.path, "/");
        assert!(value.secure);
        assert!(value.http_only);
        assert!(value.host_only);
    }
    let strict = projected.iter().find(|c| c.name == "strict").unwrap();
    assert_eq!(strict.expires, 4_102_444_800.125);
    assert_eq!(strict.same_site, "Strict");
    assert_eq!(
        projected
            .iter()
            .find(|c| c.name == "none")
            .unwrap()
            .same_site,
        "None"
    );
    assert_eq!(
        projected
            .iter()
            .find(|c| c.name == "lax")
            .unwrap()
            .same_site,
        "Lax"
    );
    assert_eq!(
        projected
            .iter()
            .find(|c| c.name == "fallback")
            .unwrap()
            .same_site,
        "Lax"
    );
    assert_eq!(
        projected
            .iter()
            .find(|c| c.name == "session")
            .unwrap()
            .expires,
        -1.0
    );
    assert!(request_cookies(&session, "http://app.test/", 1000.0).is_empty());
}

#[test]
fn sidecar_request_uses_current_session_identity_and_finite_known_args() {
    let mut session = Session {
        ua: Some("Current-session-agent".into()),
        headers: BTreeMap::from([
            ("accept".into(), "text/html".into()),
            ("accept-language".into(), "fr-FR".into()),
            ("authorization".into(), "never-forward".into()),
            ("x-private".into(), "never-forward".into()),
        ]),
        ..Default::default()
    };
    assert!(sidecar_request(&session, &json!({}), "https://app.test/")
        .err()
        .unwrap()
        .contains("custom session headers"));
    session.headers.remove("authorization");
    session.headers.remove("x-private");
    let request = sidecar_request(
        &session,
        &json!({"vendor":"unknown","timeoutMs":120000,"waitMs":10000}),
        "https://app.test/path",
    )
    .unwrap();
    assert_eq!(request.user_agent.as_deref(), Some("Current-session-agent"));
    assert_eq!(request.vendor.as_deref(), Some("unknown"));
    assert_eq!(request.timeout_ms, 120000);
    assert_eq!(request.wait_ms, 10000);
    assert_eq!(request.headers.get("accept").unwrap(), "text/html");
    assert_eq!(request.headers.get("accept-language").unwrap(), "fr-FR");
    assert_eq!(
        request.headers.get("user-agent").unwrap(),
        "Current-session-agent"
    );
    assert!(!request.headers.contains_key("authorization"));
    assert!(!request.headers.contains_key("x-private"));
    session.ua = None;
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    assert_eq!(
        request.user_agent.as_deref(),
        Some(session.profile_for("https://app.test/").user_agent.as_str())
    );
    assert_eq!(request.timeout_ms, 30000);
    assert_eq!(request.wait_ms, 500);
    assert!(request.vendor.is_none());
    for args in [
        json!({"timeoutMs":0}),
        json!({"timeoutMs":120001}),
        json!({"timeoutMs":"1"}),
        json!({"waitMs":10001}),
        json!({"waitMs":-1}),
        json!({"vendor":true}),
        json!({"vendor":"bad\nvalue"}),
    ] {
        assert!(
            sidecar_request(&session, &args, "https://app.test/").is_err(),
            "{args}"
        );
    }
    assert!(sidecar_request(&session, &json!({}), "file:///tmp/x").is_err());
}

#[test]
fn earned_cookie_check_covers_every_identity_field_and_expiry() {
    let before = vec![cookie("session")];
    assert!(earned_names(&before, &before, 1000.0).is_empty());
    assert!(earned_names(&before, &[], 1000.0).is_empty());
    let changes: &[fn(&mut Cookie)] = &[
        |c| c.name = "other".into(),
        |c| c.domain = "other.test".into(),
        |c| c.path = "/nested".into(),
        |c| c.value = "new".into(),
        |c| c.expires_at += 1.0,
        |c| c.secure = false,
        |c| c.http_only = false,
        |c| c.host_only = false,
        |c| c.same_site = "lax".into(),
    ];
    for change in changes {
        let mut value = before[0].clone();
        change(&mut value);
        assert_eq!(
            earned_names(&before, &[value.clone()], 1000.0),
            vec![value.name]
        );
    }
    let mut expired = cookie("expired");
    expired.expires_at = 1000.0;
    assert!(earned_names(&[], &[expired], 1000.0).is_empty());
    let mut expired = cookie("past");
    expired.expires_at = 999.0;
    assert!(earned_names(&[], &[expired], 1000.0).is_empty());
    let mut session = cookie("new-session");
    session.expires_at = f64::INFINITY;
    assert_eq!(earned_names(&[], &[session], 1000.0), vec!["new-session"]);
}

#[test]
fn host_policy_and_offline_reject_provision_before_task_or_process_work() {
    let mut session = Session::default();
    host_admission(&session).unwrap();
    session.client_hints.set_offline(true);
    assert!(host_admission(&session).unwrap_err().contains("offline"));
    assert!(provision(&mut session, &json!({}), None)
        .unwrap_err()
        .contains("offline"));
    session.client_hints.set_offline(false);
    session
        .client_hints
        .network_conditions()
        .access()
        .configure(Some(&["app.test".into()]), None)
        .unwrap();
    assert!(host_admission(&session)
        .unwrap_err()
        .contains("host network policy"));
    assert!(provision(&mut session, &json!({}), None)
        .unwrap_err()
        .contains("host network policy"));
    assert!(!session.sidecar.configured());
}

#[test]
fn provision_args_fail_before_task_spawn_and_cache_root_uses_current_environment() {
    let mut session = Session::default();
    for args in [
        json!({"channel":2}),
        json!({"channel":"nightly"}),
        json!({"forceRefresh":"true"}),
        json!({"headless":0}),
        json!({"timeoutMs":0}),
        json!({"timeoutMs":900001}),
        json!({"timeoutMs":"1"}),
    ] {
        assert!(provision(&mut session, &args, None).is_err(), "{args}");
    }
    // No Tokio runtime means a valid request cannot start a download here.
    for ttl in [None, Some(0), Some(1000), Some(u64::MAX)] {
        assert!(provision(&mut session, &json!({}), ttl).is_err());
    }
    if let Some(value) = std::env::var_os("TURBO_SURF_BROWSER_CACHE") {
        assert_eq!(cache_root().unwrap(), PathBuf::from(value));
    }
    #[cfg(not(target_os = "windows"))]
    if std::env::var_os("TURBO_SURF_BROWSER_CACHE").is_none() {
        let parent = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|value| PathBuf::from(value).join(".cache")));
        match parent {
            Some(parent) => assert_eq!(
                cache_root().unwrap(),
                parent.join("turbo-surf/browser-sidecar")
            ),
            None => assert!(cache_root().is_err()),
        }
    }
    assert!(!session.sidecar.configured());
}

#[test]
fn schemas_require_provision_task_and_keep_existing_tools() {
    let mut tools = vec![json!({"name":"existing"})];
    schemas(&mut tools);
    assert_eq!(tools.len(), 4);
    assert_eq!(tools[0]["name"], "existing");
    let install = &tools[1];
    assert_eq!(install["name"], "provision_browser_sidecar");
    assert_eq!(install["execution"]["taskSupport"], "required");
    assert_eq!(
        install["inputSchema"]["properties"]["timeoutMs"]["maximum"],
        900000
    );
    let inspect = &tools[2];
    assert_eq!(inspect["name"], "inspect_browser_sidecar");
    assert!(inspect.get("execution").is_none());
    assert_eq!(inspect["inputSchema"]["properties"], json!({}));
    let mint = &tools[3];
    assert_eq!(mint["name"], "mint_cookie");
    assert!(mint.get("execution").is_none());
    assert_eq!(
        mint["inputSchema"]["properties"]["waitMs"]["maximum"],
        10000
    );
}

#[test]
fn native_request_headers_honor_origin_and_revert_after_lease_expiry() {
    let mut session = Session {
        ua: Some("native-agent".into()),
        ..Default::default()
    };
    session.headers.insert("accept".into(), "text/html".into());
    session.sidecar.headers.insert(
        "https://app.test".into(),
        HeaderLease {
            headers: BTreeMap::from([
                ("user-agent".into(), "real-browser-agent".into()),
                ("accept-language".into(), "fr-FR".into()),
            ]),
            expires_at: now_ms() + 60000.0,
        },
    );
    let own = session.request_headers_for("https://app.test/path");
    assert_eq!(own.get("user-agent").unwrap(), "real-browser-agent");
    assert_eq!(own.get("accept").unwrap(), "text/html");
    let foreign = session.request_headers_for("https://other.test/");
    assert_eq!(foreign.get("user-agent").unwrap(), "native-agent");
    assert!(!foreign.contains_key("accept-language"));
    session
        .sidecar
        .headers
        .get_mut("https://app.test")
        .unwrap()
        .expires_at = 1.0;
    let expired = session.request_headers_for("https://app.test/");
    assert_eq!(expired.get("user-agent").unwrap(), "native-agent");
    assert!(!expired.contains_key("accept-language"));
}

#[test]
fn inspect_reports_not_provisioned_without_touching_network_or_cache() {
    let session = Session::default();
    let result = inspect(&session, &json!({})).unwrap();
    assert_eq!(result["provisioned"], false);
    assert_eq!(result["hardening"]["driver"], "patchright");
    assert_eq!(result["hardening"]["certifiedProfileParity"], false);
    assert_eq!(result["hardening"]["manualInjections"], false);
    assert_eq!(
        result["hardening"]["nativeMajor"],
        turbo_surf_core::browser::DEFAULT_MAJOR
    );
    assert!(result.get("version").is_none());
    assert!(result.get("path").is_none());
    for args in [
        json!([]),
        json!({"target": "root"}),
        json!({"frame": 1}),
        json!({"ref": "ref_1"}),
        json!({"document_generation": 1}),
    ] {
        assert!(inspect(&session, &args).is_err(), "{args}");
    }
    assert!(!session.sidecar.configured());
}

#[cfg(unix)]
#[test]
fn inspect_reports_installed_version_and_headless_when_provisioned() {
    let fixture = fixture(&serde_json::Value::Null, false);
    let mut session = Session::default();
    managed(&mut session, &fixture);
    let result = inspect(&session, &json!({})).unwrap();
    assert_eq!(result["provisioned"], true);
    assert_eq!(result["version"], "159.0.8154.112");
    assert_eq!(result["cached"], true);
    assert_eq!(result["headless"], true);
    assert_eq!(
        result["provenance"],
        "UNIT PROTOCOL FIXTURE; NO REAL BROWSER CLAIM"
    );
    assert_eq!(result["archiveSha256"].as_str().unwrap().len(), 64);
    assert_eq!(result["hardening"]["driver"], "patchright");
    assert_eq!(result["hardening"]["certifiedProfileParity"], false);
    let injections = result["hardening"]["manualInjections"].as_array().unwrap();
    assert!(!injections.is_empty());
    assert!(injections
        .iter()
        .any(|entry| entry.as_str() == Some("navigator.webdriver=undefined")));
}

#[cfg(unix)]
#[test]
fn inspect_surfaces_certified_profile_parity_from_the_managed_record() {
    let fixture = fixture(&serde_json::Value::Null, false);
    let mut session = Session::default();
    managed(&mut session, &fixture);
    // Flip parity on the stored registration directly (what a real startup
    // health check whose majorMatch is true commits into Managed).
    if let Some(entry) = session.sidecar.managed.lock().unwrap().as_mut() {
        entry.certified_parity = true;
    }
    let result = inspect(&session, &json!({})).unwrap();
    assert_eq!(result["provisioned"], true);
    assert_eq!(result["hardening"]["certifiedProfileParity"], true);
}

#[tokio::test]
async fn mint_bad_args_unconfigured_and_poisoned_registration_never_run_process() {
    let mut session = Session {
        url: "https://app.test/".into(),
        ..Default::default()
    };
    for args in [
        json!({"url":1}),
        json!({"url":"file:///tmp/x"}),
        json!({"timeoutMs":0}),
        json!({"waitMs":10001}),
    ] {
        assert!(mint(&mut session, &args).await.is_err());
    }
    assert!(mint(&mut session, &json!({}))
        .await
        .unwrap_err()
        .contains("not provisioned"));
    let shared = session.sidecar.managed.clone();
    let _ = std::panic::catch_unwind(move || {
        let _guard = shared.lock().unwrap();
        panic!("intentional registration poison fixture")
    });
    assert!(!session.sidecar.configured());
    assert!(mint(&mut session, &json!({}))
        .await
        .unwrap_err()
        .contains("registration lock"));
    assert!(session.requests.is_empty());
}

#[cfg(unix)]
struct Fixture {
    root: PathBuf,
    script: PathBuf,
    request: PathBuf,
    pid: PathBuf,
}

#[cfg(unix)]
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
fn response(url: &str) -> Value {
    let host = url::Url::parse(url).unwrap().host_str().unwrap().to_owned();
    json!({"version":1,"status":200,"finalUrl":url,"cookies":[{"name":"earned","value":"server-issued","domain":host,"path":"/","expires":4_102_444_800.125,
        "secure":true,"httpOnly":true,"sameSite":"Strict","hostOnly":true}],"headers":{"accept-language":"fr-FR"},
        "identity":{"browserVersion":"159.0.8154.112","browserMajor":159,"requestedUserAgent":"Chrome/158","actualUserAgent":"Chrome/159","nativeMajor":158,"profileMatch":false},
        "evidence":{"navigation":true,"challengePresent":false,"cookieCount":1}})
}

#[cfg(unix)]
fn fixture(value: &Value, delay: bool) -> Fixture {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "surf-sidecar-glue-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("protocol-fixture.py");
    let request = root.join("request.json");
    let pid = root.join("pid");
    let value = serde_json::to_string(value).unwrap();
    let source=format!("import json, sys, os, time\nrequest = json.load(sys.stdin)\nopen({}, 'w').write(json.dumps(request))\nopen({}, 'w').write(str(os.getpid()))\n{}\nresponse = json.loads({})\nif 'cookies' in response and 'evidence' in response:\n    present = set((c['name'], c['domain'], c['path']) for c in response['cookies'])\n    response['cookies'].extend(c for c in request.get('cookies', []) if (c['name'], c['domain'], c['path']) not in present)\n    response['evidence']['cookieCount'] = len(response['cookies'])\nprint(json.dumps(response))\n",
        serde_json::to_string(&request.to_string_lossy()).unwrap(),serde_json::to_string(&pid.to_string_lossy()).unwrap(),
        if delay {"time.sleep(30)"} else {"pass"},serde_json::to_string(&value).unwrap());
    std::fs::write(&script, source).unwrap();
    Fixture {
        root,
        script,
        request,
        pid,
    }
}

#[cfg(unix)]
fn managed(session: &mut Session, fixture: &Fixture) {
    *session.sidecar.managed.lock().unwrap() = Some(Managed {
        browser: InstalledBrowser {
            version: "159.0.8154.112".into(),
            path: fixture.root.join("unused-browser"),
            archive_sha256: "a".repeat(64),
            cached: true,
            provenance: "UNIT PROTOCOL FIXTURE; NO REAL BROWSER CLAIM".into(),
            platform: "fixture".into(),
        },
        node: PathBuf::from("python3"),
        script: fixture.script.clone(),
        headless: true,
        certified_parity: false,
    });
}

#[cfg(unix)]
async fn server(
    status: &str,
    headers: &str,
    body: &str,
) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let response=format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",body.len());
    let task = tokio::spawn(async move {
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut request = Vec::new();
        loop {
            let mut chunk = [0; 4096];
            let n = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut chunk))
                .await
                .unwrap()
                .unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..n]);
            assert!(request.len() < 32768);
            if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                break;
            }
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    });
    (format!("http://{address}/page"), task)
}

#[cfg(unix)]
fn seed(session: &mut Session, url: &str) {
    session.load(
        "https://old.test/kept",
        "<main>Old page remains until replay succeeds.</main>",
    );
    session
        .jar
        .set_from_response(url, &["kept=old; Path=/; HttpOnly".into()], now_ms());
}

#[cfg(unix)]
#[tokio::test]
async fn successful_mint_replays_exact_cookie_and_commits_only_current_session() {
    let (url, seen) = server(
        "200 OK",
        "X-Replay: accepted\r\n",
        "<title>Replayed</title><main>Server supplied real content.</main>",
    )
    .await;
    let fixture = fixture(&response(&url), false);
    let mut session = Session::default();
    seed(&mut session, &url);
    managed(&mut session, &fixture);
    assert!(session.sidecar.configured());
    let sibling = Session::default();
    let result = mint(
        &mut session,
        &json!({"url":url,"waitMs":0,"timeoutMs":3000,"vendor":"unknown"}),
    )
    .await
    .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["via"], "browser");
    assert_eq!(result["earnedCookies"], json!(["earned"]));
    assert_eq!(result["expires_at"], 4_102_444_800_125.0);
    assert_eq!(result["identity"]["profileMatch"], false);
    let request = seen.await.unwrap().to_ascii_lowercase();
    assert!(request.contains("earned=server-issued"), "{request}");
    assert!(request.contains("kept=old"));
    assert!(request.contains("accept-language: fr-fr"));
    assert_eq!(session.url, url);
    assert_eq!(session.response_metadata.status, 200);
    assert!(session
        .response_headers
        .iter()
        .any(|(key, value)| key.eq_ignore_ascii_case("x-replay") && value == "accepted"));
    assert!(crate::serialize_doc(session.tree().unwrap()).contains("Server supplied real content"));
    let earned = session
        .jar
        .all()
        .into_iter()
        .find(|cookie| cookie.name == "earned")
        .unwrap();
    assert_eq!(earned.expires_at, 4_102_444_800_125.0);
    assert!(earned.secure && earned.http_only && earned.host_only);
    assert_eq!(earned.same_site, "strict");
    assert_eq!(
        session
            .sidecar
            .headers_for(&url, now_ms())
            .get("accept-language")
            .unwrap(),
        "fr-FR"
    );
    assert!(session
        .sidecar
        .headers_for("https://other.test/", now_ms())
        .is_empty());
    assert!(session
        .sidecar
        .headers_for(&url, 4_102_444_800_125.0)
        .is_empty());
    assert!(sibling.jar.all().is_empty());
    assert!(sibling.sidecar.headers_for(&url, now_ms()).is_empty());
    assert!(!sibling.sidecar.configured());
    let sent: Value = serde_json::from_slice(&std::fs::read(&fixture.request).unwrap()).unwrap();
    assert_eq!(sent["cookies"][0]["name"], "kept");
    assert!(sent["headers"].get("x-kept").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn blocked_native_replay_leaves_cookies_headers_and_page_atomic() {
    let (url, seen) = server(
        "403 Forbidden",
        "Set-Cookie: rejected=must-not-commit; Path=/\r\n",
        "<main>Access denied</main>",
    )
    .await;
    let fixture = fixture(&response(&url), false);
    let mut session = Session::default();
    seed(&mut session, &url);
    managed(&mut session, &fixture);
    session
        .sidecar
        .managed
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .headless = false;
    session.sidecar.headers.insert(
        origin(&url).unwrap(),
        HeaderLease {
            headers: BTreeMap::from([("accept-language".into(), "en-US".into())]),
            expires_at: now_ms() + 60000.0,
        },
    );
    let before = session.jar.storage_state();
    let old_url = session.url.clone();
    let old_headers = session.headers.clone();
    let result = mint(
        &mut session,
        &json!({"url":url,"timeoutMs":3000,"waitMs":0}),
    )
    .await
    .unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["replay"]["status"], 403);
    assert!(seen.await.unwrap().contains("earned=server-issued"));
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old_url);
    assert_eq!(session.headers, old_headers);
    assert_eq!(
        session
            .sidecar
            .headers_for(&url, now_ms())
            .get("accept-language")
            .unwrap(),
        "en-US"
    );
    assert!(crate::serialize_doc(session.tree().unwrap()).contains("Old page remains"));
}

#[cfg(unix)]
#[tokio::test]
async fn missing_unchanged_and_expired_credentials_do_not_replay_or_commit() {
    for mode in ["missing", "unchanged", "expired"] {
        let url = "http://127.0.0.1:1/never-contact";
        let mut value = response(url);
        let mut session = Session::default();
        seed(&mut session, url);
        match mode {
            "missing" => {
                value["cookies"] = json!([]);
                value["evidence"]["cookieCount"] = json!(0);
            }
            "unchanged" => {
                value["cookies"] =
                    serde_json::to_value(request_cookies(&session, url, now_ms())).unwrap();
                value["evidence"]["cookieCount"] = json!(1);
            }
            _ => value["cookies"][0]["expires"] = json!(1.0),
        }
        let fixture = fixture(&value, false);
        managed(&mut session, &fixture);
        let before = session.jar.storage_state();
        let old = session.url.clone();
        let result = mint(
            &mut session,
            &json!({"url":url,"timeoutMs":3000,"waitMs":0}),
        )
        .await
        .unwrap();
        assert_eq!(result["ok"], false, "{mode}: {result}");
        assert!(session.requests.is_empty(), "{mode}");
        assert_eq!(session.jar.storage_state(), before);
        assert_eq!(session.url, old);
        assert!(session.sidecar.headers_for(url, now_ms()).is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn malformed_or_invalid_sidecar_response_never_replays_or_mutates_state() {
    let url = "http://127.0.0.1:1/never-contact";
    for mode in [
        "empty",
        "foreign-cookie",
        "bad-header",
        "cross-origin",
        "bad-evidence",
    ] {
        let mut value = response(url);
        match mode {
            "empty" => value = json!({}),
            "foreign-cookie" => value["cookies"][0]["domain"] = json!("other.test"),
            "bad-header" => value["headers"] = json!({"cookie":"not-allowed"}),
            "cross-origin" => value["finalUrl"] = json!("http://127.0.0.1:2/other"),
            _ => value["evidence"]["navigation"] = json!(false),
        }
        let fixture = fixture(&value, false);
        let mut session = Session::default();
        seed(&mut session, url);
        managed(&mut session, &fixture);
        let before = session.jar.storage_state();
        let old = session.url.clone();
        assert!(
            mint(
                &mut session,
                &json!({"url":url,"timeoutMs":3000,"waitMs":0})
            )
            .await
            .is_err(),
            "{mode}"
        );
        assert_eq!(session.jar.storage_state(), before);
        assert_eq!(session.url, old);
        assert!(session.requests.is_empty());
        assert!(session.sidecar.headers_for(url, now_ms()).is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn transport_failure_during_replay_keeps_session_unchanged() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/missing", listener.local_addr().unwrap());
    drop(listener);
    let fixture = fixture(&response(&url), false);
    let mut session = Session::default();
    seed(&mut session, &url);
    managed(&mut session, &fixture);
    let before = session.jar.storage_state();
    let old = session.url.clone();
    assert!(mint(
        &mut session,
        &json!({"url":url,"timeoutMs":3000,"waitMs":0})
    )
    .await
    .is_err());
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old);
    assert!(session.sidecar.headers_for(&url, now_ms()).is_empty());
    assert_eq!(session.requests, vec![url]);
}

#[cfg(unix)]
#[tokio::test]
async fn missing_runtime_process_is_a_failure_without_session_mutation() {
    let url = "http://127.0.0.1:1/never-contact";
    let fixture = fixture(&response(url), false);
    let mut session = Session::default();
    seed(&mut session, url);
    managed(&mut session, &fixture);
    session
        .sidecar
        .managed
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .node = fixture.root.join("missing-python");
    let before = session.jar.storage_state();
    let old = session.url.clone();
    assert!(mint(&mut session, &json!({"url":url})).await.is_err());
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old);
    assert!(!fixture.request.exists());
    assert!(session.requests.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn session_cookie_mint_uses_session_lifetime_and_url_defaults_to_current_page() {
    let (url, seen) = server(
        "200 OK",
        "",
        "<main>Session grant accepted by native server.</main>",
    )
    .await;
    let mut value = response(&url);
    value["cookies"][0]["expires"] = json!(-1.0);
    let fixture = fixture(&value, false);
    let mut session = Session {
        url: url.clone(),
        ..Default::default()
    };
    managed(&mut session, &fixture);
    let result = mint(&mut session, &json!({"timeoutMs":3000,"waitMs":0}))
        .await
        .unwrap();
    assert_eq!(result["ok"], true);
    assert!(result["expires_at"].is_null());
    assert!(seen.await.unwrap().contains("earned=server-issued"));
    assert!(session
        .jar
        .all()
        .iter()
        .find(|cookie| cookie.name == "earned")
        .unwrap()
        .expires_at
        .is_infinite());
    assert_eq!(
        session
            .sidecar
            .headers_for(&url, now_ms())
            .get("accept-language")
            .unwrap(),
        "fr-FR"
    );
    assert!(session
        .sidecar
        .headers
        .get(&origin(&url).unwrap())
        .unwrap()
        .expires_at
        .is_infinite());
}

#[cfg(unix)]
#[tokio::test]
async fn cross_origin_native_redirect_is_rejected_before_contacting_destination() {
    let (destination, mut second) = server(
        "200 OK",
        "",
        "<main>Must never receive replay credentials.</main>",
    )
    .await;
    let (url, first) = server("302 Found", &format!("Location: {destination}\r\n"), "").await;
    let fixture = fixture(&response(&url), false);
    let mut session = Session::default();
    seed(&mut session, &url);
    managed(&mut session, &fixture);
    let before = session.jar.storage_state();
    let old = session.url.clone();
    assert!(mint(
        &mut session,
        &json!({"url":url,"timeoutMs":3000,"waitMs":0})
    )
    .await
    .is_err());
    first.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut second)
            .await
            .is_err(),
        "another origin received replay credentials"
    );
    second.abort();
    let _ = second.await;
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old);
    assert!(session.sidecar.headers_for(&url, now_ms()).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn same_origin_redirect_replays_and_commits_native_cookie_side_effects_once() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("http://{address}/start");
    let final_url = format!("http://{address}/final");
    let seen = tokio::spawn(async move {
        let mut out = Vec::new();
        for index in 0..2 {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0; 4096];
                let n = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut chunk))
                    .await
                    .unwrap()
                    .unwrap();
                assert!(n > 0);
                request.extend_from_slice(&chunk[..n]);
                assert!(request.len() < 32768);
                if request.windows(4).any(|b| b == b"\r\n\r\n") {
                    break;
                }
            }
            out.push(String::from_utf8(request).unwrap());
            let response = if index == 0 {
                "HTTP/1.1 302 Found\r\nLocation: /final\r\nSet-Cookie: redirect-native=admitted; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
            } else {
                let body = "<main>Final same origin page.</main>";
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len())
            };
            socket.write_all(response.as_bytes()).await.unwrap();
        }
        out
    });
    let fixture = fixture(&response(&url), false);
    let mut session = Session::default();
    seed(&mut session, &url);
    managed(&mut session, &fixture);
    let result = mint(
        &mut session,
        &json!({"url":url,"timeoutMs":3000,"waitMs":0}),
    )
    .await
    .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["replay"]["url"], final_url);
    assert_eq!(session.url, final_url);
    let requests = seen.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("GET /start "));
    assert!(requests[1].starts_with("GET /final "));
    assert!(requests[1].contains("redirect-native=admitted"));
    assert!(session
        .jar
        .all()
        .iter()
        .any(|cookie| cookie.name == "redirect-native" && cookie.value == "admitted"));
}

#[cfg(unix)]
async fn wait_file(path: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
fn alive(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .arg("-0")
        .arg(pid)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[cfg(unix)]
async fn wait_dead(pid: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while alive(pid) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_mint_kills_protocol_child_and_preserves_state() {
    let url = "http://127.0.0.1:1/never-contact";
    let fixture = fixture(&response(url), true);
    let mut session = Session::default();
    seed(&mut session, url);
    managed(&mut session, &fixture);
    let before = session.jar.storage_state();
    let old = session.url.clone();
    let args = json!({"url":url,"timeoutMs":5000,"waitMs":0});
    let mut work = Box::pin(mint(&mut session, &args));
    tokio::select! {result=&mut work=>panic!("fixture must stay active: {result:?}"),_ = wait_file(&fixture.pid)=>{}}
    let pid = std::fs::read_to_string(&fixture.pid).unwrap();
    assert!(alive(&pid));
    drop(work);
    wait_dead(&pid).await;
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old);
    assert!(session.requests.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn mint_deadline_kills_protocol_child_and_does_not_commit() {
    let url = "http://127.0.0.1:1/never-contact";
    let fixture = fixture(&response(url), true);
    let mut session = Session::default();
    seed(&mut session, url);
    managed(&mut session, &fixture);
    let before = session.jar.storage_state();
    let old = session.url.clone();
    let error = mint(&mut session, &json!({"url":url,"timeoutMs":500,"waitMs":0}))
        .await
        .unwrap_err();
    assert!(error.contains("deadline"), "{error}");
    let pid = std::fs::read_to_string(&fixture.pid).unwrap();
    wait_dead(&pid).await;
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.url, old);
    assert!(session.requests.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn offline_and_domain_restriction_prevent_even_configured_process_spawn() {
    let url = "http://127.0.0.1:1/never-contact";
    let fixture = fixture(&response(url), false);
    let mut session = Session::default();
    seed(&mut session, url);
    managed(&mut session, &fixture);
    session.client_hints.set_offline(true);
    assert!(mint(&mut session, &json!({"url":url}))
        .await
        .unwrap_err()
        .contains("offline"));
    session.client_hints.set_offline(false);
    session
        .client_hints
        .network_conditions()
        .access()
        .configure(Some(&["127.0.0.1".into()]), None)
        .unwrap();
    assert!(mint(&mut session, &json!({"url":url}))
        .await
        .unwrap_err()
        .contains("host network policy"));
    assert!(!fixture.request.exists());
    assert!(session.requests.is_empty());
}

#[tokio::test]
async fn returned_unix_command_preserves_spaces_quotes_and_shell_text() {
    let argv = vec![
        "python3".to_string(),
        "-c".into(),
        "import json,sys; print(json.dumps(sys.argv[1:]))".into(),
        "Google Chrome for Testing.app/Chrome".into(),
        "a'b".into(),
        "$(echo must-stay-text)".into(),
        "`echo literal`".into(),
        "x;y".into(),
    ];
    let output = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(command_line(&argv, false))
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    let actual: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(actual, argv[3..]);
}

#[test]
fn returned_windows_command_uses_encoded_literal_arguments() {
    use base64::Engine;
    let argv = vec![
        "C:\\Program Files\\node.exe".into(),
        "a'b".into(),
        "%PATH% & text".into(),
        "unicode-🌏".into(),
    ];
    let command = command_line(&argv, true);
    let encoded = command
        .strip_prefix("powershell -NoProfile -NonInteractive -EncodedCommand ")
        .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect();
    assert_eq!(
        String::from_utf16(&words).unwrap(),
        "& 'C:\\Program Files\\node.exe' 'a''b' '%PATH% & text' 'unicode-🌏'"
    );
}

#[test]
fn browser_readiness_report_requires_real_version_health_and_sandbox_fields() {
    let valid = json!({"version":1,"health":true,"browserVersion":"159.0.1.2","sandboxRequested":true,"diagnostics":{}});
    assert_eq!(
        startup_report(&serde_json::to_vec(&valid).unwrap(), "159.0.1.2").unwrap(),
        valid
    );
    for (key, value) in [
        ("version", json!(2)),
        ("health", json!(false)),
        ("browserVersion", json!("158.0.1.2")),
        ("sandboxRequested", json!(false)),
        ("diagnostics", json!([])),
    ] {
        let mut invalid = valid.clone();
        invalid[key] = value;
        assert!(
            startup_report(&serde_json::to_vec(&invalid).unwrap(), "159.0.1.2").is_err(),
            "{key}"
        );
    }
    assert!(startup_report(b"not json", "159.0.1.2").is_err());
    assert!(origin(&format!("https://a.test/{}", "x".repeat(16385))).is_err());
    assert!(origin("https://a.test/line\n").is_err());
    assert!(origin("https://a.test\\other").is_err());
    let mut session = Session::default();
    for key in ["target", "frame", "document_generation", "ref"] {
        let mut args = json!({});
        args[key] = Value::Null;
        assert!(provision(&mut session, &args, None)
            .unwrap_err()
            .contains("session-wide"));
    }
}

#[test]
fn managed_header_state_has_a_bound_and_reuses_or_reclaims_origins() {
    let mut state = State::default();
    assert!(state.admit_origin("not a URL", 100.0).is_err());
    for port in 1..=128 {
        state.headers.insert(
            format!("http://127.0.0.1:{port}"),
            HeaderLease {
                headers: BTreeMap::new(),
                expires_at: 200.0,
            },
        );
    }
    state
        .admit_origin("http://127.0.0.1:128/page", 100.0)
        .unwrap();
    assert!(state
        .admit_origin("http://127.0.0.1:129/page", 100.0)
        .is_err());
    assert_eq!(state.headers.len(), 128);
    state
        .admit_origin("http://127.0.0.1:129/page", 200.0)
        .unwrap();
    assert!(state.headers.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn readiness_protocol_runs_a_bounded_child_and_rejects_bad_or_failed_reports() {
    let valid = json!({"version":1,"health":true,"browserVersion":"159.0.1.2","sandboxRequested":true,"diagnostics":{}});
    let mock = fixture(&valid, false);
    let command = CommandSpec::new("python3").arg(&mock.script);
    assert_eq!(verify_startup(&command, "159.0.1.2").await.unwrap(), valid);
    let request: Value = serde_json::from_slice(&std::fs::read(&mock.request).unwrap()).unwrap();
    assert_eq!(
        request,
        json!({"version":1,"action":"health","timeoutMs":30000})
    );
    assert!(verify_startup(&command, "158.0.1.2").await.is_err());
    let failed = CommandSpec::new("python3")
        .arg("-c")
        .arg("import sys; sys.exit(7)");
    assert!(verify_startup(&failed, "159.0.1.2")
        .await
        .unwrap_err()
        .contains("startup failed"));
    let malformed = CommandSpec::new("python3")
        .arg("-c")
        .arg("print('broken-report')");
    assert!(verify_startup(&malformed, "159.0.1.2")
        .await
        .unwrap_err()
        .contains("Invalid browser startup report"));
    assert!(verify_startup(
        &CommandSpec::new("/nonexistent/turbo-surf-browser-node"),
        "159.0.1.2"
    )
    .await
    .is_err());
}

#[test]
fn explicit_identity_setters_release_old_browser_header_overrides() {
    fn seeded() -> Session {
        let mut session = Session::default();
        session.sidecar.headers.insert(
            "https://app.test".into(),
            HeaderLease {
                headers: BTreeMap::from([("user-agent".into(), "old-browser-agent".into())]),
                expires_at: f64::INFINITY,
            },
        );
        session
    }
    let mut session = seeded();
    crate::call_sync_session_tool(
        &mut session,
        "set_user_agent",
        &json!({"value":"new-native-agent"}),
    )
    .unwrap()
    .unwrap();
    assert!(session.sidecar.headers.is_empty());
    assert_eq!(
        session.request_headers_for("https://app.test/")["user-agent"],
        "new-native-agent"
    );
    let mut session = seeded();
    crate::tool_set_headers(
        &mut session,
        &json!({"headers":{"Accept-Language":"de-DE"}}),
    )
    .unwrap();
    assert!(session.sidecar.headers.is_empty());
    assert_eq!(session.headers["Accept-Language"], "de-DE");
    let mut session = seeded();
    crate::call_sync_session_tool(&mut session, "set_fingerprint", &json!({"overrides":{}}))
        .unwrap()
        .unwrap();
    assert!(session.sidecar.headers.is_empty());
    let mut session = seeded();
    assert!(crate::tool_set_headers(&mut session, &json!({"headers":null})).is_err());
    assert_eq!(session.sidecar.headers.len(), 1);
}

#[test]
fn safe_browser_headers_use_http_case_rules_and_the_effective_user_agent() {
    let mut session = Session {
        headers: BTreeMap::from([
            ("User-Agent".into(), "header-agent".into()),
            ("Accept-Language".into(), "fr-FR".into()),
            ("ACCEPT".into(), "text/html".into()),
        ]),
        ..Default::default()
    };
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    assert_eq!(request.user_agent.as_deref(), Some("header-agent"));
    assert_eq!(request.headers["accept-language"], "fr-FR");
    assert_eq!(request.headers["accept"], "text/html");
    session.ua = Some("explicit-agent".into());
    let request = sidecar_request(&session, &json!({}), "https://app.test/").unwrap();
    assert_eq!(request.user_agent.as_deref(), Some("explicit-agent"));
    assert_eq!(request.headers["user-agent"], "explicit-agent");
    session
        .headers
        .insert("accept-language".into(), "de-DE".into());
    assert!(sidecar_request(&session, &json!({}), "https://app.test/")
        .err()
        .unwrap()
        .contains("duplicate"));
    session.headers.remove("accept-language");
    session
        .headers
        .insert("Authorization".into(), "must-not-export".into());
    assert!(sidecar_request(&session, &json!({}), "https://app.test/")
        .err()
        .unwrap()
        .contains("custom session headers"));
}

#[cfg(unix)]
#[tokio::test]
async fn provisioned_managed_runtime_never_grants_a_missing_solver_launch_permission() {
    let url = "https://app.test/";
    let fixture = fixture(&response(url), false);
    let mut session = Session::default();
    managed(&mut session, &fixture);
    session.solver = None;
    let before = session.jar.storage_state();
    let wall = "<div>/cdn-cgi/challenge-platform/</div>";
    assert!(turbo_surf_core::challenge::detect(url, 403, &[], wall).is_some());
    let outcome = session.try_solve_challenge(url, 403, wall).await.unwrap();
    assert!(outcome.is_none());
    assert!(session.solver.is_none());
    assert!(!fixture.request.exists());
    assert_eq!(session.jar.storage_state(), before);
}

#[cfg(unix)]
#[tokio::test]
async fn managed_profile_wire_defaults_match_actual_native_localhost_headers() {
    for explicit in [false, true] {
        let (url, seen) = server("200 OK", "", "<main>Native headers.</main>").await;
        let mut session = Session {
            fingerprint: r#"{"locale":"fr-FR","languages":["fr-FR"]}"#.into(),
            ..Default::default()
        };
        session
            .browsing_storage
            .configure_emulation(r#"{"locale":"fr-FR"}"#)
            .unwrap();
        if explicit {
            session.ua = Some("explicit-wire-agent".into());
            session
                .headers
                .insert("accept-language".into(), "de-DE".into());
        }
        let profile = profile_snapshot(&session, &url).unwrap();
        let registry = session.profile_for(&url);
        let opts = turbo_surf_core::net::FetchOptions {
            headers: session.request_headers_for(&url),
            profile: Some(&registry),
            max_redirects: Some(0),
            ..Default::default()
        };
        tokio::time::timeout(
            Duration::from_secs(5),
            turbo_surf_core::net::fetch_html(&url, opts),
        )
        .await
        .unwrap()
        .unwrap();
        let wire = seen.await.unwrap();
        let header = |name: &str| {
            wire.lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_owned())
                })
                .unwrap()
        };
        assert_eq!(header("user-agent"), profile.user_agent);
        assert_eq!(header("accept-language"), profile.accept_language);
        assert_eq!(profile.locale.as_deref(), Some("fr-FR"));
        if !explicit {
            assert_eq!(profile.user_agent, registry.user_agent);
            assert_eq!(profile.accept_language, registry.accept_language);
            assert_ne!(profile.accept_language, "fr-FR");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_custom_browser_solver_is_not_replaced_by_managed_registration() {
    let url = "https://app.test/";
    let managed_fixture = fixture(&response(url), false);
    let custom_fixture = fixture(&json!({"cookies":{"custom":"issued"},"headers":{}}), false);
    let mut session = Session::default();
    managed(&mut session, &managed_fixture);
    let command = command_line(
        &[
            "python3".into(),
            custom_fixture.script.to_string_lossy().into_owned(),
        ],
        cfg!(windows),
    );
    session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
        command.clone(),
    )));
    // Reject replacement before profile validation or process launch.
    session.fingerprint = r#"{"hardwareConcurrency":0}"#.into();
    assert!(managed_profile_solver(&session, url).unwrap().is_none());
    let context = turbo_surf_core::challenge::SolveContext {
        user_agent: "custom-wire".into(),
        proxy: None,
    };
    let challenge = turbo_surf_core::challenge::Challenge::new(
        turbo_surf_core::challenge::Vendor::Cloudflare,
        url,
    );
    let scoped = session
        .solve_challenge_token(url, &challenge, &context)
        .await
        .unwrap();
    assert_eq!(
        scoped.token.cookies,
        vec![("custom".into(), "issued".into())]
    );
    let request: Value =
        serde_json::from_slice(&std::fs::read(&custom_fixture.request).unwrap()).unwrap();
    assert_eq!(
        request,
        json!({"url":url,"vendor":"cloudflare","userAgent":"custom-wire","proxy":null})
    );
    assert!(!managed_fixture.request.exists());
    assert_eq!(
        session.solver.as_ref().unwrap().browser_command(),
        Some(command.as_str())
    );
}

#[test]
fn malformed_user_agent_setter_preserves_identity_cache_and_existing_browser_headers() {
    let mut session = Session {
        ua: Some("valid-native-agent".into()),
        fingerprint: r#"{"platform":"Win32"}"#.into(),
        ..Default::default()
    };
    session.sidecar.headers.insert(
        "https://app.test".into(),
        HeaderLease {
            headers: BTreeMap::from([("user-agent".into(), "owned-browser-agent".into())]),
            expires_at: f64::INFINITY,
        },
    );
    let before = session.render_identity().unwrap();
    for value in [
        "bad\r\nUA".to_owned(),
        "bad\0UA".to_owned(),
        "é".into(),
        "x".repeat(1025),
    ] {
        assert!(crate::call_sync_session_tool(
            &mut session,
            "set_user_agent",
            &json!({"value":value})
        )
        .unwrap()
        .is_err());
        assert_eq!(session.ua.as_deref(), Some("valid-native-agent"));
        assert_eq!(session.fingerprint, r#"{"platform":"Win32"}"#);
        assert_eq!(
            session.sidecar.headers_for("https://app.test/", 0.0)["user-agent"],
            "owned-browser-agent"
        );
        assert!(Arc::ptr_eq(&before, &session.render_identity().unwrap()));
    }
    crate::call_sync_session_tool(
        &mut session,
        "set_user_agent",
        &json!({"value":"next-native-agent"}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(session.ua.as_deref(), Some("next-native-agent"));
    assert!(session
        .sidecar
        .headers_for("https://app.test/", 0.0)
        .is_empty());
    assert!(!Arc::ptr_eq(&before, &session.render_identity().unwrap()));
    crate::call_sync_session_tool(&mut session, "set_user_agent", &json!({"value":""}))
        .unwrap()
        .unwrap();
    assert_eq!(
        session.render_identity().unwrap().request_user_agent(),
        None
    );
}

#[cfg(unix)]
#[path = "profiled_solver_gap_tests.rs"]
mod profiled_solver_gap_tests;

#[path = "diagnostic_header_snapshot_tests.rs"]
mod diagnostic_header_snapshot_tests;

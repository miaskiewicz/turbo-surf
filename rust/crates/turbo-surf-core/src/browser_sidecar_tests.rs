use super::*;

#[test]
fn optional_profile_keeps_legacy_absence_and_validates_version_before_process() {
    let mut request = SidecarRequest::new("https://www.example.test/");
    assert!(serde_json::to_value(&request)
        .unwrap()
        .get("profile")
        .is_none());
    let base = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&base, None, None).unwrap();
    let profile = crate::browser_profile::BrowserProfileV1::build(
        &base,
        &identity,
        &BTreeMap::new(),
        None,
        None,
    )
    .unwrap();
    request.user_agent = Some(profile.user_agent.clone());
    request
        .headers
        .insert("accept-language".into(), profile.accept_language.clone());
    request.profile = Some(profile);
    request.validate().unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["profile"]["version"], 1);
    let mut bad = value;
    bad["profile"]["unknown"] = serde_json::json!(1);
    assert!(serde_json::from_value::<SidecarRequest>(bad).is_err());
    request.profile.as_mut().unwrap().version = 2;
    assert!(request.validate().is_err());
}

#[test]
fn profile_must_agree_with_each_existing_legacy_identity_authority() {
    let base = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&base, None, None).unwrap();
    let profile = crate::browser_profile::BrowserProfileV1::build(
        &base,
        &identity,
        &BTreeMap::new(),
        None,
        None,
    )
    .unwrap();
    let mut request = SidecarRequest::new("https://www.example.test/");
    request.profile = Some(profile.clone());
    request.user_agent = Some("contradictory".into());
    assert!(request.validate().unwrap_err().contains("legacy userAgent"));
    request.user_agent = None;
    for (key, value) in [
        ("user-agent", "contradictory"),
        ("User-Agent", "contradictory"),
        ("accept-language", "de-DE"),
        ("Accept-Language", "de-DE"),
    ] {
        request.headers = BTreeMap::from([(key.into(), value.into())]);
        assert!(request.validate().unwrap_err().contains("identity header"));
    }
    request.headers = BTreeMap::from([
        ("user-agent".into(), profile.user_agent),
        ("accept-language".into(), profile.accept_language),
        ("accept".into(), "text/html".into()),
    ]);
    request.validate().unwrap();
}

fn cookie() -> SidecarCookie {
    SidecarCookie {
        name: "session".into(),
        value: "server-issued".into(),
        domain: "www.example.test".into(),
        path: "/".into(),
        expires: 1234.125,
        secure: true,
        http_only: true,
        same_site: "Lax".into(),
        host_only: true,
    }
}

fn response() -> SidecarResponse {
    SidecarResponse {
        version: 1,
        status: 200,
        final_url: "https://www.example.test/home".into(),
        cookies: vec![cookie()],
        headers: BTreeMap::from([("user-agent".into(), "Chrome/158.0.8127.108".into())]),
        identity: SidecarIdentity {
            browser_version: "158.0.8127.108".into(),
            browser_major: 158,
            requested_user_agent: None,
            actual_user_agent: Some("Chrome/158.0.8127.108".into()),
            native_major: 158,
            profile_match: true,
            details: BTreeMap::new(),
        },
        evidence: SidecarEvidence {
            navigation: true,
            challenge_present: false,
            cookie_count: 1,
            details: BTreeMap::new(),
        },
    }
}

#[test]
fn protocol_round_trips_defaults_and_retains_full_cookie_identity() {
    let request: SidecarRequest =
        serde_json::from_value(serde_json::json!({"version":1,"url":"https://www.example.test/"}))
            .unwrap();
    assert_eq!(request.timeout_ms, 30000);
    assert_eq!(request.wait_ms, 500);
    assert!(request.cookies.is_empty());
    request.validate().unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert!(value.get("userAgent").is_none());
    let out = response();
    let encoded = serde_json::to_value(&out).unwrap();
    assert_eq!(encoded["cookies"][0]["httpOnly"], true);
    assert_eq!(encoded["cookies"][0]["hostOnly"], true);
    let decoded: SidecarResponse = serde_json::from_value(encoded).unwrap();
    let cookies = validated_cookies(&request.url, &decoded, 1000.0).unwrap();
    assert_eq!(cookies[0].expires_at, 1_234_125.0);
    assert!(cookies[0].http_only);
    assert!(cookies[0].host_only);
    assert!(cookies[0].secure);
    assert_eq!(cookies[0].same_site, "lax");
    let back = SidecarCookie::from(&cookies[0]);
    assert_eq!(back.expires, 1234.125);
    assert_eq!(back.same_site, "Lax");
    let mut jar = crate::cookies::CookieJar::new();
    jar.import_cookies(cookies, 1000.0).unwrap();
    assert_eq!(
        jar.cookie_header("https://www.example.test/", 1000.0),
        "session=server-issued"
    );
    assert_eq!(jar.document_cookie("https://www.example.test/", 1000.0), "");
    assert_eq!(
        jar.cookie_header("https://sub.www.example.test/", 1000.0),
        ""
    );
    assert_eq!(
        jar.cookie_header("https://www.example.test/", 1_234_125.0),
        ""
    );
}

#[test]
fn native_cookie_same_site_is_canonical_in_the_browser_wire_record() {
    let mut native =
        convert_cookie(&http_url("https://www.example.test/").unwrap(), &cookie()).unwrap();
    for (source, expected) in [
        ("strict", "Strict"),
        ("lax", "Lax"),
        ("none", "None"),
        ("NONE", "None"),
    ] {
        native.same_site = source.into();
        let wire = SidecarCookie::from(&native);
        assert_eq!(wire.same_site, expected);
        assert_eq!(serde_json::to_value(&wire).unwrap()["sameSite"], expected);
    }
    native.same_site = "invalid".into();
    let wire = SidecarCookie::from(&native);
    assert_eq!(wire.same_site, "invalid");
    assert!(convert_cookie(&http_url("https://www.example.test/").unwrap(), &wire).is_err());
}

#[test]
fn request_checks_scheme_budget_proxy_and_strings_before_spawn() {
    let cases: &[fn(&mut SidecarRequest)] = &[
        |r| r.version = 0,
        |r| r.url = "file:///etc/passwd".into(),
        |r| r.url = "https://user:secret@www.example.test/".into(),
        |r| r.url = "https://www.example.test/\n".into(),
        |r| r.url = " https://www.example.test/".into(),
        |r| r.url = "https:\\www.example.test".into(),
        |r| r.url = "https://".into(),
        |r| r.url = "a".repeat(16385),
        |r| r.timeout_ms = 0,
        |r| r.timeout_ms = 120001,
        |r| r.wait_ms = 10001,
        |r| r.user_agent = Some("".into()),
        |r| r.user_agent = Some("Chrome\rInjected".into()),
        |r| r.vendor = Some("a".repeat(129)),
        |r| r.proxy = Some("ftp://proxy.example.test/".into()),
        |r| r.proxy = Some("http://proxy.example.test/path".into()),
        |r| r.proxy = Some("http://proxy.example.test/?secret=yes".into()),
        |r| r.proxy = Some("http://proxy.example.test/#fragment".into()),
        |r| r.proxy = Some("not a URL".into()),
        |r| r.proxy = Some(" http://proxy.example.test/".into()),
        |r| r.proxy = Some("socks5:".into()),
    ];
    for change in cases {
        let mut request = SidecarRequest::new("https://www.example.test/");
        change(&mut request);
        assert!(request.validate().is_err());
    }
    for proxy in [
        "http://proxy.example.test:8000",
        "https://user:pass@proxy.example.test/",
        "socks4://proxy.example.test",
        "socks5://proxy.example.test:1080",
    ] {
        let mut request = SidecarRequest::new("https://www.example.test/");
        request.proxy = Some(proxy.into());
        request.vendor = Some("unknown".into());
        request.user_agent = Some("Chrome/158".into());
        request.validate().unwrap();
    }
}

#[test]
fn response_requires_navigation_and_coherent_origin_and_identity() {
    let cases: &[fn(&mut SidecarResponse)] = &[
        |r| r.version = 2,
        |r| r.status = 199,
        |r| r.status = 600,
        |r| r.evidence.navigation = false,
        |r| r.evidence.cookie_count = 0,
        |r| r.final_url = "https://other.example.test/".into(),
        |r| r.final_url = "http://www.example.test/".into(),
        |r| r.final_url = "https://www.example.test:444/".into(),
        |r| r.final_url = "blob:https://www.example.test/id".into(),
        |r| r.identity.browser_version = "158.0.0".into(),
        |r| r.identity.browser_version = "158.nope.0.0".into(),
        |r| r.identity.browser_major = 157,
        |r| r.identity.browser_version = "0.0.0.0".into(),
        |r| r.identity.native_major = 0,
        |r| r.identity.native_major = 159,
        |r| r.identity.actual_user_agent = Some("\t".into()),
        |r| r.identity.requested_user_agent = Some("bad\n".into()),
    ];
    for change in cases {
        let mut out = response();
        change(&mut out);
        assert!(out.validate("https://www.example.test/").is_err());
    }
    let mut out = response();
    out.identity.native_major = 159;
    out.identity.profile_match = false;
    out.identity.requested_user_agent = Some("Chrome/158.0.8127.108".into());
    out.evidence.challenge_present = true;
    out.validate("https://www.example.test/").unwrap();
    assert!(validated_cookies("https://www.example.test/", &out, f64::NAN).is_err());
    assert!(validated_cookies("https://www.example.test/", &out, f64::INFINITY).is_err());
}

#[test]
fn headers_are_finite_and_cannot_replay_response_or_transport_headers() {
    for name in [
        "Host",
        "cookie",
        "Set-Cookie",
        "connection",
        "Content-Length",
        "transfer-encoding",
        "proxy-authorization",
        "proxy-authenticate",
        "upgrade",
        "te",
        "trailer",
        "keep-alive",
        "sec-ch-ua",
        "proxy-custom",
        "bad name",
        "",
        "bad:colon",
    ] {
        let headers = BTreeMap::from([(name.into(), "value".into())]);
        assert!(validate_headers(&headers, false).is_err());
    }
    for value in ["", "bad\r\nvalue", "not-ascii-🦀"] {
        assert!(
            validate_headers(&BTreeMap::from([("x-app".into(), value.into())]), false).is_err()
        );
    }
    assert!(
        validate_headers(&BTreeMap::from([("x-app".into(), "a".repeat(8193))]), false).is_err()
    );
    assert!(validate_headers(&BTreeMap::from([("x".repeat(129), "a".into())]), false).is_err());
    assert!(validate_headers(
        &BTreeMap::from([("Accept".into(), "a".into()), ("accept".into(), "b".into())]),
        false
    )
    .is_err());
    let too_many = (0..65).map(|i| (format!("x-{i}"), "v".into())).collect();
    assert!(validate_headers(&too_many, false).is_err());
    assert!(validate_headers(
        &BTreeMap::from([("authorization".into(), "Bearer test-fixture".into())]),
        false
    )
    .is_err());
    assert!(validate_headers(&BTreeMap::from([("x-app".into(), "value".into())]), true).is_err());
    validate_headers(
        &BTreeMap::from([("accept".into(), "text/html".into())]),
        true,
    )
    .unwrap();
    validate_headers(
        &BTreeMap::from([
            ("user-agent".into(), "Chrome/158".into()),
            ("accept-language".into(), "en-US".into()),
        ]),
        true,
    )
    .unwrap();
}

#[test]
fn cookie_names_values_paths_expiry_and_prefixes_are_checked_before_import() {
    let cases: &[fn(&mut SidecarCookie)] = &[
        |c| c.name.clear(),
        |c| c.name = "bad=name".into(),
        |c| c.value = "bad;value".into(),
        |c| c.value = "has space".into(),
        |c| c.value = "quote\"".into(),
        |c| c.value = "comma,value".into(),
        |c| c.value = "slash\\value".into(),
        |c| c.value = "🦀".into(),
        |c| c.value = "a".repeat(4097),
        |c| c.path = "relative".into(),
        |c| c.path = "/bad;path".into(),
        |c| c.path = "/bad\rpath".into(),
        |c| c.path = format!("/{}", "a".repeat(4096)),
        |c| c.expires = f64::NAN,
        |c| c.expires = f64::INFINITY,
        |c| c.expires = -2.0,
        |c| c.expires = f64::MAX,
        |c| c.same_site = "something".into(),
        |c| {
            c.same_site = "None".into();
            c.secure = false;
        },
        |c| {
            c.name = "__Secure-id".into();
            c.secure = false;
        },
        |c| {
            c.name = "__Host-id".into();
            c.path = "/nested".into();
        },
        |c| {
            c.name = "__Host-id".into();
            c.host_only = false;
        },
        |c| {
            c.name = "__Http-id".into();
            c.http_only = false;
        },
        |c| {
            c.name = "__Host-Http-id".into();
            c.http_only = false;
        },
    ];
    let url = Url::parse("https://www.example.test/").unwrap();
    for change in cases {
        let mut value = cookie();
        change(&mut value);
        assert!(convert_cookie(&url, &value).is_err());
    }
    let mut value = cookie();
    value.name = "__Host-Http-id".into();
    value.same_site = "None".into();
    value.expires = -1.0;
    let imported = convert_cookie(&url, &value).unwrap();
    assert_eq!(imported.expires_at, f64::INFINITY);
    assert_eq!(SidecarCookie::from(&imported).expires, -1.0);
    value.expires = 0.0;
    value.value.clear();
    assert_eq!(convert_cookie(&url, &value).unwrap().expires_at, 0.0);
}

#[test]
fn cookie_scope_rejects_foreign_domains_public_suffixes_and_insecure_origins() {
    let url = Url::parse("https://www.example.test/").unwrap();
    for domain in [
        "",
        "WWW.EXAMPLE.TEST",
        "www.example.test.",
        "www.example.test:443",
        "user@www.example.test",
        "www.example.test/path",
        "www.example.test?query",
        "other.example.test",
        ".www.example.test",
        ".test",
    ] {
        let mut value = cookie();
        value.domain = domain.into();
        assert!(convert_cookie(&url, &value).is_err());
    }
    let mut value = cookie();
    value.domain = ".example.test".into();
    value.host_only = false;
    let imported = convert_cookie(&url, &value).unwrap();
    assert_eq!(imported.domain, "example.test");
    assert!(!imported.host_only);
    value.domain = ".test".into();
    assert!(convert_cookie(&url, &value).is_err());
    for host in ["127.0.0.1", "[::1]"] {
        let ip_url = Url::parse(&format!("http://{host}/")).unwrap();
        value.domain = host.into();
        value.host_only = false;
        assert!(convert_cookie(&ip_url, &value).is_err());
        value.host_only = true;
        convert_cookie(&ip_url, &value).unwrap();
    }
    value.domain = "www.example.test".into();
    assert!(convert_cookie(&Url::parse("http://www.example.test/").unwrap(), &value).is_err());
    for host in ["localhost", "sub.localhost"] {
        value.domain = host.into();
        convert_cookie(&Url::parse(&format!("http://{host}/")).unwrap(), &value).unwrap();
    }
    let empty = convert_cookies(&url, &[]).unwrap();
    assert!(empty.is_empty());
    assert!(convert_cookies(&url, &[cookie(), cookie()]).is_err());
    assert!(convert_cookies(&url, &vec![cookie(); 513]).is_err());
}

#[test]
fn transfer_reconciles_removed_seed_paths_without_touching_other_sessions_or_hosts() {
    let mut request = SidecarRequest::new("https://www.example.test/start");
    request.cookies.push(cookie());
    let mut removed = cookie();
    removed.path = "/old".into();
    request.cookies.push(removed);
    let mut kept = cookie();
    kept.path = "/other".into();
    request.cookies.push(kept.clone());
    let mut out = response();
    out.cookies[0].value = "new-server-cookie".into();
    out.cookies.push(kept);
    out.evidence.cookie_count = 2;
    let transfer = validated_transfer(&request, &out, 1000.0).unwrap();
    assert_eq!(transfer.len(), 3);
    let deletion = transfer.iter().find(|c| c.path == "/old").unwrap();
    assert_eq!(deletion.expires_at, 0.0);
    assert!(deletion.value.is_empty());
    let mut jar = crate::cookies::CookieJar::new();
    jar.import_cookies(
        convert_cookies(&http_url(&request.url).unwrap(), &request.cookies).unwrap(),
        1000.0,
    )
    .unwrap();
    jar.add("foreign", "keep", "other.test", "/", None);
    let other_session = jar.fork_for_request();
    jar.import_cookies(transfer, 1000.0).unwrap();
    assert_eq!(
        jar.cookie_header("https://www.example.test/old", 1000.0),
        "session=new-server-cookie"
    );
    assert_eq!(
        jar.cookie_header("https://www.example.test/other", 1000.0),
        "session=server-issued; session=new-server-cookie"
    );
    assert_eq!(
        jar.cookie_header("https://other.test/", 1000.0),
        "foreign=keep"
    );
    assert_eq!(
        other_session.cookie_header("https://www.example.test/old", 1000.0),
        "session=server-issued; session=server-issued"
    );
    request.cookies[0].domain = "foreign.test".into();
    assert!(validated_transfer(&request, &out, 1000.0).is_err());
}

#[tokio::test]
async fn pipes_stop_at_cap_without_truncating_a_successful_response() {
    assert_eq!(
        read_capped(&b"abc"[..], 3, "fixture").await.unwrap(),
        b"abc"
    );
    assert!(read_capped(&b"abcd"[..], 3, "fixture").await.is_err());
    let limits = RunLimits::default();
    validate_limits(b"", limits).unwrap();
    assert!(validate_limits(&vec![0; MAX_REQUEST + 1], limits).is_err());
    let invalid = [
        RunLimits {
            timeout: Duration::ZERO,
            ..limits
        },
        RunLimits {
            timeout: Duration::from_secs(601),
            ..limits
        },
        RunLimits {
            max_stdout: 0,
            ..limits
        },
        RunLimits {
            max_stdout: 4 * 1024 * 1024 + 1,
            ..limits
        },
        RunLimits {
            max_stderr: 0,
            ..limits
        },
        RunLimits {
            max_stderr: 1024 * 1024 + 1,
            ..limits
        },
    ];
    for value in invalid {
        assert!(validate_limits(b"", value).is_err());
    }
}

#[test]
fn owned_profiles_are_private_unique_and_removed() {
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let sibling = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    assert_ne!(root.path(), sibling.path());
    assert!(root.path().is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(root.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    let missing = root.path().join("missing");
    assert!(ProfileRoot::create_in(&missing).is_err());
    let file = root.path().join("file");
    std::fs::write(&file, b"fixture").unwrap();
    assert_eq!(
        ProfileRoot::create_in(&file).err().as_deref(),
        Some("sidecar: cannot create private profile")
    );
    let saved = root.path().to_owned();
    drop(root);
    assert!(!saved.exists());
    assert!(sibling.path().exists());
}

#[cfg(unix)]
fn shell(source: &str) -> CommandSpec {
    CommandSpec::new("/bin/sh")
        .arg("-c")
        .arg(source)
        .arg("sidecar-fixture")
}

#[cfg(unix)]
#[tokio::test]
async fn raw_process_is_bounded_without_a_shell_interpolation_boundary() {
    let cwd = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let command = shell("cat; printf '%s' \"$SIDECAR_FIXTURE\"; printf 'error' >&2")
        .current_dir(cwd.path())
        .env("SIDECAR_FIXTURE", "literal-$(no-run)`no-run`");
    let output = run_raw(&command, b"request", RunLimits::default())
        .await
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"requestliteral-$(no-run)`no-run`");
    assert_eq!(output.stderr, b"error");
    let failed = run_raw(&shell("cat >/dev/null; exit 7"), b"", RunLimits::default())
        .await
        .unwrap();
    assert_eq!(failed.status.code(), Some(7));
    assert!(run_raw(
        &CommandSpec::new(cwd.path().join("not-found")),
        b"",
        RunLimits::default()
    )
    .await
    .is_err());
    let bad_cwd = CommandSpec::new("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .current_dir(cwd.path().join("missing"));
    assert!(run_raw(&bad_cwd, b"", RunLimits::default()).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn raw_process_deadline_and_both_output_caps_kill_hung_children() {
    let limits = RunLimits {
        timeout: Duration::from_millis(150),
        max_stdout: 16,
        max_stderr: 16,
    };
    for source in [
        "sleep 30",
        "while :; do printf '0123456789'; done",
        "while :; do printf '0123456789' >&2; done",
    ] {
        let out =
            tokio::time::timeout(Duration::from_secs(3), run_raw(&shell(source), b"", limits))
                .await
                .unwrap();
        assert!(out.is_err());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn typed_process_rejects_failure_bad_json_and_invalid_navigation() {
    let request = SidecarRequest::new("https://www.example.test/");
    let limits = RunLimits::default();
    let encoded = serde_json::to_string(&response()).unwrap();
    let command =
        shell("cat >/dev/null; printf '%s' \"$SIDECAR_JSON\"").env("SIDECAR_JSON", &encoded);
    let output = run(&command, &request, limits).await.unwrap();
    assert_eq!(output.status, 200);
    for source in [
        "cat >/dev/null; exit 4",
        "cat >/dev/null; printf 'not JSON'",
        "cat >/dev/null; printf '{}'",
    ] {
        assert!(run(&shell(source), &request, limits).await.is_err());
    }
    let mut invalid = response();
    invalid.evidence.navigation = false;
    let command = shell("cat >/dev/null; printf '%s' \"$SIDECAR_JSON\"")
        .env("SIDECAR_JSON", serde_json::to_string(&invalid).unwrap());
    assert!(run(&command, &request, limits).await.is_err());
}

#[cfg(unix)]
async fn wait_file(path: &Path) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
async fn wait_dead(pid: i32) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if unsafe { libc::kill(pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("owned descendant must be killed and reaped");
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_retires_descendants_and_removes_owned_profile() {
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let pid_file = root.path().join("descendant");
    let profile_file = root.path().join("profile");
    let command = shell("sleep 30 & printf '%s' \"$!\" > \"$SIDECAR_PID\"; printf '%s' \"$2\" > \"$SIDECAR_PROFILE\"; wait")
        .env("SIDECAR_PID", &pid_file).env("SIDECAR_PROFILE", &profile_file);
    let task = tokio::spawn(async move {
        run(
            &command,
            &SidecarRequest::new("https://www.example.test/"),
            RunLimits::default(),
        )
        .await
    });
    wait_file(&pid_file).await;
    wait_file(&profile_file).await;
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    let profile = PathBuf::from(std::fs::read_to_string(&profile_file).unwrap());
    assert!(profile.is_dir());
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    wait_dead(pid).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while profile.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!profile.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn opaque_sidecars_do_not_spawn_under_named_session_host_restrictions() {
    let access = crate::network_access::NetworkAccess::default();
    access.set_allowed_hosts(&["example.test".into()]).unwrap();
    let command = CommandSpec::new("nonexistent-must-not-spawn");
    let raw =
        crate::network_policy::scope(access.clone(), run_raw(&command, b"", RunLimits::default()))
            .await;
    assert!(raw.err().unwrap().contains("host network policy"));
    let request = SidecarRequest::new("https://www.example.test/");
    let typed =
        crate::network_policy::scope(access, run(&command, &request, RunLimits::default())).await;
    assert!(typed.err().unwrap().contains("host network policy"));
    let access = crate::network_access::NetworkAccess::default();
    access.set_allowed_hosts(&["example.test".into()]).unwrap();
    let legacy = crate::network_policy::scope(
        access,
        run_legacy_raw(&command, b"{}", RunLimits::default()),
    )
    .await;
    assert!(legacy.err().unwrap().contains("host network policy"));
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_profiles_use_the_host_environment_and_cleanup_after_exit() {
    let source = r#"
import json, os, pathlib, sys
root = pathlib.Path(os.environ['TURBO_SURF_SIDECAR_PROFILE_ROOT'])
(root / 'fixture').write_text('owned profile')
data = sys.stdin.buffer.read().decode()
print(json.dumps({'profile': str(root), 'input': data, 'args': sys.argv[1:]}))
sys.exit(int(os.environ.get('SIDECAR_EXIT', '0')))
"#;
    let command = CommandSpec::new("python3")
        .arg("-c")
        .arg(source)
        .arg("unchanged-position")
        .env(
            "TURBO_SURF_SIDECAR_PROFILE_ROOT",
            "/must-not-use-this-parent-value",
        );
    let out = run_legacy_raw(&command, b"legacy request", RunLimits::default())
        .await
        .unwrap();
    assert!(out.status.success());
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["input"], "legacy request");
    assert_eq!(result["args"], serde_json::json!(["unchanged-position"]));
    let profile = PathBuf::from(result["profile"].as_str().unwrap());
    assert!(!profile.exists());
    assert_ne!(profile, PathBuf::from("/must-not-use-this-parent-value"));
    let failed = run_legacy_raw(&command.env("SIDECAR_EXIT", "7"), b"", RunLimits::default())
        .await
        .unwrap();
    assert_eq!(failed.status.code(), Some(7));
    let result: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert!(!Path::new(result["profile"].as_str().unwrap()).exists());
}

#[cfg(unix)]
fn legacy_hang(pid_file: &Path, profile_file: &Path) -> CommandSpec {
    let source = r#"
import os, pathlib, subprocess, sys, time
root = pathlib.Path(os.environ['TURBO_SURF_SIDECAR_PROFILE_ROOT'])
(root / 'fixture').write_text('owned profile')
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])
pathlib.Path(os.environ['SIDECAR_PID']).write_text(str(child.pid))
pathlib.Path(os.environ['SIDECAR_PROFILE']).write_text(str(root))
sys.stdin.buffer.read()
time.sleep(30)
"#;
    CommandSpec::new("python3")
        .arg("-c")
        .arg(source)
        .env("SIDECAR_PID", pid_file)
        .env("SIDECAR_PROFILE", profile_file)
}

#[cfg(unix)]
async fn wait_profile_removed(path: &Path) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_deadline_and_drop_kill_descendants_before_profile_cleanup() {
    let fixture = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let pid_file = fixture.path().join("deadline-pid");
    let profile_file = fixture.path().join("deadline-profile");
    let command = legacy_hang(&pid_file, &profile_file);
    let result = run_legacy_raw(
        &command,
        b"{}",
        RunLimits {
            timeout: Duration::from_secs(1),
            ..Default::default()
        },
    )
    .await;
    assert!(result.err().unwrap().contains("deadline"));
    wait_file(&pid_file).await;
    wait_file(&profile_file).await;
    let pid = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    wait_dead(pid).await;
    assert!(!Path::new(&std::fs::read_to_string(&profile_file).unwrap()).exists());

    let pid_file = fixture.path().join("cancel-pid");
    let profile_file = fixture.path().join("cancel-profile");
    let command = legacy_hang(&pid_file, &profile_file);
    let task =
        tokio::spawn(async move { run_legacy_raw(&command, b"{}", RunLimits::default()).await });
    wait_file(&pid_file).await;
    wait_file(&profile_file).await;
    let pid = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    let profile = PathBuf::from(std::fs::read_to_string(&profile_file).unwrap());
    assert!(profile.is_dir());
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    wait_dead(pid).await;
    wait_profile_removed(&profile).await;
}

#[cfg(unix)]
#[tokio::test]
async fn reaped_child_cannot_acquire_group_ownership_or_keep_its_profile() {
    let profile = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let saved = profile.path().to_owned();
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg("exit 0").kill_on_drop(true);
    configure_group(&mut command);
    let mut child = command.spawn().unwrap();
    assert!(child.wait().await.unwrap().success());
    assert!(child.id().is_none());
    let mut owned = OwnedChild::new(Some(profile)).unwrap();
    let error = owned.attach(child).err();
    owned.cleanup().await.unwrap();
    assert_eq!(error.as_deref(), Some("sidecar: process ID unavailable"));
    assert!(
        !saved.exists(),
        "failed attachment must release its profile"
    );
}

#[cfg(unix)]
#[test]
fn dropping_owned_child_outside_runtime_reaps_before_removing_profile() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (owned, profile_path, pid) = runtime.block_on(async {
        let profile = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
        let path = profile.path().to_owned();
        let mut command = Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        configure_group(&mut command);
        let child = command.spawn().unwrap();
        let pid = i32::try_from(child.id().unwrap()).unwrap();
        let mut owned = OwnedChild::new(Some(profile)).unwrap();
        owned.attach(child).unwrap();
        (owned, path, pid)
    });
    assert!(tokio::runtime::Handle::try_current().is_err());
    assert!(profile_path.is_dir());
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    drop(owned);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while profile_path.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !profile_path.exists(),
        "fallback reaper must release the profile"
    );
    let probe = unsafe { libc::kill(pid, 0) };
    let probe_error = std::io::Error::last_os_error().raw_os_error();
    assert_eq!(probe, -1, "profile cleanup must follow process retirement");
    assert_eq!(probe_error, Some(libc::ESRCH));
    let mut status = 0;
    let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    let wait_error = std::io::Error::last_os_error().raw_os_error();
    assert_eq!(
        waited, -1,
        "the fallback thread must already have reaped the child"
    );
    assert_eq!(wait_error, Some(libc::ECHILD));
    drop(runtime);
}

use super::*;

fn registry_profile() -> crate::browser_profile::BrowserProfileV1 {
    let base = crate::fingerprint::default_profile();
    let identity = crate::browser_profile::resolve_identity(&base, None, None).unwrap();
    crate::browser_profile::BrowserProfileV1::build(
        &base,
        &identity,
        &std::collections::BTreeMap::new(),
        None,
        None,
    )
    .unwrap()
}

#[test]
fn explicit_profile_capability_preserves_byo_envelope_and_validates_before_spawn() {
    let challenge = Challenge::new(super::super::Vendor::Cloudflare, URL);
    let context = SolveContext {
        user_agent: String::new(),
        proxy: None,
    };
    let (legacy, bytes) = profiled_request(&challenge, &context, None).unwrap();
    assert!(legacy.profile.is_none());
    let old: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(old.get("profile").is_none());
    assert!(old.get("userAgent").is_none());
    let p = registry_profile();
    let solver = BrowserSolver::with_profile("not executed".into(), p.clone()).unwrap();
    assert!(solver.profile.is_some());
    assert_eq!(solver.browser_command(), Some("not executed"));
    assert_eq!(LegacyOnly.browser_command(), None);
    let (request, bytes) = profiled_request(&challenge, &context, Some(&p)).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["profile"]["version"], 1);
    assert_eq!(request.user_agent.as_deref(), Some(p.user_agent.as_str()));
    assert_eq!(value["userAgent"], p.user_agent);
    let mut invalid = p.clone();
    invalid.version = 2;
    assert!(BrowserSolver::with_profile("not executed".into(), invalid).is_err());
    let conflict = SolveContext {
        user_agent: "conflicting".into(),
        proxy: None,
    };
    assert!(profiled_request(&challenge, &conflict, Some(&p)).is_err());
    assert!(BrowserSolver::new("not executed".into()).profile.is_none());
}

#[test]
fn managed_profile_report_is_owned_per_call_and_never_certifies_whole_parity() {
    let mut response = managed_response();
    response["identity"]["profileApplication"] = json!({"version":1,"certified":false,
        "requested":{"userAgent":"requested"},"applied":{"userAgent":"requested"},"observed":{"userAgent":"requested"},
        "unsupported":["deviceMemory"],"mismatched":[],"unavailable":["userAgentData.highEntropy"]});
    assert!(profile_report(&response, false).unwrap().is_none());
    let report = profile_report(&response, true).unwrap().unwrap();
    assert_eq!(report.browser_major, 159);
    assert_eq!(report.native_major, 158);
    assert!(!report.profile_match);
    assert_eq!(report.details["profileApplication"]["certified"], false);
    for change in [
        "legacy",
        "missing",
        "version",
        "certified",
        "not-object",
        "identity",
        "large",
    ] {
        let mut bad = response.clone();
        match change {
            "legacy" => {
                bad.as_object_mut().unwrap().remove("protocol");
            }
            "missing" => {
                bad["identity"]
                    .as_object_mut()
                    .unwrap()
                    .remove("profileApplication");
            }
            "version" => bad["identity"]["profileApplication"]["version"] = json!(2),
            "certified" => bad["identity"]["profileApplication"]["certified"] = json!(true),
            "not-object" => bad["identity"]["profileApplication"] = json!(["not a field report"]),
            "identity" => bad["identity"]["browserMajor"] = json!("not a number"),
            _ => bad["identity"]["profileApplication"]["oversize"] = json!("x".repeat(32769)),
        }
        assert!(profile_report(&bad, true).is_err(), "{change}");
    }
    let mut noidentity = response;
    noidentity.as_object_mut().unwrap().remove("identity");
    assert!(profile_report(&noidentity, true).is_err());
}
use crate::challenge::{ChallengeSolver, FallbackSolver, Vendor};
use crate::cookies::Cookie;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const NOW: f64 = 100_000.0;
const URL: &str = "https://x.test/account/page";

fn req(url: &str) -> SidecarRequest {
    SidecarRequest::new(url)
}

fn record(name: &str, path: &str, expires: f64) -> Value {
    json!({"name":name,"value":"browser-issued","domain":"x.test","path":path,
        "expires":expires,"secure":true,"httpOnly":true,"sameSite":"Lax","hostOnly":true})
}

fn managed_response() -> Value {
    json!({"protocol":"managed-legacy-v1","status":200,"finalUrl":URL,
        "cookies":{"sid":"ignored-flat-copy"},"cookieRecords":[record("sid","/account",145.5)],
        "headers":{"user-agent":"Chrome/159"},"ttlMs":null,
        "identity":{"browserVersion":"159.0.1.2","browserMajor":159,"nativeMajor":158,"profileMatch":false},
        "evidence":{"navigation":true,"challengePresent":false,"cookieCount":1}})
}

fn check(json: &Value) -> Result<ScopedToken, SolveError> {
    parse_response(json, &req(URL), NOW)
}

#[test]
fn legacy_maps_remain_supported_without_inventing_full_scope() {
    let token = check(&json!({"cookies":{"datadome":"DD"},"headers":{"x-kpsdk-ct":"K"}})).unwrap();
    assert_eq!(token.token.cookies, vec![("datadome".into(), "DD".into())]);
    assert_eq!(token.token.headers, vec![("x-kpsdk-ct".into(), "K".into())]);
    assert_eq!(token.token.ttl, Duration::from_secs(1800));
    assert!(token.cookie_records.is_none());
    let cookie_only = check(&json!({"cookies":{"sid":"abc"},"ttlMs":1200.5})).unwrap();
    assert_eq!(cookie_only.token.ttl, Duration::from_micros(1_200_500));
    let header_only = check(&json!({"headers":{"x-kpsdk-ct":"server-token"}})).unwrap();
    assert!(header_only.token.cookies.is_empty());
    assert!(header_only.cookie_records.is_none());
}

#[test]
fn identity_headers_alone_are_not_credentials() {
    for value in [
        json!({}),
        json!({"cookies":{},"headers":{}}),
        json!({"headers":{"user-agent":"Chrome/159"}}),
        json!({"headers":{"Accept":"text/html","Accept-Language":"en-US","User-Agent":"Chrome/159"}}),
    ] {
        assert!(check(&value)
            .unwrap_err()
            .to_string()
            .contains("no credential"));
    }
}

#[test]
fn malformed_or_oversized_legacy_maps_are_rejected_atomically() {
    for value in [
        json!({"cookies":[]}),
        json!({"cookies":null}),
        json!({"cookies":{"sid":false}}),
        json!({"headers":{"x-token":null}}),
        json!({"cookies":{"":"sid"}}),
        json!({"cookies":{"a b":"sid"}}),
        json!({"cookies":{"sid":"secret\r\nInjected:value"}}),
        json!({"cookies":{"sid":"a;b"}}),
        json!({"cookies":{"sid":"λ"}}),
        json!({"cookies":{"sid":"x".repeat(4097)}}),
    ] {
        let error = check(&value).unwrap_err().to_string();
        assert!(!error.contains("secret"));
    }
    let cookies = (0..513)
        .map(|index| (format!("c{index}"), json!("v")))
        .collect::<serde_json::Map<_, _>>();
    assert!(check(&json!({"cookies":cookies})).is_err());
    let headers = (0..65)
        .map(|index| (format!("x-{index}"), json!("v")))
        .collect::<serde_json::Map<_, _>>();
    assert!(check(&json!({"headers":headers})).is_err());
}

#[test]
fn legacy_headers_reject_injection_protected_hops_and_case_duplicates() {
    for header in [
        "Host",
        "Cookie",
        "Set-Cookie",
        "Connection",
        "Content-Length",
        "Transfer-Encoding",
        "Proxy-Authorization",
        "Proxy-Authenticate",
        "Upgrade",
        "TE",
        "Trailer",
        "Keep-Alive",
        "sec-fetch-site",
        "proxy-custom",
    ] {
        assert!(
            validate_headers(&[(header.into(), "private".into())]).is_err(),
            "{header}"
        );
    }
    for (name, value) in [
        ("", "v"),
        ("bad name", "v"),
        ("x-token", ""),
        ("x-token", "v\r\nx:bad"),
        ("x-token", "λ"),
    ] {
        assert!(validate_headers(&[(name.into(), value.into())]).is_err());
    }
    assert!(validate_headers(&[("x".repeat(129), "v".into())]).is_err());
    assert!(validate_headers(&[("x-token".into(), "v".repeat(8193))]).is_err());
    assert!(validate_headers(&[
        ("X-Token".into(), "v".into()),
        ("x-token".into(), "v".into())
    ])
    .is_err());
    assert!(validate_headers(&[("x-kpsdk-ct".into(), "real-token".into())]).is_ok());
}

#[test]
fn legacy_ttl_is_finite_positive_and_conservatively_capped() {
    for ttl in [
        json!(0),
        json!(-1),
        json!(false),
        json!("1000"),
        json!(1e-100),
    ] {
        assert!(check(&json!({"cookies":{"sid":"v"},"ttlMs":ttl})).is_err());
    }
    assert_eq!(declared_ttl(&json!({})).unwrap(), MAX_TTL_MS);
    assert_eq!(declared_ttl(&json!({"ttlMs":null})).unwrap(), MAX_TTL_MS);
    assert_eq!(
        declared_ttl(&json!({"ttlMs":9_999_999})).unwrap(),
        MAX_TTL_MS
    );
    assert!(duration(f64::NAN).is_err());
    assert!(duration(-1.0).is_err());
    assert!(duration(0.0).is_err());
}

#[test]
fn managed_records_keep_real_expiry_flags_and_original_path_projection() {
    let value = managed_response();
    let scoped = check(&value).unwrap();
    assert_eq!(
        scoped.token.cookies,
        vec![("sid".into(), "browser-issued".into())]
    );
    assert_eq!(scoped.token.ttl, Duration::from_millis(45_500));
    assert_eq!(
        scoped.token.headers,
        vec![("user-agent".into(), "Chrome/159".into())]
    );
    let records = scoped.cookie_records.unwrap();
    assert_eq!(records.len(), 1);
    let cookie = &records[0];
    assert_eq!(cookie.expires_at, 145_500.0);
    assert_eq!(cookie.path, "/account");
    assert!(cookie.host_only && cookie.secure && cookie.http_only);
    assert_eq!(cookie.same_site, "lax");
    assert_eq!(cookie.domain, "x.test");
    assert!(!cookie.value.contains("ignored-flat"));
}

#[test]
fn managed_keeps_all_valid_scope_but_legacy_projection_sends_only_eligible() {
    let mut value = managed_response();
    value["cookieRecords"] = json!([
        record("here", "/account", 300.25),
        record("other", "/private", 130.0),
        record("session", "/", -1.0)
    ]);
    value["evidence"]["cookieCount"] = json!(3);
    let scoped = check(&value).unwrap();
    assert_eq!(scoped.cookie_records.as_ref().unwrap().len(), 3);
    assert_eq!(
        scoped.token.cookies,
        vec![
            ("here".into(), "browser-issued".into()),
            ("session".into(), "browser-issued".into())
        ]
    );
    assert_eq!(scoped.token.ttl, Duration::from_millis(200_250));
    let mut jar = CookieJar::new();
    jar.import_cookies(scoped.cookie_records.unwrap(), NOW)
        .unwrap();
    assert!(jar
        .cookie_header("https://x.test/private/page", NOW)
        .contains("other="));
    assert!(!jar
        .cookie_header("https://foreign.test/", NOW)
        .contains("browser-issued"));
}

#[test]
fn session_cookie_expiry_stays_infinite_in_full_records() {
    let mut value = managed_response();
    value["cookieRecords"][0]["expires"] = json!(-1.0);
    let scoped = check(&value).unwrap();
    assert_eq!(scoped.cookie_records.unwrap()[0].expires_at, f64::INFINITY);
    assert_eq!(scoped.token.ttl, Duration::from_secs(1800));
    value["ttlMs"] = json!(5_000);
    let capped = check(&value).unwrap();
    assert_eq!(capped.cookie_records.unwrap()[0].expires_at, f64::INFINITY);
    assert_eq!(capped.token.ttl, Duration::from_secs(5));
}

#[test]
fn explicit_lifetime_never_extends_browser_cookie_expiry() {
    let mut value = managed_response();
    value["ttlMs"] = json!(1_000_000);
    assert_eq!(
        check(&value).unwrap().token.ttl,
        Duration::from_millis(45_500)
    );
    value["ttlMs"] = json!(1_500);
    assert_eq!(
        check(&value).unwrap().token.ttl,
        Duration::from_millis(1_500)
    );
}

#[test]
fn empty_expired_unrelated_path_and_failed_navigation_are_not_success() {
    let mut cases = Vec::new();
    let mut empty = managed_response();
    empty["cookieRecords"] = json!([]);
    empty["evidence"]["cookieCount"] = json!(0);
    cases.push(empty);
    let mut expired = managed_response();
    expired["cookieRecords"][0]["expires"] = json!(99.0);
    cases.push(expired);
    let mut other = managed_response();
    other["cookieRecords"][0]["path"] = json!("/private");
    cases.push(other);
    let mut denied = managed_response();
    denied["status"] = json!(403);
    cases.push(denied);
    let mut challenge = managed_response();
    challenge["evidence"]["challengePresent"] = json!(true);
    cases.push(challenge);
    let mut not_navigated = managed_response();
    not_navigated["evidence"]["navigation"] = json!(false);
    cases.push(not_navigated);
    let mut cross_origin = managed_response();
    cross_origin["finalUrl"] = json!("https://else.test/account");
    cases.push(cross_origin);
    for case in cases {
        assert!(check(&case).is_err(), "{case}");
    }
}

#[test]
fn managed_invalid_domains_prefixes_flags_and_metadata_are_rejected() {
    let mutations = [
        ("domain", json!("foreign.test")),
        ("domain", json!("test")),
        ("expires", json!(-2)),
        ("name", json!("__Host-sid")),
        ("sameSite", json!("unknown")),
        ("secure", json!(false)),
        ("value", json!("private\r\n")),
        ("path", json!("bad")),
    ];
    for (key, bad) in mutations {
        let mut value = managed_response();
        value["cookieRecords"][0][key] = bad;
        // A normal cookie is allowed to be non-Secure; use a Secure prefix for this case.
        if key == "secure" {
            value["cookieRecords"][0]["name"] = json!("__Secure-sid");
        }
        assert!(check(&value).is_err(), "{value}");
    }
    let mut duplicate = managed_response();
    duplicate["cookieRecords"] = json!([
        record("sid", "/account", 145.5),
        record("sid", "/account", 145.5)
    ]);
    duplicate["evidence"]["cookieCount"] = json!(2);
    assert!(check(&duplicate).is_err());
    let mut missing = managed_response();
    missing.as_object_mut().unwrap().remove("cookieRecords");
    assert!(check(&missing).is_err());
    let mut bad_type = managed_response();
    bad_type["cookieRecords"] = json!({});
    assert!(check(&bad_type).is_err());
    let mut count = managed_response();
    count["evidence"]["cookieCount"] = json!(9);
    assert!(check(&count).is_err());
    let mut identity = managed_response();
    identity["identity"]["profileMatch"] = json!(true);
    assert!(check(&identity).is_err());
    let mut headers = managed_response();
    headers["headers"] = json!({"Host":"forged.test"});
    assert!(check(&headers).is_err());
}

#[test]
fn unsupported_protocol_and_invalid_clocks_never_fall_back_to_flat_map() {
    for value in [
        json!(null),
        json!([]),
        json!({"protocol":"other","cookies":{"sid":"v"}}),
        json!({"protocol":null,"cookies":{"sid":"v"}}),
        json!({"cookieRecords":[],"cookies":{"sid":"v"}}),
    ] {
        assert!(check(&value).is_err());
    }
    for now in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(parse_response(&json!({"cookies":{"sid":"v"}}), &req(URL), now).is_err());
    }
    assert_eq!(
        now_ms(UNIX_EPOCH + Duration::from_millis(12_345)).unwrap(),
        12_345.0
    );
    assert!(now_ms(UNIX_EPOCH - Duration::from_secs(1)).is_err());
}

#[test]
fn original_command_contract_keeps_identity_and_proxy_without_version() {
    let challenge = Challenge::new(Vendor::DataDome, URL);
    let context = SolveContext {
        user_agent: "Chrome/158".into(),
        proxy: Some("http://user:pass@localhost:1080".into()),
    };
    let (validated, bytes) = request(&challenge, &context).unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["url"], URL);
    assert_eq!(json["vendor"], "datadome");
    assert_eq!(json["userAgent"], "Chrome/158");
    assert_eq!(json["proxy"], "http://user:pass@localhost:1080");
    assert!(json.get("version").is_none());
    assert_eq!(validated.user_agent.as_deref(), Some("Chrome/158"));
    assert!(request(&Challenge::new(Vendor::Akamai, "file:///private"), &context).is_err());
    let (empty, _) = request(&challenge, &SolveContext::default()).unwrap();
    assert!(empty.user_agent.is_none());
}

#[test]
fn configured_shell_command_is_passed_as_one_host_owned_argument() {
    let spec = command("echo ordinary-host-command");
    #[cfg(unix)]
    {
        assert_eq!(spec.program, std::path::PathBuf::from("sh"));
        assert_eq!(
            spec.args,
            vec![
                std::ffi::OsString::from("-c"),
                std::ffi::OsString::from("echo ordinary-host-command")
            ]
        );
    }
    #[cfg(windows)]
    {
        assert_eq!(spec.program, std::path::PathBuf::from("cmd.exe"));
        assert_eq!(spec.args.len(), 4);
        assert_eq!(spec.args.last().unwrap(), "echo ordinary-host-command");
    }
}

struct LegacyOnly;

#[async_trait::async_trait]
impl ChallengeSolver for LegacyOnly {
    async fn solve(&self, _: &Challenge, _: &SolveContext) -> Result<SolvedToken, SolveError> {
        Ok(SolvedToken {
            cookies: vec![("old".into(), "v".into())],
            headers: vec![],
            ttl: Duration::from_secs(3),
        })
    }
    fn name(&self) -> &'static str {
        "legacy-fixture"
    }
}

struct ScopedFixture {
    outcome: Option<ScopedToken>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl ChallengeSolver for ScopedFixture {
    async fn solve(&self, _: &Challenge, _: &SolveContext) -> Result<SolvedToken, SolveError> {
        self.outcome
            .clone()
            .map(|scoped| scoped.token)
            .ok_or(SolveError::NotConfigured)
    }
    async fn solve_scoped(
        &self,
        _: &Challenge,
        _: &SolveContext,
    ) -> Result<ScopedToken, SolveError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.outcome.clone().ok_or(SolveError::NotConfigured)
    }
    fn name(&self) -> &'static str {
        "scoped-fixture"
    }
}

fn scoped_fixture() -> ScopedToken {
    ScopedToken {
        token: SolvedToken {
            cookies: vec![("sid".into(), "v".into())],
            headers: vec![],
            ttl: Duration::from_secs(1),
        },
        cookie_records: Some(vec![Cookie {
            name: "sid".into(),
            value: "v".into(),
            domain: "x.test".into(),
            host_only: true,
            path: "/account".into(),
            secure: true,
            http_only: true,
            same_site: "strict".into(),
            expires_at: 123_456.75,
        }]),
    }
}

#[tokio::test]
async fn default_scoped_method_keeps_all_existing_providers_compatible() {
    let scoped = LegacyOnly
        .solve_scoped(
            &Challenge::new(Vendor::Akamai, URL),
            &SolveContext::default(),
        )
        .await
        .unwrap();
    assert!(scoped.cookie_records.is_none());
    assert_eq!(scoped.token.cookies, vec![("old".into(), "v".into())]);
}

#[tokio::test]
async fn fallback_preserves_scoped_metadata_from_primary_and_fallback() {
    for primary_success in [true, false] {
        let a = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(AtomicUsize::new(0));
        let solver = FallbackSolver::new(
            Box::new(ScopedFixture {
                outcome: primary_success.then(scoped_fixture),
                calls: a.clone(),
            }),
            Box::new(ScopedFixture {
                outcome: Some(scoped_fixture()),
                calls: b.clone(),
            }),
        );
        let scoped = solver
            .solve_scoped(
                &Challenge::new(Vendor::Akamai, URL),
                &SolveContext::default(),
            )
            .await
            .unwrap();
        assert_eq!(a.load(Ordering::SeqCst), 1);
        assert_eq!(b.load(Ordering::SeqCst), usize::from(!primary_success));
        let records = scoped.cookie_records.unwrap();
        assert_eq!(records[0].expires_at, 123_456.75);
        assert_eq!(records[0].path, "/account");
        assert!(records[0].secure && records[0].http_only && records[0].host_only);
    }
}

#[tokio::test]
async fn fallback_propagates_failure_when_both_scoped_providers_fail() {
    let solver = FallbackSolver::new(
        Box::new(ScopedFixture {
            outcome: None,
            calls: Arc::new(AtomicUsize::new(0)),
        }),
        Box::new(ScopedFixture {
            outcome: None,
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    assert!(matches!(
        solver
            .solve_scoped(
                &Challenge::new(Vendor::Akamai, URL),
                &SolveContext::default()
            )
            .await,
        Err(SolveError::NotConfigured)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn real_legacy_process_reads_eof_and_returns_compatible_cookie_map() {
    let solver=BrowserSolver::new("cat >/dev/null; printf '%s' '{\"cookies\":{\"datadome\":\"DD\"},\"headers\":{\"x-kpsdk-ct\":\"K\"}}'".into());
    let token = solver
        .solve(
            &Challenge::new(Vendor::DataDome, URL),
            &SolveContext::default(),
        )
        .await
        .unwrap();
    assert_eq!(token.cookies, vec![("datadome".into(), "DD".into())]);
    assert_eq!(token.headers, vec![("x-kpsdk-ct".into(), "K".into())]);
}

#[cfg(unix)]
#[tokio::test]
async fn failed_and_malformed_process_output_never_echoes_secrets() {
    for cmd in [
        "printf 'SECRET-CREDENTIAL' >&2; exit 7",
        "cat >/dev/null; printf SECRET-JSON",
    ] {
        let error = BrowserSolver::new(cmd.into())
            .solve_scoped(
                &Challenge::new(Vendor::DataDome, URL),
                &SolveContext::default(),
            )
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("SECRET"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn process_deadline_and_pipe_caps_use_the_owned_bounded_runner() {
    let challenge = Challenge::new(Vendor::DataDome, URL);
    let context = SolveContext::default();
    let limits = RunLimits {
        timeout: Duration::from_millis(20),
        max_stdout: 64,
        max_stderr: 64,
    };
    let hanging = BrowserSolver::new("cat >/dev/null; sleep 30".into());
    let error = solve_with_limits(&hanging, &challenge, &context, limits)
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("SECRET"));
    for cmd in [
        "cat >/dev/null; printf '%0200d' 1",
        "cat >/dev/null; printf '%0200d' 1 >&2",
    ] {
        let noisy = BrowserSolver::new(cmd.into());
        assert!(solve_with_limits(
            &noisy,
            &challenge,
            &context,
            RunLimits {
                timeout: Duration::from_secs(2),
                ..limits
            }
        )
        .await
        .is_err());
    }
}

#[cfg(unix)]
struct FixtureDir(std::path::PathBuf);

#[cfg(unix)]
impl FixtureDir {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "surf-legacy-{}-{unique}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
    fn file(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

#[cfg(unix)]
impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
#[tokio::test]
async fn one_managed_legacy_call_keeps_scope_and_sends_original_contract() {
    let dir = FixtureDir::new();
    let input = dir.file("input");
    let count = dir.file("count");
    let body = managed_response().to_string();
    let script = format!(
        "cat > {}; printf 'run\\n' >> {}; printf '%s' {}",
        quoted(input.to_str().unwrap()),
        quoted(count.to_str().unwrap()),
        quoted(&body)
    );
    let solver = BrowserSolver::new(script);
    let token = solver
        .solve_scoped(
            &Challenge::new(Vendor::DataDome, URL),
            &SolveContext {
                user_agent: "Chrome/158".into(),
                proxy: None,
            },
        )
        .await;
    // Fixture expiry must use current time for this real subprocess path.
    assert!(
        token.is_err(),
        "the fixed pure-test expiry must remain expired at runtime"
    );
    assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\n");
    let request: Value = serde_json::from_str(&std::fs::read_to_string(input).unwrap()).unwrap();
    assert_eq!(request["url"], URL);
    assert_eq!(request["userAgent"], "Chrome/158");
    assert!(request.get("version").is_none());

    let mut live = managed_response();
    live["cookieRecords"][0]["expires"] =
        json!(now_ms(SystemTime::now()).unwrap() / 1000.0 + 120.0);
    let script = format!("cat >/dev/null; printf '%s' {}", quoted(&live.to_string()));
    let scoped = BrowserSolver::new(script)
        .solve_scoped(
            &Challenge::new(Vendor::DataDome, URL),
            &SolveContext::default(),
        )
        .await
        .unwrap();
    assert_eq!(scoped.cookie_records.unwrap()[0].path, "/account");
    assert!(scoped.token.ttl <= Duration::from_secs(120));
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_managed_process_receives_profile_and_returns_owned_observations() {
    // Protocol fixture only. This is not browser acceptance.
    let dir = FixtureDir::new();
    let input = dir.file("profile-input");
    let profile = registry_profile();
    let mut response = managed_response();
    response["cookieRecords"][0]["expires"] = json!(4_102_444_800.125_f64);
    response["headers"]["user-agent"] = json!(profile.user_agent);
    response["identity"]["profileApplication"] = json!({
        "version":1,"certified":false,"requested":{"userAgent":profile.user_agent},
        "applied":{"userAgent":profile.user_agent},"observed":{"userAgent":profile.user_agent},
        "unsupported":[],"mismatched":[],"unavailable":["userAgentData.highEntropy"]
    });
    let cmd = format!(
        "cat > {}; printf '%s' {}",
        quoted(input.to_str().unwrap()),
        quoted(&response.to_string())
    );
    let report = BrowserSolver::with_profile(cmd, profile.clone())
        .unwrap()
        .solve_profiled(
            &Challenge::new(Vendor::DataDome, URL),
            &SolveContext::default(),
        )
        .await
        .unwrap();
    let wire: Value = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    assert_eq!(wire["profile"], serde_json::to_value(&profile).unwrap());
    assert_eq!(wire["userAgent"], profile.user_agent);
    assert!(wire.get("version").is_none());
    assert_eq!(
        report.scoped.cookie_records.unwrap()[0].expires_at,
        4_102_444_800_125.0
    );
    let identity = report.identity.unwrap();
    assert_eq!(identity.browser_major, 159);
    assert_eq!(identity.native_major, 158);
    assert!(!identity.profile_match);
    assert_eq!(identity.details["profileApplication"]["certified"], false);
    assert_eq!(
        identity.details["profileApplication"]["observed"]["userAgent"],
        profile.user_agent
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_reaps_the_configured_process_and_removes_owned_profile() {
    let dir = FixtureDir::new();
    let pid_file = dir.file("pid");
    let root_file = dir.file("root");
    let script=format!("cat >/dev/null; printf '%s' \"$$\" > {}; printf '%s' \"$TURBO_SURF_SIDECAR_PROFILE_ROOT\" > {}; exec sleep 30",quoted(pid_file.to_str().unwrap()),quoted(root_file.to_str().unwrap()));
    let running = tokio::spawn(async move {
        BrowserSolver::new(script)
            .solve_scoped(
                &Challenge::new(Vendor::DataDome, URL),
                &SolveContext::default(),
            )
            .await
    });
    let (pid, profile) = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let (Ok(pid), Ok(root)) = (
                std::fs::read_to_string(&pid_file),
                std::fs::read_to_string(&root_file),
            ) {
                if let Ok(pid) = pid.parse::<i32>() {
                    if !root.is_empty() {
                        break (pid, std::path::PathBuf::from(root));
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("configured sidecar must start and receive its owned profile");
    assert!(pid > 0);
    assert!(profile.is_absolute());
    assert!(profile.is_dir());
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(3), async {
        while unsafe { libc::kill(pid, 0) } == 0 || profile.exists() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("cancellation must reap the exact child and remove its private profile");
}

#[test]
fn default_context_omits_optional_user_agent_on_legacy_wire() {
    let (_, bytes) = request(
        &Challenge::new(Vendor::DataDome, URL),
        &SolveContext::default(),
    )
    .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value.get("userAgent").is_none());
    assert_eq!(value["url"], URL);
    assert!(value.get("version").is_none());
}

#[tokio::test]
async fn legacy_fallback_solve_keeps_primary_and_fallback_result_semantics() {
    for primary_success in [true, false] {
        let mut primary = scoped_fixture();
        primary.token.cookies = vec![("primary".into(), "first".into())];
        let mut fallback = scoped_fixture();
        fallback.token.cookies = vec![("fallback".into(), "second".into())];
        let solver = FallbackSolver::new(
            Box::new(ScopedFixture {
                outcome: primary_success.then_some(primary),
                calls: Arc::new(AtomicUsize::new(0)),
            }),
            Box::new(ScopedFixture {
                outcome: Some(fallback),
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        let token = solver
            .solve(
                &Challenge::new(Vendor::DataDome, URL),
                &SolveContext::default(),
            )
            .await
            .unwrap();
        let expected = if primary_success {
            ("primary", "first")
        } else {
            ("fallback", "second")
        };
        assert_eq!(token.cookies, vec![(expected.0.into(), expected.1.into())]);
        assert_eq!(token.ttl, Duration::from_secs(1));
    }
}

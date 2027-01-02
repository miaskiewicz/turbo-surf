//! Opt-in managed browser provisioning and verified session cookie handoff.
use crate::{json, Session, Value};

/// Honest list of the overrides the managed sidecar injects as the first
/// script on every page it opens. Kept in step with `ANTI_AUTOMATION_SCRIPT`
/// in `sidecar_assets/managed.mjs`.
pub(super) const MANUAL_INJECTIONS: &[&str] = &[
    "navigator.webdriver=undefined",
    "cdc_* driver globals removed",
    "window.chrome.runtime placeholder",
];
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turbo_surf_core::browser_install::{self, InstallOptions, InstalledBrowser};
use turbo_surf_core::browser_sidecar::{
    self, CommandSpec, RunLimits, SidecarCookie, SidecarRequest,
};
use turbo_surf_core::net::{fetch_html, FetchOptions};
use turbo_surf_core::request_context::RequestContext;
use turbo_surf_page::strategy::{self, Response};

#[derive(Clone)]
struct Managed {
    browser: InstalledBrowser,
    node: PathBuf,
    script: PathBuf,
    headless: bool,
    certified_parity: bool,
}

#[derive(Clone)]
struct HeaderLease {
    headers: BTreeMap<String, String>,
    expires_at: f64,
}

#[derive(Clone, Default)]
pub(super) struct State {
    managed: Arc<Mutex<Option<Managed>>>,
    headers: BTreeMap<String, HeaderLease>,
}

pub(super) fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}

fn origin(url: &str) -> Result<String, String> {
    if url.len() > 16384 || url.chars().any(char::is_control) || url.contains(char::from(92)) {
        return Err("Browser action URL exceeds bounds or contains invalid characters".into());
    }
    let parsed = url::Url::parse(url).map_err(|_| "Browser action requires an HTTP(S) URL")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("Browser action requires an HTTP(S) URL without credentials".into());
    }
    Ok(parsed.origin().ascii_serialization())
}

impl State {
    pub(super) fn clear_headers(&mut self) {
        self.headers.clear();
    }

    fn admit_origin(&mut self, url: &str, now: f64) -> Result<(), String> {
        let key = origin(url)?;
        self.headers.retain(|_, lease| lease.expires_at > now);
        if self.headers.len() >= 128 && !self.headers.contains_key(&key) {
            return Err("Managed browser supports at most 128 active header origins per session; close_session releases them".into());
        }
        Ok(())
    }

    pub(super) fn headers_for(&self, url: &str, now: f64) -> BTreeMap<String, String> {
        origin(url)
            .ok()
            .and_then(|key| self.headers.get(&key))
            .filter(|lease| lease.expires_at > now)
            .map(|lease| lease.headers.clone())
            .unwrap_or_default()
    }

    /// Copy only origin header leases; the diagnostic owns no managed runtime.
    pub(super) fn diagnostic_header_leases(
        &self,
    ) -> BTreeMap<String, turbo_surf_render::diagnostic_request::OriginHeaderLease> {
        self.headers
            .iter()
            .map(|(origin, lease)| {
                (
                    origin.clone(),
                    turbo_surf_render::diagnostic_request::OriginHeaderLease {
                        headers: lease.headers.clone(),
                        expires_at_ms: lease.expires_at,
                    },
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn configured(&self) -> bool {
        self.managed.lock().is_ok_and(|value| value.is_some())
    }
}

fn bounded_u64(args: &Value, key: &str, default: u64, min: u64, max: u64) -> Result<u64, String> {
    args.get(key).map_or(Ok(default), |value| {
        value
            .as_u64()
            .filter(|value| (min..=max).contains(value))
            .ok_or_else(|| format!("{key} must be an integer from {min} through {max}"))
    })
}

fn boolean(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    args.get(key).map_or(Ok(default), |value| {
        value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean"))
    })
}

fn command_line(argv: &[String], windows: bool) -> String {
    if windows {
        use base64::Engine;
        let script = format!(
            "& {}",
            argv.iter()
                .map(|arg| format!("'{}'", arg.replace(char::from(39), "''")))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        return format!(
            "powershell -NoProfile -NonInteractive -EncodedCommand {}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
    }
    argv.iter()
        .map(|arg| format!("'{}'", arg.replace(char::from(39), "'\"'\"'")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn cache_root() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("TURBO_SURF_BROWSER_CACHE") {
        return Ok(PathBuf::from(path));
    }
    #[cfg(target_os = "windows")]
    let root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".cache")));
    root.map(|path| path.join("turbo-surf/browser-sidecar"))
        .ok_or_else(|| "No browser cache root; configure TURBO_SURF_BROWSER_CACHE".into())
}

fn host_admission(session: &Session) -> Result<(), String> {
    turbo_surf_core::proxy_config::check().map_err(str::to_owned)?;
    if turbo_surf_core::network_policy::configured()
        || session
            .client_hints
            .network_conditions()
            .access()
            .domain_restricted()
    {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    if session.client_hints.network_conditions().is_offline() {
        return Err("External browser sidecars are disabled while offline".into());
    }
    Ok(())
}

fn startup_report(bytes: &[u8], expected_version: &str) -> Result<Value, String> {
    let report: Value =
        serde_json::from_slice(bytes).map_err(|_| "Invalid browser startup report")?;
    if report["version"] != 1
        || report["health"] != true
        || report["browserVersion"] != expected_version
        || report["sandboxRequested"] != true
        || !report["diagnostics"].is_object()
    {
        return Err(
            "Browser startup did not verify the installed version and sandbox request".into(),
        );
    }
    Ok(report)
}

async fn verify_startup(command: &CommandSpec, expected_version: &str) -> Result<Value, String> {
    let input = br#"{"version":1,"action":"health","timeoutMs":30000}"#;
    let output = browser_sidecar::run_legacy_raw(
        command,
        input,
        RunLimits {
            timeout: Duration::from_secs(30),
            max_stdout: 65536,
            max_stderr: 16384,
        },
    )
    .await?;
    if !output.status.success() {
        return Err("Managed browser startup failed".into());
    }
    startup_report(&output.stdout, expected_version)
}

/// Report whether the session already has a provisioned managed browser, and
/// what it reports — useful before deciding whether to pay for a new
/// `provision_browser_sidecar` download. Never starts a download or a task.
pub(super) fn inspect(session: &Session, args: &Value) -> Result<Value, String> {
    if !args.is_object() {
        return Err("inspect_browser_sidecar: arguments must be an object".into());
    }
    for key in ["target", "frame", "document_generation", "ref"] {
        if args.get(key).is_some() {
            return Err("Browser inspection is session-wide; omit document addresses".into());
        }
    }
    let managed = session
        .sidecar
        .managed
        .lock()
        .map_err(|_| "Browser registration lock is unavailable")?
        .clone();
    let Some(managed) = managed else {
        return Ok(json!({
            "provisioned": false,
            "hardening": {
                "driver": "patchright",
                "certifiedProfileParity": false,
                "manualInjections": false,
                "nativeMajor": turbo_surf_core::browser::DEFAULT_MAJOR,
            },
        }));
    };
    Ok(json!({
        "provisioned": true,
        "version": managed.browser.version,
        "path": managed.browser.path,
        "cached": managed.browser.cached,
        "archiveSha256": managed.browser.archive_sha256,
        "provenance": managed.browser.provenance,
        "headless": managed.headless,
        "hardening": {
            "driver": "patchright",
            "certifiedProfileParity": managed.certified_parity,
            "manualInjections": MANUAL_INJECTIONS,
            "nativeMajor": turbo_surf_core::browser::DEFAULT_MAJOR,
        },
    }))
}

pub(super) fn provision(
    session: &mut Session,
    args: &Value,
    ttl: Option<u64>,
) -> Result<Value, String> {
    host_admission(session)?;
    for key in ["target", "frame", "document_generation", "ref"] {
        if args.get(key).is_some() {
            return Err("Browser provisioning is session-wide; omit document addresses".into());
        }
    }
    let channel = match args.get("channel") {
        None => "stable",
        Some(value) => value.as_str().ok_or("channel must be a string")?,
    };
    if !["stable", "beta", "dev", "canary"].contains(&channel) {
        return Err("channel must be stable, beta, dev or canary".into());
    }
    let force_refresh = boolean(args, "forceRefresh", false)?;
    let headless = boolean(args, "headless", true)?;
    let timeout_ms = bounded_u64(args, "timeoutMs", 600_000, 1, 900_000)?;
    let cache = cache_root()?;
    let options = InstallOptions {
        cache_dir: cache.join("chrome"),
        channel: channel.into(),
        force_refresh,
    };
    let managed = Arc::clone(&session.sidecar.managed);
    let access = session.client_hints.network_conditions().access();
    session.background_tasks.start(ttl, Duration::from_millis(timeout_ms), move |progress| async move {
        turbo_surf_core::network_policy::scope(access, async move {
            let updates = progress.clone();
            let browser = browser_install::ensure(options, move |message| updates.update(message)).await?;
            let runtime = crate::sidecar_runtime::ensure(&cache, |message| progress.update(message)).await?;
            progress.update("Verifying actual sandboxed browser startup");
            let health_command = CommandSpec::new(&runtime.node).arg(&runtime.script)
                .arg("--browser").arg(&browser.path).arg("--headless").arg(if headless {"true"} else {"false"});
            let startup = verify_startup(&health_command,&browser.version).await?;
            if turbo_surf_core::network_policy::configured() {
                return Err("Browser provisioning authority changed before registration".into());
            }
            // The managed health script compares the launched browser's major
            // against the native Chrome registry Surf targets. When they match
            // and the reported user-agent actually names that same Chrome
            // major (the sidecar's own `identity.majorMatch` field), the
            // installed sidecar is on-register for the native wire profile;
            // flip `certifiedProfileParity` to true rather than carrying an
            // unconditional false.
            let certified_parity = startup["identity"]["majorMatch"] == serde_json::Value::Bool(true);
            let command = CommandSpec::new(&runtime.node).arg(&runtime.legacy_script)
                .arg("--browser").arg(&browser.path).arg("--headless").arg(if headless {"true"} else {"false"});
            let argv: Vec<String> = std::iter::once(command.program.to_string_lossy().into_owned())
                .chain(command.args.iter().map(|value| value.to_string_lossy().into_owned())).collect();
            let result = json!({"version":browser.version,"path":browser.path,"command":command_line(&argv,cfg!(windows)),"commandArgv":argv,
                "hardening":{"driver":"patchright","driverVersion":runtime.driver_version,"packageVersion":runtime.package_version,
                    "certifiedProfileParity":certified_parity,
                    "manualInjections":MANUAL_INJECTIONS,
                    "nativeMajor":turbo_surf_core::browser::DEFAULT_MAJOR,
                    "parityEvidence":{"source":"managed-sidecar-health","identity":startup["identity"].clone()}},
                "readiness":startup,"cached":browser.cached && runtime.cached,"archiveSha256":browser.archive_sha256,
                "provenance":browser.provenance,"headless":headless});
            progress.update("Browser and sidecar runtime ready");
            progress.commit_success(result, || {
                *managed.lock().map_err(|_| "Browser registration lock is unavailable")? = Some(Managed {
                    browser, node:runtime.node, script:runtime.script, headless, certified_parity,
                });
                Ok(())
            })
        }).await
    })
}

fn request_cookies(session: &Session, url: &str, now: f64) -> Vec<SidecarCookie> {
    session
        .jar
        .cookies_for(url, now)
        .into_iter()
        .map(|cookie| SidecarCookie {
            name: cookie.name,
            value: cookie.value,
            domain: cookie.domain,
            path: cookie.path,
            expires: if cookie.expires_at.is_infinite() {
                -1.0
            } else {
                cookie.expires_at / 1000.0
            },
            secure: cookie.secure,
            http_only: cookie.http_only,
            same_site: match cookie.same_site.as_str() {
                "strict" => "Strict",
                "none" => "None",
                _ => "Lax",
            }
            .into(),
            host_only: cookie.host_only,
        })
        .collect()
}

fn browser_headers(session: &Session, url: &str) -> Result<BTreeMap<String, String>, String> {
    let wire = session.request_headers_for(url);
    let canonical_agent = wire.contains_key("user-agent");
    let mut headers = BTreeMap::new();
    for (name, value) in wire {
        let key = ["user-agent", "accept", "accept-language"]
            .into_iter()
            .find(|key| name.eq_ignore_ascii_case(key))
            .ok_or("Managed browser does not support origin-bound custom session headers")?;
        if key == "user-agent" && canonical_agent && name != "user-agent" {
            continue;
        }
        if headers.insert(key.to_owned(), value).is_some() {
            return Err(
                "Managed browser cannot transfer duplicate case-insensitive header names".into(),
            );
        }
    }
    Ok(headers)
}

pub(super) fn profile_snapshot(
    session: &Session,
    url: &str,
) -> Result<turbo_surf_core::browser_profile::BrowserProfileV1, String> {
    origin(url)?;
    let headers = browser_headers(session, url)?;
    profile_with_headers(session, url, &headers)
}

pub(super) struct ManagedProfileSolve {
    pub solver: turbo_surf_core::challenge::BrowserSolver,
    pub context: turbo_surf_core::challenge::SolveContext,
}

/// Only a provisioned host-owned runtime opts into the richer legacy envelope.
pub(super) fn managed_profile_solver(
    session: &Session,
    url: &str,
) -> Result<Option<ManagedProfileSolve>, String> {
    let Some(selected_command) = session
        .solver
        .as_ref()
        .and_then(|solver| solver.browser_command())
    else {
        return Ok(None);
    };
    let managed = session
        .sidecar
        .managed
        .lock()
        .map_err(|_| "Browser registration lock is unavailable")?
        .clone();
    let Some(managed) = managed else {
        return Ok(None);
    };
    let managed_command = managed_browser_command(&managed);
    if selected_command != managed_command {
        return Ok(None);
    }
    let selected_command = selected_command.to_owned();
    host_admission(session)?;
    let profile = profile_snapshot(session, url)?;
    let context = turbo_surf_core::challenge::SolveContext {
        user_agent: profile.user_agent.clone(),
        proxy: std::env::var("TURBO_SURF_PROXY")
            .ok()
            .filter(|value| !value.is_empty()),
    };
    let solver = turbo_surf_core::challenge::BrowserSolver::with_profile(selected_command, profile)
        .map_err(|error| error.to_string())?;
    Ok(Some(ManagedProfileSolve { solver, context }))
}

fn managed_browser_command(managed: &Managed) -> String {
    let argv = vec![
        managed.node.to_string_lossy().into_owned(),
        managed
            .script
            .with_file_name("legacy.mjs")
            .to_string_lossy()
            .into_owned(),
        "--browser".into(),
        managed.browser.path.to_string_lossy().into_owned(),
        "--headless".into(),
        managed.headless.to_string(),
    ];
    command_line(&argv, cfg!(windows))
}

fn profile_with_headers(
    session: &Session,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Result<turbo_surf_core::browser_profile::BrowserProfileV1, String> {
    let registry = session.profile_for(url);
    let identity = turbo_surf_core::browser_profile::resolve_identity(
        &registry,
        session.ua.as_deref(),
        Some(&session.fingerprint),
    )?;
    let locale = session.browsing_storage.identity_locale();
    turbo_surf_core::browser_profile::BrowserProfileV1::build(
        &registry,
        &identity,
        headers,
        Some([session.viewport.width, session.viewport.height]),
        locale.as_deref(),
    )
}

fn sidecar_request(session: &Session, args: &Value, url: &str) -> Result<SidecarRequest, String> {
    origin(url)?;
    let timeout_ms = bounded_u64(args, "timeoutMs", 30_000, 1, 120_000)?;
    let wait_ms = bounded_u64(args, "waitMs", 500, 0, 10_000)?;
    let vendor = args
        .get("vendor")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or("vendor must be a string")
        })
        .transpose()?;
    let mut request = SidecarRequest::new(url);
    request.timeout_ms = timeout_ms;
    request.wait_ms = wait_ms;
    request.vendor = vendor;
    request.proxy = std::env::var("TURBO_SURF_PROXY")
        .ok()
        .filter(|value| !value.is_empty());
    request.cookies = request_cookies(session, url, now_ms());
    request.headers = browser_headers(session, url)?;
    let profile = profile_with_headers(session, url, &request.headers)?;
    request
        .headers
        .insert("user-agent".into(), profile.user_agent.clone());
    request
        .headers
        .insert("accept-language".into(), profile.accept_language.clone());
    request.user_agent = Some(profile.user_agent.clone());
    request.profile = Some(profile);
    request.validate()?;
    Ok(request)
}

fn earned_names(
    before: &[turbo_surf_core::cookies::Cookie],
    after: &[turbo_surf_core::cookies::Cookie],
    now: f64,
) -> Vec<String> {
    after
        .iter()
        .filter(|cookie| cookie.expires_at > now)
        .filter(|cookie| {
            !before.iter().any(|old| {
                old.name == cookie.name
                    && old.domain == cookie.domain
                    && old.path == cookie.path
                    && old.value == cookie.value
                    && old.expires_at == cookie.expires_at
                    && old.secure == cookie.secure
                    && old.http_only == cookie.http_only
                    && old.host_only == cookie.host_only
                    && old.same_site == cookie.same_site
            })
        })
        .map(|cookie| cookie.name.clone())
        .collect()
}

pub(super) async fn mint(session: &mut Session, args: &Value) -> Result<Value, String> {
    host_admission(session)?;
    if session.live.is_some() {
        let mut work = crate::auto_crawl::working_session(session).await?;
        let result = mint_plain(&mut work.session, args).await;
        if result.as_ref().is_ok_and(|value| value["ok"] == true) {
            crate::auto_crawl::finish_work(session, work).await?;
        } else {
            session.requests.extend(work.session.requests);
        }
        return result;
    }
    mint_plain(session, args).await
}

async fn mint_plain(session: &mut Session, args: &Value) -> Result<Value, String> {
    host_admission(session)?;
    let url = args
        .get("url")
        .map_or(Ok(session.url.as_str()), |value| {
            value.as_str().ok_or("url must be a string")
        })?
        .to_owned();
    let request = sidecar_request(session, args, &url)?;
    session.sidecar.admit_origin(&url, now_ms())?;
    let managed = session
        .sidecar
        .managed
        .lock()
        .map_err(|_| "Browser registration lock is unavailable")?
        .clone()
        .ok_or("Browser sidecar is not provisioned; call provision_browser_sidecar first")?;
    let command = CommandSpec::new(&managed.node)
        .arg(&managed.script)
        .arg("--browser")
        .arg(&managed.browser.path)
        .arg("--headless")
        .arg(if managed.headless { "true" } else { "false" });
    let timeout = Duration::from_millis(request.timeout_ms);
    let operation = mint_inner(session, &url, &request, &command, timeout);
    tokio::time::timeout(timeout, operation)
        .await
        .map_err(|_| "Browser mint deadline exceeded".to_owned())?
}

async fn mint_inner(
    session: &mut Session,
    url: &str,
    request: &SidecarRequest,
    command: &CommandSpec,
    timeout: Duration,
) -> Result<Value, String> {
    let response = browser_sidecar::run(
        command,
        request,
        RunLimits {
            timeout,
            ..Default::default()
        },
    )
    .await?;
    let now = now_ms();
    let cookies = browser_sidecar::validated_transfer(request, &response, now)?;
    let before = session.jar.all();
    let earned = earned_names(&before, &cookies, now);
    if earned.is_empty() {
        return Ok(
            json!({"ok":false,"via":"browser","vendor":request.vendor,"reason":"Browser returned no new or refreshed cookie",
            "identity":response.identity,"evidence":response.evidence,"earnedCookies":[]}),
        );
    }
    let mut candidate = session.jar.fork_for_request();
    candidate.import_cookies(cookies.clone(), now)?;
    let mut headers = session.request_headers_for(url);
    headers.extend(response.headers.clone());
    let profile = session.profile_for(url);
    let requested_origin = origin(url)?;
    let replay_policy = |target: &str, _redirect: bool| {
        origin(target).is_ok_and(|target| target == requested_origin)
    };
    let opts = FetchOptions {
        now,
        request_policy: Some(&replay_policy),
        jar: Some(&mut candidate),
        headers: headers.clone(),
        profile: Some(&profile),
        client_hints: Some(&session.client_hints),
        allow_non_html: true,
        context: Some(RequestContext::navigation(Some(url.into()), false)),
        ..Default::default()
    };
    session.requests.push(url.into());
    let replay = fetch_html(url, opts)
        .await
        .map_err(|error| error.to_string())?;
    if origin(&replay.final_url)? != origin(url)? {
        return Err("Native browser-cookie replay left the requested origin".into());
    }
    let names: Vec<String> = candidate
        .cookies_for(&replay.final_url, now_ms())
        .iter()
        .map(|cookie| cookie.name.clone())
        .collect();
    let signals = strategy::inspect(Response {
        url: &replay.final_url,
        status: replay.status,
        headers: &replay.headers,
        cookie_names: &names,
        html: &replay.html,
    })?;
    let accepted = signals.usable();
    let expires_at = cookies
        .iter()
        .filter(|cookie| cookie.expires_at > now)
        .map(|cookie| cookie.expires_at)
        .fold(f64::INFINITY, f64::min);
    let result = json!({"ok":accepted,"via":"browser","vendor":request.vendor,
        "cookies":response.cookies,"headers":response.headers,
        "expires_at":expires_at.is_finite().then_some(expires_at),"earnedCookies":earned,
        "replay":{"status":replay.status,"url":replay.final_url,"usable":accepted},
        "identity":response.identity,"evidence":response.evidence});
    if accepted {
        session.jar.merge_request_changes(candidate);
        session.sidecar.headers.insert(
            origin(url)?,
            HeaderLease {
                headers: response.headers,
                expires_at,
            },
        );
        session.load_response(
            &replay.final_url,
            &replay.html,
            replay.headers,
            turbo_surf_render::DocumentResponseMetadata {
                status: replay.status,
                ..Default::default()
            },
        );
    }
    Ok(result)
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name,description,properties,required) in [
        ("provision_browser_sidecar","Opt into a managed Chrome for Testing download and a pinned browser sidecar. Requires an MCP task; poll tasks/get and tasks/result. Profile parity is reported, never assumed.",
            json!({"channel":{"type":"string","enum":["stable","beta","dev","canary"]},"forceRefresh":{"type":"boolean"},"headless":{"type":"boolean"},"timeoutMs":{"type":"integer","minimum":1,"maximum":900000}}),json!([])),
        ("inspect_browser_sidecar","Report whether the managed browser sidecar is provisioned for this session and what it reports, without starting a download, a task or a browser.",
            json!({}),json!([])),
        ("mint_cookie","Navigate the opted-in browser sidecar, import real scoped server cookies, then verify native replay before committing session state.",
            json!({"url":{"type":"string"},"vendor":{"type":"string"},"timeoutMs":{"type":"integer","minimum":1,"maximum":120000},"waitMs":{"type":"integer","minimum":0,"maximum":10000}}),json!([])),
    ] {
        let mut tool = json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required}});
        if name == "provision_browser_sidecar" {tool["execution"] = json!({"taskSupport":"required"});}
        list.push(tool);
    }
}

#[cfg(test)]
#[path = "sidecar_tools_tests.rs"]
mod tests;

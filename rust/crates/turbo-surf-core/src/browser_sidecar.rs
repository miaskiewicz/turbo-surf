//! Bounded, opt-in browser processes and lossless cookie handoff.
use crate::cookies::Cookie;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use url::Url;

#[path = "browser_sidecar_cleanup.rs"]
mod cleanup;
/// Stop new work before waiting for bounded process cleanup.
pub async fn drain_cleanup() -> Result<(), String> {
    cleanup::drain().await
}
const MAX_COOKIES: usize = 512;
const MAX_REQUEST: usize = 1024 * 1024;

/// The host owns the executable and arguments; no command shell is involved.
#[derive(Clone)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<OsString, OsString>,
}

impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }
    pub fn arg(mut self, value: impl AsRef<OsStr>) -> Self {
        self.args.push(value.as_ref().to_owned());
        self
    }
    pub fn current_dir(mut self, value: impl Into<PathBuf>) -> Self {
        self.cwd = Some(value.into());
        self
    }
    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env
            .insert(key.as_ref().to_owned(), value.as_ref().to_owned());
        self
    }
}

#[derive(Clone, Copy)]
pub struct RunLimits {
    pub timeout: Duration,
    pub max_stdout: usize,
    pub max_stderr: usize,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_stdout: 1024 * 1024,
            max_stderr: 65536,
        }
    }
}

/// Raw capture is also used by host-owned installer commands.
pub struct Captured {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: ExitStatus,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub expires: f64,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: String,
    pub host_only: bool,
}

impl From<&Cookie> for SidecarCookie {
    fn from(cookie: &Cookie) -> Self {
        Self {
            name: cookie.name.clone(),
            value: cookie.value.clone(),
            domain: cookie.domain.clone(),
            path: cookie.path.clone(),
            expires: if cookie.expires_at == f64::INFINITY {
                -1.0
            } else {
                cookie.expires_at / 1000.0
            },
            secure: cookie.secure,
            http_only: cookie.http_only,
            same_site: match cookie.same_site.to_ascii_lowercase().as_str() {
                "strict" => "Strict".into(),
                "lax" => "Lax".into(),
                "none" => "None".into(),
                _ => cookie.same_site.clone(),
            },
            host_only: cookie.host_only,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRequest {
    pub version: u8,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "default_wait")]
    pub wait_ms: u64,
    #[serde(default)]
    pub cookies: Vec<SidecarCookie>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::browser_profile::BrowserProfileV1>,
}

fn default_timeout() -> u64 {
    30_000
}
fn default_wait() -> u64 {
    500
}

impl SidecarRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            version: 1,
            url: url.into(),
            vendor: None,
            user_agent: None,
            proxy: None,
            timeout_ms: default_timeout(),
            wait_ms: default_wait(),
            cookies: Vec::new(),
            headers: BTreeMap::new(),
            profile: None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("sidecar: unsupported protocol version".into());
        }
        let url = http_url(&self.url)?;
        if !(1..=120_000).contains(&self.timeout_ms) || self.wait_ms > 10_000 {
            return Err("sidecar: invalid time budget".into());
        }
        if let Some(value) = &self.user_agent {
            printable(value, 1024, "user agent")?;
        }
        if let Some(value) = &self.vendor {
            printable(value, 128, "vendor")?;
        }
        self.validate_proxy_target(&url)?;
        validate_headers(&self.headers, false)?;
        self.validate_profile()?;
        convert_cookies(&url, &self.cookies)?;
        Ok(())
    }
    fn validate_proxy_target(&self, url: &Url) -> Result<(), String> {
        if let Some(value) = &self.proxy {
            let proxy = validate_proxy(value)?;
            if proxy.scheme() == "socks4" && matches!(url.host(), Some(url::Host::Ipv6(_))) {
                return Err("sidecar: SOCKS4 requires an IPv4 target".into());
            }
        }
        Ok(())
    }

    fn validate_profile(&self) -> Result<(), String> {
        if let Some(profile) = &self.profile {
            profile.validate()?;
            if self
                .user_agent
                .as_ref()
                .is_some_and(|ua| ua != &profile.user_agent)
            {
                return Err("sidecar: profile conflicts with legacy userAgent".into());
            }
            for (name, value) in &self.headers {
                let expected = match name.to_ascii_lowercase().as_str() {
                    "user-agent" => Some(&profile.user_agent),
                    "accept-language" => Some(&profile.accept_language),
                    _ => None,
                };
                if expected.is_some_and(|expected| expected != value) {
                    return Err("sidecar: profile conflicts with identity header".into());
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarIdentity {
    pub browser_version: String,
    pub browser_major: u16,
    #[serde(default)]
    pub requested_user_agent: Option<String>,
    #[serde(default, alias = "userAgent")]
    pub actual_user_agent: Option<String>,
    pub native_major: u16,
    pub profile_match: bool,
    #[serde(flatten)]
    pub details: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarEvidence {
    pub navigation: bool,
    pub challenge_present: bool,
    pub cookie_count: usize,
    #[serde(flatten)]
    pub details: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarResponse {
    pub version: u8,
    pub status: u16,
    pub final_url: String,
    pub cookies: Vec<SidecarCookie>,
    pub headers: BTreeMap<String, String>,
    pub identity: SidecarIdentity,
    pub evidence: SidecarEvidence,
}

fn printable(value: &str, max: usize, field: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > max
        || !value.is_ascii()
        || value.bytes().any(|c| c.is_ascii_control())
    {
        return Err(format!("sidecar: invalid {field}"));
    }
    Ok(())
}

fn http_url(value: &str) -> Result<Url, String> {
    if value.len() > 16384
        || value.trim() != value
        || value.chars().any(char::is_control)
        || value.contains('\\')
    {
        return Err("sidecar: invalid URL".into());
    }
    let url = Url::parse(value).map_err(|_| "sidecar: invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("sidecar: URL must be HTTP(S) without credentials".into());
    }
    Ok(url)
}

fn validate_proxy(value: &str) -> Result<Url, String> {
    crate::proxy_config::validate_value(value).map_err(str::to_owned)?;
    Url::parse(value).map_err(|_| "sidecar: invalid proxy".into())
}

fn header_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
}

fn validate_headers(headers: &BTreeMap<String, String>, returned: bool) -> Result<(), String> {
    if headers.len() > 64 {
        return Err("sidecar: too many headers".into());
    }
    let mut seen = BTreeSet::new();
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if !header_name(name) || name.len() > 128 || !seen.insert(lower.clone()) {
            return Err("sidecar: invalid or duplicate header name".into());
        }
        printable(value, 8192, "header value")?;
        let denied = [
            "host",
            "cookie",
            "set-cookie",
            "connection",
            "content-length",
            "transfer-encoding",
            "proxy-authorization",
            "proxy-authenticate",
            "upgrade",
            "te",
            "trailer",
            "keep-alive",
        ];
        if denied.contains(&lower.as_str())
            || lower.starts_with("sec-")
            || lower.starts_with("proxy-")
        {
            return Err("sidecar: protected header".into());
        }
        if !matches!(lower.as_str(), "user-agent" | "accept-language" | "accept") {
            let kind = if returned { "returned" } else { "seed" };
            return Err(format!("sidecar: unsupported {kind} header"));
        }
    }
    Ok(())
}

fn validate_identity(identity: &SidecarIdentity) -> Result<(), String> {
    let parts: Vec<_> = identity.browser_version.split('.').collect();
    if parts.len() != 4
        || parts.iter().any(|value| value.parse::<u32>().is_err())
        || parts[0].parse::<u16>().ok() != Some(identity.browser_major)
        || identity.browser_major == 0
        || identity.native_major == 0
    {
        return Err("sidecar: invalid browser identity".into());
    }
    if let Some(value) = &identity.actual_user_agent {
        printable(value, 1024, "actual user agent")?;
    }
    if let Some(value) = &identity.requested_user_agent {
        printable(value, 1024, "requested user agent")?;
    }
    if identity.profile_match && identity.browser_major != identity.native_major {
        return Err("sidecar: inconsistent profile identity".into());
    }
    Ok(())
}

impl SidecarResponse {
    pub fn validate(&self, request_url: &str) -> Result<(), String> {
        let original = http_url(request_url)?;
        let final_url = http_url(&self.final_url)?;
        if self.version != 1 || !(200..=599).contains(&self.status) || !self.evidence.navigation {
            return Err("sidecar: invalid navigation evidence".into());
        }
        if original.origin() != final_url.origin() {
            return Err(
                "sidecar: cross-origin final navigation cannot certify this session".into(),
            );
        }
        if self.evidence.cookie_count != self.cookies.len() {
            return Err("sidecar: inconsistent cookie evidence".into());
        }
        validate_identity(&self.identity)?;
        validate_headers(&self.headers, true)?;
        convert_cookies(&original, &self.cookies)?;
        Ok(())
    }
}

fn cookie_bytes(name: &str, value: &str) -> bool {
    header_name(name)
        && name.len() + value.len() <= 4096
        && value.bytes().all(|c| {
            c == 0x21
                || (0x23..=0x2b).contains(&c)
                || (0x2d..=0x3a).contains(&c)
                || (0x3c..=0x5b).contains(&c)
                || (0x5d..=0x7e).contains(&c)
        })
}

fn secure_origin(url: &Url) -> bool {
    url.scheme() == "https"
        || url.host_str().is_some_and(|host| {
            host == "localhost"
                || host.ends_with(".localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

fn convert_cookie(url: &Url, record: &SidecarCookie) -> Result<Cookie, String> {
    let domain = record.domain.strip_prefix('.').unwrap_or(&record.domain);
    let host = url.host_str().ok_or("sidecar: missing cookie host")?;
    let same_site = record.same_site.to_ascii_lowercase();
    if !cookie_bytes(&record.name, &record.value) || !cookie_path(&record.path) {
        return Err("sidecar: invalid cookie name, value or path".into());
    }
    validate_cookie_domain(host, domain, record.host_only)?;
    if record.host_only && record.domain.starts_with('.')
        || record.secure && !secure_origin(url)
        || !matches!(same_site.as_str(), "strict" | "lax" | "none")
        || same_site == "none" && !record.secure
    {
        return Err("sidecar: invalid cookie security or scope".into());
    }
    let expires_at = cookie_expiry(record.expires)?;
    validate_cookie_prefix(record)?;
    Ok(Cookie {
        name: record.name.clone(),
        value: record.value.clone(),
        domain: domain.to_owned(),
        host_only: record.host_only,
        path: record.path.clone(),
        secure: record.secure,
        http_only: record.http_only,
        same_site,
        expires_at,
    })
}

fn cookie_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && !path.bytes().any(|c| c.is_ascii_control() || c == b';')
}

fn cookie_expiry(expires: f64) -> Result<f64, String> {
    if expires == -1.0 {
        return Ok(f64::INFINITY);
    }
    if !expires.is_finite() || expires < 0.0 || !(expires * 1000.0).is_finite() {
        return Err("sidecar: invalid cookie expiry".into());
    }
    Ok(expires * 1000.0)
}

fn validate_cookie_domain(host: &str, domain: &str, host_only: bool) -> Result<(), String> {
    let parsed = Url::parse(&format!("https://{domain}/")).ok();
    if domain.is_empty()
        || domain != domain.to_ascii_lowercase()
        || domain.ends_with('.')
        || parsed.as_ref().and_then(Url::host_str) != Some(domain)
        || parsed.as_ref().is_some_and(|url| {
            url.path() != "/" || url.port().is_some() || !url.username().is_empty()
        })
    {
        return Err("sidecar: invalid cookie domain".into());
    }
    let scope_matches = host == domain || !host_only && host.ends_with(&format!(".{domain}"));
    let is_ip = parsed
        .as_ref()
        .is_some_and(|url| matches!(url.host(), Some(url::Host::Ipv4(_) | url::Host::Ipv6(_))));
    if !scope_matches || !host_only && (is_ip || psl::suffix_str(domain) == Some(domain)) {
        return Err("sidecar: cookie domain outside requested host".into());
    }
    Ok(())
}

fn validate_cookie_prefix(record: &SidecarCookie) -> Result<(), String> {
    if record.name.starts_with("__Secure-") && !record.secure {
        return Err("sidecar: invalid secure cookie prefix".into());
    }
    if record.name.starts_with("__Host-")
        && (!record.secure || !record.host_only || record.path != "/")
    {
        return Err("sidecar: invalid host cookie prefix".into());
    }
    if (record.name.starts_with("__Http-") || record.name.starts_with("__Host-Http-"))
        && (!record.secure || !record.http_only)
    {
        return Err("sidecar: invalid HTTP cookie prefix".into());
    }
    Ok(())
}

fn convert_cookies(url: &Url, records: &[SidecarCookie]) -> Result<Vec<Cookie>, String> {
    if records.len() > MAX_COOKIES {
        return Err("sidecar: too many cookies".into());
    }
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(records.len());
    for record in records {
        let cookie = convert_cookie(url, record)?;
        if !seen.insert((
            cookie.domain.clone(),
            cookie.path.clone(),
            cookie.name.clone(),
        )) {
            return Err("sidecar: duplicate cookie scope".into());
        }
        result.push(cookie);
    }
    Ok(result)
}

/// Validate the entire response before any session state is changed.
pub fn validated_cookies(
    request_url: &str,
    response: &SidecarResponse,
    now_ms: f64,
) -> Result<Vec<Cookie>, String> {
    if !now_ms.is_finite() {
        return Err("sidecar: invalid clock".into());
    }
    response.validate(request_url)?;
    convert_cookies(&http_url(request_url)?, &response.cookies)
}

/// Version 1 returns a full cookie snapshot for the original host, at all paths.
/// Seed cookies absent from that snapshot were removed by the browser. Preserve
/// their exact scope as deletions, without clearing unrelated native jar state.
pub fn validated_transfer(
    request: &SidecarRequest,
    response: &SidecarResponse,
    now_ms: f64,
) -> Result<Vec<Cookie>, String> {
    request.validate()?;
    let mut cookies = validated_cookies(&request.url, response, now_ms)?;
    let present: BTreeSet<_> = cookies.iter().map(cookie_key).collect();
    for mut seed in convert_cookies(&http_url(&request.url)?, &request.cookies)? {
        if !present.contains(&cookie_key(&seed)) {
            seed.value.clear();
            seed.expires_at = 0.0;
            cookies.push(seed);
        }
    }
    Ok(cookies)
}

fn cookie_key(cookie: &Cookie) -> (String, String, String) {
    (
        cookie.domain.clone(),
        cookie.path.clone(),
        cookie.name.clone(),
    )
}

/// Run a host-owned process with capped pipes and a process-tree deadline.
pub async fn run_raw(
    spec: &CommandSpec,
    input: &[u8],
    limits: RunLimits,
) -> Result<Captured, String> {
    run_owned(spec, input, limits, None).await
}

/// Legacy adapters receive their host-owned profile root through the environment.
/// Appending arguments would change the positional contract of a configured shell.
pub async fn run_legacy_raw(
    spec: &CommandSpec,
    input: &[u8],
    limits: RunLimits,
) -> Result<Captured, String> {
    if crate::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    validate_limits(input, limits)?;
    let profile = ProfileRoot::create_in(&std::env::temp_dir())?;
    let command = spec
        .clone()
        .env("TURBO_SURF_SIDECAR_PROFILE_ROOT", profile.path());
    run_owned(&command, input, limits, Some(profile)).await
}

async fn run_owned(
    spec: &CommandSpec,
    input: &[u8],
    limits: RunLimits,
    profile: Option<ProfileRoot>,
) -> Result<Captured, String> {
    if crate::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    validate_limits(input, limits)?;
    let deadline = tokio::time::Instant::now() + limits.timeout;
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .envs(&spec.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    configure_group(&mut command);
    let mut owned = OwnedChild::new(profile)?;
    let child = command
        .spawn()
        .map_err(|_| "sidecar: process spawn failed")?;
    owned.attach(child)?;
    let result = tokio::time::timeout_at(deadline, exchange(&mut owned, input, limits)).await;
    owned.cleanup().await?;
    result.map_err(|_| "sidecar: process deadline exceeded".to_owned())?
}

fn validate_limits(input: &[u8], limits: RunLimits) -> Result<(), String> {
    if input.len() > MAX_REQUEST
        || limits.timeout.is_zero()
        || limits.timeout > Duration::from_secs(600)
        || !(1..=4 * 1024 * 1024).contains(&limits.max_stdout)
        || !(1..=1024 * 1024).contains(&limits.max_stderr)
    {
        return Err("sidecar: invalid process limits".into());
    }
    Ok(())
}

async fn read_capped(
    mut pipe: impl AsyncRead + Unpin,
    cap: usize,
    name: &str,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let read = pipe
            .read(&mut buffer)
            .await
            .map_err(|_| format!("sidecar: {name} read failed"))?;
        if read == 0 {
            return Ok(out);
        }
        if out.len().saturating_add(read) > cap {
            return Err(format!("sidecar: {name} exceeds byte cap"));
        }
        out.extend_from_slice(&buffer[..read]);
    }
}

async fn exchange(
    owned: &mut OwnedChild,
    input: &[u8],
    limits: RunLimits,
) -> Result<Captured, String> {
    let child = owned.child.as_mut().ok_or("sidecar: process not owned")?;
    let mut stdin = child.stdin.take().ok_or("sidecar: stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("sidecar: stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("sidecar: stderr unavailable")?;
    let write = async {
        stdin
            .write_all(input)
            .await
            .map_err(|_| "sidecar: request write failed".to_owned())?;
        drop(stdin);
        Ok::<_, String>(())
    };
    let wait = async {
        child
            .wait()
            .await
            .map_err(|_| "sidecar: process wait failed".to_owned())
    };
    let ((), stdout, stderr, status) = tokio::try_join!(
        write,
        read_capped(stdout, limits.max_stdout, "stdout"),
        read_capped(stderr, limits.max_stderr, "stderr"),
        wait
    )?;
    Ok(Captured {
        stdout,
        stderr,
        status,
    })
}

/// Run the versioned navigation protocol; a cookie alone never proves clearance.
pub async fn run(
    spec: &CommandSpec,
    request: &SidecarRequest,
    mut limits: RunLimits,
) -> Result<SidecarResponse, String> {
    if crate::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    request.validate()?;
    limits.timeout = limits
        .timeout
        .min(Duration::from_millis(request.timeout_ms));
    let input = serde_json::to_vec(request).map_err(|_| "sidecar: request serialization failed")?;
    let profile = ProfileRoot::create_in(&std::env::temp_dir())?;
    let command = spec.clone().arg("--profile-root").arg(profile.path());
    let out = run_owned(&command, &input, limits, Some(profile)).await?;
    if !out.status.success() {
        return Err(format!(
            "sidecar: process exited with status {:?}",
            out.status.code()
        ));
    }
    let mut response: SidecarResponse =
        serde_json::from_slice(&out.stdout).map_err(|_| "sidecar: invalid response JSON")?;
    admit_response(request, &mut response)?;
    Ok(response)
}

fn admit_response(request: &SidecarRequest, response: &mut SidecarResponse) -> Result<(), String> {
    response.validate(&request.url)?;
    if let Some(profile) = &request.profile {
        crate::browser_profile_observation::apply(
            profile,
            &mut response.identity,
            &response.final_url,
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "browser_profile_admission_tests.rs"]
mod profile_admission_tests;

struct ProfileRoot {
    path: PathBuf,
    remove_on_drop: bool,
}

impl ProfileRoot {
    fn create_in(base: &Path) -> Result<Self, String> {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let base = base
            .canonicalize()
            .map_err(|_| "sidecar: profile parent unavailable")?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "sidecar: profile clock unavailable")?
            .as_nanos();
        for _ in 0..16 {
            let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = base.join(format!(
                "turbo-surf-sidecar-{}-{stamp}-{sequence}",
                std::process::id()
            ));
            match create_private_directory(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        remove_on_drop: true,
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("sidecar: cannot create private profile".into()),
            }
        }
        Err("sidecar: cannot reserve private profile".into())
    }
    fn path(&self) -> &Path {
        &self.path
    }
    fn remove(mut self) -> Result<(), String> {
        self.remove_on_drop = false;
        match std::fs::remove_dir_all(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Sidecar cleanup could not remove its owned profile".into()),
        }
    }
    fn preserve(mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for ProfileRoot {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn create_private_directory(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

struct OwnedChild {
    child: Option<Child>,
    group: Option<ProcessGroup>,
    cleanup: Option<cleanup::Ticket>,
}
impl OwnedChild {
    fn new(profile: Option<ProfileRoot>) -> Result<Self, String> {
        Ok(Self {
            child: None,
            group: None,
            cleanup: Some(cleanup::Ticket::new(profile)?),
        })
    }
    fn attach(&mut self, child: Child) -> Result<(), String> {
        self.child = Some(child);
        self.group = Some(ProcessGroup::attach(
            self.child.as_ref().ok_or("Sidecar child is unavailable")?,
        )?);
        Ok(())
    }
    async fn cleanup(&mut self) -> Result<(), String> {
        self.cleanup
            .take()
            .ok_or("Sidecar cleanup owner is unavailable")?
            .finish(self.child.take(), self.group.take())
            .await
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(t) = self.cleanup.take() {
            t.detach(self.child.take(), self.group.take());
        }
    }
}

#[cfg(unix)]
fn configure_group(command: &mut Command) {
    command.process_group(0);
}
#[cfg(windows)]
fn configure_group(command: &mut Command) {
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_SUSPENDED);
}
#[cfg(not(any(unix, windows)))]
fn configure_group(_command: &mut Command) {}

#[cfg(unix)]
struct ProcessGroup {
    pid: i32,
}
#[cfg(unix)]
impl ProcessGroup {
    fn attach(child: &Child) -> Result<Self, String> {
        let pid = child
            .id()
            .and_then(|p| i32::try_from(p).ok())
            .filter(|p| *p > 0)
            .ok_or("sidecar: process ID unavailable")?;
        Ok(Self { pid })
    }
    fn graceful(&mut self) -> Result<(), String> {
        signal_group(self.pid, libc::SIGTERM)
    }
    fn force(&mut self) -> Result<(), String> {
        signal_group(self.pid, libc::SIGKILL)
    }
    fn alive(&self) -> Result<bool, String> {
        if self.pid <= 0 {
            return Ok(false);
        }
        let probe = unsafe { libc::kill(-self.pid, 0) };
        let error = std::io::Error::last_os_error().raw_os_error();
        if probe == 0 {
            return Ok(true);
        }
        match error {
            Some(libc::ESRCH) => Ok(false),
            // Darwin can report EPERM while the exited group is not reaped.
            Some(libc::EPERM) => Ok(true),
            _ => Err("Sidecar cleanup could not inspect its process group".into()),
        }
    }
    fn release(&mut self) {
        self.pid = 0;
    }
}
#[cfg(unix)]
fn signal_group(pid: i32, signal: i32) -> Result<(), String> {
    if pid <= 0 || unsafe { libc::kill(-pid, signal) } == 0 {
        return Ok(());
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err("Sidecar cleanup could not signal its process group".into())
    }
}

#[cfg(windows)]
struct ProcessGroup {
    job: isize,
}
#[cfg(windows)]
impl ProcessGroup {
    fn attach(child: &Child) -> Result<Self, String> {
        windows_job::attach(child).map(|job| Self { job })
    }
    fn graceful(&mut self) -> Result<(), String> {
        self.force()
    }
    fn force(&mut self) -> Result<(), String> {
        if self.job == 0
            || unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job as _, 1)
            } != 0
        {
            Ok(())
        } else {
            Err("Sidecar cleanup could not terminate its process job".into())
        }
    }
    fn alive(&self) -> Result<bool, String> {
        use windows_sys::Win32::System::JobObjects::*;
        if self.job == 0 {
            return Ok(false);
        }
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let r = unsafe {
            QueryInformationJobObject(
                self.job as _,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        };
        if r == 0 {
            Err("Sidecar cleanup could not inspect its process job".into())
        } else {
            Ok(info.ActiveProcesses != 0)
        }
    }
    fn release(&mut self) {
        if self.job != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.job as _);
            }
            self.job = 0;
        }
    }
}

#[cfg(not(any(unix, windows)))]
struct ProcessGroup;
#[cfg(not(any(unix, windows)))]
impl ProcessGroup {
    fn attach(_child: &Child) -> Result<Self, String> {
        Err("sidecar: process-tree ownership unavailable on this platform".into())
    }
    fn graceful(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn force(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn alive(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn release(&mut self) {}
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = self.force();
        self.release();
    }
}

#[cfg(windows)]
mod windows_job {
    use super::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub(super) fn attach(child: &Child) -> Result<isize, String> {
        let raw = child
            .raw_handle()
            .ok_or("sidecar: child handle unavailable")?;
        let pid = child.id().ok_or("sidecar: child ID unavailable")?;
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err("sidecar: cannot create process job".into());
        }
        let job = Handle(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        };
        if set == 0 || unsafe { AssignProcessToJobObject(job.0, raw.cast()) } == 0 {
            return Err("sidecar: cannot own process job".into());
        }
        resume_primary_thread(pid)?;
        let owned = job.0 as isize;
        std::mem::forget(job);
        Ok(owned)
    }

    fn resume_primary_thread(pid: u32) -> Result<(), String> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err("sidecar: cannot inspect suspended child".into());
        }
        let snapshot = Handle(snapshot);
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut found = unsafe { Thread32First(snapshot.0, &mut entry) } != 0;
        while found {
            if entry.th32OwnerProcessID == pid {
                return resume_thread(entry.th32ThreadID);
            }
            found = unsafe { Thread32Next(snapshot.0, &mut entry) } != 0;
        }
        Err("sidecar: suspended child thread unavailable".into())
    }

    fn resume_thread(id: u32) -> Result<(), String> {
        let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, id) };
        if thread.is_null() {
            return Err("sidecar: cannot open suspended child thread".into());
        }
        let thread = Handle(thread);
        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            return Err("sidecar: cannot resume owned child".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "browser_sidecar_tests.rs"]
mod tests;

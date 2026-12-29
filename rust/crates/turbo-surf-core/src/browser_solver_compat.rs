//! Preserve the configured command contract without losing managed cookie scope.
use super::{BrowserSolver, Challenge, ScopedToken, SolveContext, SolveError, SolvedToken};
use crate::browser_sidecar::{self, CommandSpec, RunLimits, SidecarRequest, SidecarResponse};
use crate::cookies::CookieJar;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_TTL_MS: f64 = 1_800_000.0;
const MANAGED_PROTOCOL: &str = "managed-legacy-v1";

pub(super) async fn solve_scoped(
    solver: &BrowserSolver,
    challenge: &Challenge,
    context: &SolveContext,
) -> Result<ScopedToken, SolveError> {
    solve_with_limits(solver, challenge, context, RunLimits::default()).await
}

async fn solve_with_limits(
    solver: &BrowserSolver,
    challenge: &Challenge,
    context: &SolveContext,
    limits: RunLimits,
) -> Result<ScopedToken, SolveError> {
    solve_report_with_limits(solver, challenge, context, limits)
        .await
        .map(|report| report.scoped)
}

pub(super) async fn solve_reported(
    solver: &BrowserSolver,
    challenge: &Challenge,
    context: &SolveContext,
) -> Result<super::BrowserSolveReport, SolveError> {
    solve_report_with_limits(solver, challenge, context, RunLimits::default()).await
}

async fn solve_report_with_limits(
    solver: &BrowserSolver,
    challenge: &Challenge,
    context: &SolveContext,
    limits: RunLimits,
) -> Result<super::BrowserSolveReport, SolveError> {
    super::check_host_solver_policy()?;
    let (request, input) = profiled_request(challenge, context, solver.profile.as_ref())?;
    let output = browser_sidecar::run_legacy_raw(&command(&solver.cmd), &input, limits)
        .await
        .map_err(SolveError::Http)?;
    if !output.status.success() {
        return Err(SolveError::Http("Browser sidecar command failed".into()));
    }
    let response: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| parse_error("Invalid browser sidecar JSON"))?;
    let scoped = parse_response(&response, &request, now_ms(SystemTime::now())?)?;
    let identity = admitted_profile_report(&response, solver.profile.as_ref())?;
    Ok(super::BrowserSolveReport { scoped, identity })
}

fn profiled_request(
    challenge: &Challenge,
    context: &SolveContext,
    profile: Option<&crate::browser_profile::BrowserProfileV1>,
) -> Result<(SidecarRequest, Vec<u8>), SolveError> {
    let (mut request, bytes) = request(challenge, context)?;
    let Some(profile) = profile else {
        return Ok((request, bytes));
    };
    let mut input: Value =
        serde_json::from_slice(&bytes).map_err(|_| parse_error("Invalid base browser request"))?;
    if request.user_agent.is_none() {
        request.user_agent = Some(profile.user_agent.clone());
        input["userAgent"] = json!(profile.user_agent);
    }
    request.profile = Some(profile.clone());
    request.validate().map_err(parse_error)?;
    input["profile"] =
        serde_json::to_value(profile).map_err(|_| parse_error("Invalid browser profile"))?;
    Ok((request, input.to_string().into_bytes()))
}

#[cfg(test)]
#[path = "browser_profile_legacy_tests.rs"]
mod profile_observation_tests;

fn admitted_profile_report(
    response: &Value,
    profile: Option<&crate::browser_profile::BrowserProfileV1>,
) -> Result<Option<crate::browser_sidecar::SidecarIdentity>, SolveError> {
    let mut identity = profile_report(response, profile.is_some())?;
    if let (Some(profile), Some(identity)) = (profile, identity.as_mut()) {
        let final_url = response
            .get("finalUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| parse_error("Missing managed browser final URL"))?;
        crate::browser_profile_observation::apply(profile, identity, final_url)
            .map_err(parse_error)?;
    }
    Ok(identity)
}

fn profile_report(
    response: &Value,
    required: bool,
) -> Result<Option<crate::browser_sidecar::SidecarIdentity>, SolveError> {
    if !required {
        return Ok(None);
    }
    if response.get("protocol").and_then(Value::as_str) != Some(MANAGED_PROTOCOL) {
        return Err(parse_error(
            "Profile-aware browser did not return managed protocol",
        ));
    }
    let identity: crate::browser_sidecar::SidecarIdentity = serde_json::from_value(
        response
            .get("identity")
            .cloned()
            .ok_or_else(|| parse_error("Missing browser identity report"))?,
    )
    .map_err(|_| parse_error("Invalid browser identity report"))?;
    let application = identity
        .details
        .get("profileApplication")
        .ok_or_else(|| parse_error("Missing browser profile application report"))?;
    if !application.is_object()
        || application["version"] != 1
        || application["certified"] != false
        || serde_json::to_vec(application)
            .map_err(|_| parse_error("Invalid browser profile report"))?
            .len()
            > 32768
    {
        return Err(parse_error("Invalid browser profile application report"));
    }
    Ok(Some(identity))
}

#[cfg(unix)]
fn command(value: &str) -> CommandSpec {
    CommandSpec::new("sh").arg("-c").arg(value)
}

#[cfg(windows)]
fn command(value: &str) -> CommandSpec {
    CommandSpec::new("cmd.exe")
        .arg("/d")
        .arg("/s")
        .arg("/c")
        .arg(value)
}

#[cfg(not(any(unix, windows)))]
fn command(value: &str) -> CommandSpec {
    CommandSpec::new(value)
}

fn request(
    challenge: &Challenge,
    context: &SolveContext,
) -> Result<(SidecarRequest, Vec<u8>), SolveError> {
    let mut request = SidecarRequest::new(&challenge.page_url);
    request.vendor = Some(challenge.vendor.as_str().into());
    request.user_agent = (!context.user_agent.is_empty()).then(|| context.user_agent.clone());
    request.proxy = context.proxy.clone();
    request.validate().map_err(parse_error)?;
    let mut input = json!({
        "url": challenge.page_url,
        "vendor": challenge.vendor.as_str(),
        "userAgent": context.user_agent,
        "proxy": context.proxy,
    });
    if context.user_agent.is_empty() {
        input.as_object_mut().unwrap().remove("userAgent");
    }
    Ok((request, input.to_string().into_bytes()))
}

fn parse_response(
    json: &Value,
    request: &SidecarRequest,
    now: f64,
) -> Result<ScopedToken, SolveError> {
    if !json.is_object() || !now.is_finite() || now < 0.0 {
        return Err(parse_error("Invalid browser sidecar response or clock"));
    }
    match json.get("protocol") {
        Some(Value::String(protocol)) if protocol == MANAGED_PROTOCOL => {
            managed(json, request, now)
        }
        None if json.get("cookieRecords").is_none() => legacy(json),
        _ => Err(parse_error("Unsupported browser sidecar protocol")),
    }
}

fn managed(json: &Value, request: &SidecarRequest, now: f64) -> Result<ScopedToken, SolveError> {
    let mut projected = json.clone();
    projected["version"] = json!(1);
    projected["cookies"] = json
        .get("cookieRecords")
        .cloned()
        .ok_or_else(|| parse_error("Missing managed browser cookie records"))?;
    let response: SidecarResponse = serde_json::from_value(projected)
        .map_err(|_| parse_error("Invalid managed browser sidecar response"))?;
    let records =
        browser_sidecar::validated_transfer(request, &response, now).map_err(parse_error)?;
    if response.status >= 400 || response.evidence.challenge_present || records.is_empty() {
        return Err(parse_error(
            "Managed browser did not return usable navigation and cookies",
        ));
    }
    let mut jar = CookieJar::new();
    jar.import_cookies(records.clone(), now)
        .map_err(parse_error)?;
    let eligible = jar.cookies_for(&request.url, now);
    if eligible.is_empty() {
        return Err(parse_error(
            "Managed browser returned no live cookie for the requested URL",
        ));
    }
    let ttl_ms = eligible
        .iter()
        .filter(|cookie| cookie.expires_at.is_finite())
        .fold(declared_ttl(json)?, |ttl, cookie| {
            ttl.min(cookie.expires_at - now)
        });
    let token = SolvedToken {
        cookies: eligible
            .into_iter()
            .map(|cookie| (cookie.name, cookie.value))
            .collect(),
        headers: response.headers.into_iter().collect(),
        ttl: duration(ttl_ms)?,
    };
    Ok(ScopedToken {
        token,
        cookie_records: Some(records),
    })
}

fn legacy(json: &Value) -> Result<ScopedToken, SolveError> {
    let cookies = pairs(json, "cookies", 512)?;
    let headers = pairs(json, "headers", 64)?;
    for (name, value) in &cookies {
        if !token_name(name) || name.len() + value.len() > 4096 || !cookie_value(value) {
            return Err(parse_error("Invalid legacy browser cookie"));
        }
    }
    validate_headers(&headers)?;
    let credential_header = headers.iter().any(|(name, _)| {
        !matches!(
            name.to_ascii_lowercase().as_str(),
            "user-agent" | "accept" | "accept-language"
        )
    });
    if cookies.is_empty() && !credential_header {
        return Err(parse_error("Browser sidecar returned no credential"));
    }
    Ok(ScopedToken {
        token: SolvedToken {
            cookies,
            headers,
            ttl: duration(declared_ttl(json)?)?,
        },
        cookie_records: None,
    })
}

fn pairs(json: &Value, field: &str, max: usize) -> Result<Vec<(String, String)>, SolveError> {
    let Some(value) = json.get(field) else {
        return Ok(Vec::new());
    };
    let object = value
        .as_object()
        .filter(|values| values.len() <= max)
        .ok_or_else(|| parse_error("Invalid legacy browser credential map"))?;
    object
        .iter()
        .map(|(name, value)| {
            value
                .as_str()
                .map(|value| (name.clone(), value.into()))
                .ok_or_else(|| parse_error("Browser credential values must be strings"))
        })
        .collect()
}

fn token_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn cookie_value(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| matches!(byte, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
}

fn validate_headers(headers: &[(String, String)]) -> Result<(), SolveError> {
    let mut seen = BTreeSet::new();
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if !token_name(name)
            || name.len() > 128
            || !seen.insert(lower.clone())
            || !printable_header(value)
            || protected_header(&lower)
        {
            return Err(parse_error("Invalid or protected legacy browser header"));
        }
    }
    Ok(())
}

fn printable_header(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 8192
        && value.is_ascii()
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn protected_header(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "cookie"
            | "set-cookie"
            | "connection"
            | "content-length"
            | "transfer-encoding"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "upgrade"
            | "te"
            | "trailer"
            | "keep-alive"
    ) || name.starts_with("sec-")
        || name.starts_with("proxy-")
}

fn declared_ttl(json: &Value) -> Result<f64, SolveError> {
    match json.get("ttlMs") {
        None | Some(Value::Null) => Ok(MAX_TTL_MS),
        Some(value) => value
            .as_f64()
            .filter(|ttl| ttl.is_finite() && *ttl > 0.0)
            .map(|ttl| ttl.min(MAX_TTL_MS))
            .ok_or_else(|| parse_error("Invalid browser credential lifetime")),
    }
}

fn duration(milliseconds: f64) -> Result<Duration, SolveError> {
    Duration::try_from_secs_f64(milliseconds / 1000.0)
        .ok()
        .filter(|ttl| !ttl.is_zero())
        .ok_or_else(|| parse_error("Invalid browser credential lifetime"))
}

fn now_ms(time: SystemTime) -> Result<f64, SolveError> {
    time.duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as f64)
        .map_err(|_| SolveError::Http("System clock precedes the Unix epoch".into()))
}

fn parse_error(message: impl Into<String>) -> SolveError {
    SolveError::Parse(message.into())
}

#[cfg(test)]
#[path = "browser_solver_compat_tests.rs"]
mod tests;

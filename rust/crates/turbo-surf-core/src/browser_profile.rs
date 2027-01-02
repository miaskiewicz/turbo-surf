//! Bounded host identity snapshots shared by native render and browser handoff.
use crate::fingerprint::{self, Profile};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[path = "browser_profile_wire.rs"]
mod wire;
pub use wire::{
    BrowserProfileV1, NativeVersion, ProfileBrand, RequestedValues, Screen, UserAgentData, Viewport,
};

pub const MAX_PROFILE_BYTES: usize = 16 * 1024;

pub(crate) fn valid_key(key: &str) -> bool {
    key.len() <= 128
        && key.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !matches!(key, "__proto__" | "prototype" | "constructor")
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedIdentity {
    pub fingerprint: Value,
    pub provenance: BTreeMap<String, String>,
    pub unsupported: Vec<String>,
}

pub(crate) fn text(value: &Value, max: usize, empty: bool) -> Result<&str, String> {
    value
        .as_str()
        .filter(|v| v.len() <= max && (empty || !v.is_empty()) && !v.chars().any(char::is_control))
        .ok_or_else(|| "Invalid identity text".into())
}

pub(crate) fn number(value: &Value, min: f64, max: f64, integer: bool) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && (min..=max).contains(n) && (!integer || n.fract() == 0.0))
        .ok_or_else(|| "Invalid identity number".into())
}

pub(crate) fn version(value: &str) -> bool {
    value.len() <= 64
        && value.split('.').count() == 4
        && value.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse::<u32>().is_ok()
        })
}

fn safe_json(value: &Value, depth: usize) -> Result<(), String> {
    if depth > 4 {
        return Err("Identity exceeds JSON depth bound".into());
    }
    match value {
        Value::Array(values) => {
            if values.len() > 32 {
                return Err("Identity array exceeds bounds".into());
            }
            for value in values {
                safe_json(value, depth + 1)?;
            }
        }
        Value::Object(values) => {
            if values.len() > 32 {
                return Err("Identity object exceeds bounds".into());
            }
            for (key, value) in values {
                if !valid_key(key) {
                    return Err("Identity contains a forbidden property".into());
                }
                safe_json(value, depth + 1)?;
            }
        }
        Value::String(_) => {
            text(value, 1024, true)?;
        }
        _ => {}
    }
    Ok(())
}

fn language_list(value: &Value) -> Result<(), String> {
    let values = value
        .as_array()
        .filter(|v| v.len() <= 8)
        .ok_or("Invalid identity languages")?;
    for value in values {
        text(value, 256, false)?;
    }
    Ok(())
}

fn screen(value: &Value) -> Result<(), String> {
    let values = value.as_object().ok_or("Invalid identity screen")?;
    for (key, value) in values {
        match key.as_str() {
            "width" | "height" => {
                number(value, 1.0, 32768.0, true)?;
            }
            "availWidth" | "availHeight" => {
                number(value, 0.0, 32768.0, true)?;
            }
            "availLeft" | "availTop" => {
                number(value, -32768.0, 32768.0, true)?;
            }
            "colorDepth" | "pixelDepth" => {
                number(value, 1.0, 64.0, true)?;
            }
            _ => return Err("Unsupported identity screen property".into()),
        }
    }
    Ok(())
}

fn ua_data(value: &Value) -> Result<(), String> {
    let values = value.as_object().ok_or("Invalid identity userAgentData")?;
    for (key, value) in values {
        match key.as_str() {
            "brands" | "fullVersionList" => wire::validate_brands(value)?,
            "mobile" | "wow64" => {
                value.as_bool().ok_or("Invalid identity UAData boolean")?;
            }
            "platform" | "platformVersion" | "architecture" | "bitness" | "model"
            | "uaFullVersion" => {
                text(value, 256, true)?;
            }
            "formFactors" => language_list(value)?,
            _ => return Err("Unsupported identity userAgentData property".into()),
        }
    }
    Ok(())
}

fn numeric_override(key: &str, value: &Value) -> Result<bool, String> {
    let (min, max, integer) = match key {
        "hardwareConcurrency" => (1.0, 256.0, true),
        "deviceMemory" => (0.25, 32.0, false),
        "maxTouchPoints" => (0.0, 32.0, true),
        "devicePixelRatio" => (0.1, 8.0, false),
        "innerWidth" | "innerHeight" | "outerWidth" | "outerHeight" | "availWidth"
        | "availHeight" => (0.0, 32768.0, true),
        "availLeft" | "availTop" => (-32768.0, 32768.0, true),
        "colorDepth" | "pixelDepth" => (1.0, 64.0, true),
        _ => return Ok(false),
    };
    number(value, min, max, integer)?;
    Ok(true)
}

fn locale_variant(part: &str) -> bool {
    (5..=8).contains(&part.len()) || (part.len() == 4 && part.as_bytes()[0].is_ascii_digit())
}

fn locale_extensions(parts: &[&str], mut at: usize) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    while at < parts.len() {
        let key = parts[at].to_ascii_lowercase();
        if key.len() != 1 || !seen.insert(key.clone()) {
            return false;
        }
        at += 1;
        if key == "x" {
            return at < parts.len();
        }
        let start = at;
        while at < parts.len() && parts[at].len() >= 2 {
            at += 1;
        }
        if at == start {
            return false;
        }
    }
    true
}

/// Structural Unicode locale tags; retain the caller's literal spelling.
pub(crate) fn valid_locale(value: &str) -> bool {
    let parts: Vec<_> = value.split('-').collect();
    if parts.iter().any(|part| {
        part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_alphanumeric())
    }) {
        return false;
    }
    let language = parts[0];
    if !((2..=3).contains(&language.len()) || (5..=8).contains(&language.len()))
        || !language.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return false;
    }
    let mut at = 1;
    if parts
        .get(at)
        .is_some_and(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        at += 1;
    }
    if parts.get(at).is_some_and(|part| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
    }) {
        at += 1;
    }
    let mut seen = std::collections::BTreeSet::new();
    while parts.get(at).is_some_and(|part| locale_variant(part)) {
        if !seen.insert(parts[at].to_ascii_lowercase()) {
            return false;
        }
        at += 1;
    }
    locale_extensions(&parts, at)
}

fn text_override(key: &str, value: &Value) -> Result<bool, String> {
    match key {
        "userAgent" => {
            let v = text(value, 1024, false)?;
            if !v.is_ascii() {
                return Err("User agent must be ASCII".into());
            }
        }
        "platform" | "uaPlatform" | "vendor" | "architecture" | "platformVersion" => {
            text(value, 256, true)?;
        }
        "locale" => {
            let locale = text(value, 256, false)?;
            if !valid_locale(locale) {
                return Err("Invalid identity locale".into());
            }
        }
        "fullVersion" => {
            if !version(text(value, 64, false)?) {
                return Err("Invalid identity full version".into());
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn validate_override(key: &str, value: &Value) -> Result<bool, String> {
    if numeric_override(key, value)? || text_override(key, value)? {
        return Ok(true);
    }
    match key {
        "chromeMajor" => {
            let major = value
                .as_u64()
                .filter(|m| {
                    crate::browser::RELEASES
                        .iter()
                        .any(|r| u64::from(r.major) == *m)
                })
                .ok_or("Requested Chrome major is not in the native registry")?;
            let _ = major;
        }
        "languages" => language_list(value)?,
        "screen" => screen(value)?,
        "userAgentData" => ua_data(value)?,
        "pdfViewerEnabled" => {
            value.as_bool().ok_or("Invalid identity boolean")?;
        }
        "connection" => {
            value.as_object().ok_or("Invalid identity connection")?;
        }
        "defaultMajor" | "defaultUserAgent" => {
            return Err("Registry fallback properties are host-owned".into())
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn registry_values(profile: &Profile) -> Value {
    json!({"defaultMajor":profile.chrome_major,"defaultUserAgent":profile.user_agent,
        "userAgent":profile.user_agent,"fullVersion":profile.full_version,
        "platform":profile.nav_platform,"uaPlatform":profile.sec_ch_ua_platform.trim_matches('"'),
        "vendor":profile.vendor,"languages":profile.languages,
        "hardwareConcurrency":profile.hardware_concurrency,"deviceMemory":profile.device_memory,
        "maxTouchPoints":profile.max_touch_points,"screen":{"width":profile.screen_width,"height":profile.screen_height},
        "devicePixelRatio":fingerprint::DEVICE_PIXEL_RATIO,"architecture":profile.architecture(),
        "platformVersion":profile.platform_version()})
}

/// Registry < nonempty selected UA < caller fingerprint, as native rendering.
/// This snapshot never reads or writes render-process global overrides.
pub fn resolve_identity(
    profile: &Profile,
    user_agent: Option<&str>,
    fingerprint_json: Option<&str>,
) -> Result<ResolvedIdentity, String> {
    let raw = fingerprint_json.filter(|s| !s.is_empty()).unwrap_or("{}");
    if raw.len() > MAX_PROFILE_BYTES {
        return Err("Identity exceeds 16 KiB".into());
    }
    let overrides: Value = serde_json::from_str(raw).map_err(|_| "Invalid identity JSON")?;
    safe_json(&overrides, 0)?;
    let overrides = overrides
        .as_object()
        .ok_or("Identity must be a JSON object")?;
    let mut fingerprint = registry_values(profile);
    let mut provenance: BTreeMap<String, String> = fingerprint
        .as_object()
        .unwrap()
        .keys()
        .map(|key| (key.clone(), "registry".into()))
        .collect();
    if let Some(agent) = user_agent.filter(|ua| !ua.is_empty()) {
        validate_override("userAgent", &json!(agent))?;
        fingerprint["userAgent"] = json!(agent);
        provenance.insert("userAgent".into(), "session-user-agent".into());
    }
    let mut unsupported = Vec::new();
    for (key, value) in overrides {
        if !validate_override(key, value)? {
            unsupported.push(format!("fingerprint.{key}"));
        }
        if key == "screen" {
            fingerprint["screen"]
                .as_object_mut()
                .unwrap()
                .extend(value.as_object().unwrap().clone());
        } else {
            fingerprint[key] = value.clone();
        }
        provenance.insert(key.clone(), "fingerprint-override".into());
    }
    if fingerprint.as_object().unwrap().len() > 32 {
        return Err("Resolved identity exceeds field bound".into());
    }
    if serde_json::to_vec(&fingerprint)
        .map_err(|_| "Identity serialization failed")?
        .len()
        > MAX_PROFILE_BYTES
    {
        return Err("Resolved identity exceeds 16 KiB".into());
    }
    Ok(ResolvedIdentity {
        fingerprint,
        provenance,
        unsupported,
    })
}

#[cfg(test)]
#[path = "browser_profile_tests.rs"]
mod tests;

use super::{number, text, version, ResolvedIdentity, MAX_PROFILE_BYTES};
use crate::fingerprint::{self, Profile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeVersion {
    pub chrome_major: u16,
    pub full_version: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileBrand {
    pub brand: String,
    pub version: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserAgentData {
    pub brands: Vec<ProfileBrand>,
    pub full_version_list: Vec<ProfileBrand>,
    pub mobile: bool,
    pub platform: String,
    pub platform_version: String,
    pub architecture: String,
    pub bitness: String,
    pub model: String,
    pub wow64: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestedValues {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_concurrency: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_memory: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_touch_points: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<Screen>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_depth: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_depth: Option<u8>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserProfileV1 {
    pub version: u8,
    pub native: NativeVersion,
    pub user_agent: String,
    pub accept_language: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    pub device_scale_factor: f64,
    pub user_agent_data: UserAgentData,
    pub requested: RequestedValues,
    pub unsupported: Vec<String>,
    pub provenance: BTreeMap<String, String>,
}

pub(super) fn validate_brands(value: &Value) -> Result<(), String> {
    let items = value
        .as_array()
        .filter(|v| v.len() <= 8)
        .ok_or("Invalid profile brands")?;
    for item in items {
        let record: ProfileBrand =
            serde_json::from_value(item.clone()).map_err(|_| "Invalid profile brand record")?;
        text(&json!(record.brand), 256, false)?;
        text(&json!(record.version), 256, false)?;
    }
    Ok(())
}

fn check_text(value: &str, max: usize, empty: bool) -> Result<(), String> {
    text(&json!(value), max, empty).map(|_| ())
}
fn check_dimensions(width: u32, height: u32, max: f64) -> Result<(), String> {
    number(&json!(width), 1.0, max, true)?;
    number(&json!(height), 1.0, max, true)?;
    Ok(())
}
fn check_metadata(data: &UserAgentData) -> Result<(), String> {
    validate_brands(&json!(data.brands))?;
    validate_brands(&json!(data.full_version_list))?;
    for value in [
        &data.platform,
        &data.platform_version,
        &data.architecture,
        &data.bitness,
        &data.model,
    ] {
        check_text(value, 256, true)?;
    }
    Ok(())
}
fn check_requested(data: &RequestedValues) -> Result<(), String> {
    if let Some(languages) = &data.languages {
        if languages.len() > 8 {
            return Err("Profile language list exceeds bounds".into());
        }
        for language in languages {
            check_text(language, 256, false)?;
        }
    }
    if let Some(v) = &data.vendor {
        check_text(v, 256, true)?;
    }
    for (value, min, max) in [
        (data.hardware_concurrency.map(f64::from), 1.0, 256.0),
        (data.device_memory, 0.25, 32.0),
        (data.max_touch_points.map(f64::from), 0.0, 32.0),
        (data.color_depth.map(f64::from), 1.0, 64.0),
        (data.pixel_depth.map(f64::from), 1.0, 64.0),
    ] {
        if let Some(v) = value {
            number(&json!(v), min, max, false)?;
        }
    }
    if let Some(screen) = &data.screen {
        check_dimensions(screen.width, screen.height, 32768.0)?;
    }
    Ok(())
}

impl BrowserProfileV1 {
    pub fn validate(&self) -> Result<(), String> {
        check_envelope(self)?;
        check_native(&self.native)?;
        check_http(self)?;
        check_presentation(self)?;
        check_metadata(&self.user_agent_data)?;
        check_requested(&self.requested)?;
        check_provenance(&self.provenance, &self.unsupported)
    }

    /// Selected registry, immutable caller identity and admitted wire headers.
    pub fn build(
        registry: &Profile,
        identity: &ResolvedIdentity,
        wire: &BTreeMap<String, String>,
        viewport: Option<[u32; 2]>,
        locale: Option<&str>,
    ) -> Result<Self, String> {
        let raw = &identity.fingerprint;
        let (user_agent, language, provenance) = wire_identity(registry, identity, wire)?;
        let mut result = Self {
            version: 1,
            native: NativeVersion {
                chrome_major: registry.chrome_major,
                full_version: registry.full_version.into(),
            },
            user_agent,
            accept_language: language,
            locale: locale
                .map(str::to_owned)
                .or_else(|| raw.get("locale").and_then(Value::as_str).map(str::to_owned)),
            platform: raw["platform"]
                .as_str()
                .ok_or("Invalid resolved platform")?
                .into(),
            viewport: viewport.map(|[width, height]| Viewport { width, height }),
            device_scale_factor: raw["devicePixelRatio"]
                .as_f64()
                .unwrap_or(f64::from(fingerprint::DEVICE_PIXEL_RATIO)),
            user_agent_data: metadata(registry, raw)?,
            requested: requested(raw)?,
            unsupported: identity.unsupported.clone(),
            provenance,
        };
        if let Some(locale) = locale {
            result
                .provenance
                .insert("locale".into(), "context-locale".into());
            result.requested.languages = Some(vec![locale.into()]);
            result
                .provenance
                .insert("languages".into(), "context-locale".into());
        }
        result.unsupported.extend(omitted_overrides(identity));
        result.unsupported.extend(omitted_nested(raw));
        result.validate()?;
        Ok(result)
    }
}

fn check_envelope(profile: &BrowserProfileV1) -> Result<(), String> {
    let value = serde_json::to_value(profile).map_err(|_| "Profile serialization failed")?;
    if serde_json::to_vec(&value)
        .map_err(|_| "Profile serialization failed")?
        .len()
        > MAX_PROFILE_BYTES
    {
        return Err("Browser profile exceeds 16 KiB".into());
    }
    if profile.version != 1 {
        return Err("Unsupported browser profile version".into());
    }
    Ok(())
}
fn check_native(native: &NativeVersion) -> Result<(), String> {
    let registered = crate::browser::RELEASES.iter().any(|release| {
        release.major == native.chrome_major && release.full_version == native.full_version
    });
    if !registered || !version(&native.full_version) {
        return Err("Browser profile native version is not an exact registry release".into());
    }
    Ok(())
}
fn check_http(profile: &BrowserProfileV1) -> Result<(), String> {
    check_text(&profile.user_agent, 1024, false)?;
    check_text(&profile.accept_language, 1024, false)?;
    if !profile.user_agent.is_ascii() || !profile.accept_language.is_ascii() {
        return Err("Profile HTTP identity must be ASCII".into());
    }
    Ok(())
}
fn check_presentation(profile: &BrowserProfileV1) -> Result<(), String> {
    check_text(&profile.platform, 256, true)?;
    if let Some(locale) = &profile.locale {
        check_text(locale, 256, false)?;
        if !super::valid_locale(locale) {
            return Err("Invalid identity locale".into());
        }
    }
    if let Some(v) = &profile.viewport {
        check_dimensions(v.width, v.height, 16384.0)?;
    }
    number(&json!(profile.device_scale_factor), 0.1, 8.0, false)?;
    Ok(())
}
fn wire_identity(
    registry: &Profile,
    identity: &ResolvedIdentity,
    wire: &BTreeMap<String, String>,
) -> Result<(String, String, BTreeMap<String, String>), String> {
    let render_agent = identity.fingerprint["userAgent"]
        .as_str()
        .ok_or("Resolved identity has no userAgent")?;
    let wire_agent = wire.get("user-agent");
    let effective_agent = wire_agent
        .map(String::as_str)
        .unwrap_or(&registry.user_agent);
    if effective_agent != render_agent
        && identity
            .provenance
            .get("userAgent")
            .is_some_and(|source| source == "fingerprint-override")
    {
        return Err("Explicit native wire UA conflicts with fingerprint userAgent".into());
    }
    let user_agent = effective_agent.to_owned();
    let language = wire
        .get("accept-language")
        .map(String::as_str)
        .unwrap_or(registry.accept_language)
        .to_owned();
    let mut provenance = identity.provenance.clone();
    provenance.insert(
        "requestUA".into(),
        if wire_agent.is_some() {
            "native-request-headers"
        } else {
            "registry-wire-default"
        }
        .into(),
    );
    provenance.insert(
        "effectiveNavigatorUA".into(),
        identity
            .provenance
            .get("userAgent")
            .cloned()
            .unwrap_or_else(|| "registry".into()),
    );
    provenance.insert(
        "acceptLanguage".into(),
        if wire.contains_key("accept-language") {
            "native-request-headers"
        } else {
            "registry-wire-default"
        }
        .into(),
    );
    Ok((user_agent, language, provenance))
}

fn check_provenance(
    values: &BTreeMap<String, String>,
    unsupported: &[String],
) -> Result<(), String> {
    if values.len() > 64 || unsupported.len() > 64 {
        return Err("Profile provenance exceeds bounds".into());
    }
    for (key, value) in values {
        check_text(key, 128, false)?;
        if !super::valid_key(key) {
            return Err("Invalid profile provenance key".into());
        }
        check_text(value, 256, false)?;
    }
    for key in unsupported {
        check_text(key, 256, false)?;
    }
    Ok(())
}

fn metadata(registry: &Profile, raw: &Value) -> Result<UserAgentData, String> {
    let major = reported_major(registry, raw);
    let full = raw["fullVersion"]
        .as_str()
        .ok_or("Invalid resolved fullVersion")?;
    let low = fingerprint::brand_versions(major, &major.to_string(), false);
    let mut value = json!({"brands":low,"fullVersionList":fingerprint::brand_versions(major,full,true),"mobile":false,"platform":raw["uaPlatform"],
        "platformVersion":raw["platformVersion"],"architecture":raw["architecture"],"bitness":"64","model":"","wow64":false});
    if let Some(overrides) = raw.get("userAgentData").and_then(Value::as_object) {
        for (key, input) in overrides {
            if value.get(key).is_some() {
                value[key] = input.clone();
            }
        }
    }
    serde_json::from_value(value).map_err(|_| "Invalid resolved userAgentData".into())
}

fn reported_major(registry: &Profile, raw: &Value) -> u16 {
    raw.get("chromeMajor")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| {
            raw["userAgent"]
                .as_str()
                .and_then(|ua| ua.split("Chrome/").nth(1))
                .map(|tail| {
                    tail.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                })
                .and_then(|digits| digits.parse().ok())
        })
        .unwrap_or(registry.chrome_major)
}

fn requested(raw: &Value) -> Result<RequestedValues, String> {
    let mut value = json!({"languages":raw["languages"],"vendor":raw["vendor"],"hardwareConcurrency":raw["hardwareConcurrency"],
        "deviceMemory":raw["deviceMemory"],"maxTouchPoints":raw["maxTouchPoints"],
        "screen":{"width":raw["screen"]["width"],"height":raw["screen"]["height"]}});
    for key in ["colorDepth", "pixelDepth"] {
        if let Some(input) = raw.get(key) {
            value[key] = input.clone();
        }
    }
    serde_json::from_value(value).map_err(|_| "Invalid resolved requested values".into())
}

fn omitted_overrides(identity: &ResolvedIdentity) -> Vec<String> {
    const CARRIED: &[&str] = &[
        "userAgent",
        "fullVersion",
        "chromeMajor",
        "platform",
        "uaPlatform",
        "vendor",
        "languages",
        "hardwareConcurrency",
        "deviceMemory",
        "maxTouchPoints",
        "screen",
        "devicePixelRatio",
        "architecture",
        "platformVersion",
        "userAgentData",
        "locale",
        "colorDepth",
        "pixelDepth",
    ];
    identity
        .provenance
        .iter()
        .filter(|(_, source)| source.as_str() == "fingerprint-override")
        .filter(|(key, _)| !CARRIED.contains(&key.as_str()))
        .map(|(key, _)| format!("fingerprint.{key}"))
        .filter(|key| !identity.unsupported.contains(key))
        .collect()
}

fn omitted_nested(raw: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for (object, carried) in [
        ("screen", &["width", "height"][..]),
        (
            "userAgentData",
            &[
                "brands",
                "fullVersionList",
                "mobile",
                "platform",
                "platformVersion",
                "architecture",
                "bitness",
                "model",
                "wow64",
            ][..],
        ),
    ] {
        if let Some(values) = raw.get(object).and_then(Value::as_object) {
            out.extend(
                values
                    .keys()
                    .filter(|key| !carried.contains(&key.as_str()))
                    .map(|key| format!("fingerprint.{object}.{key}")),
            );
        }
    }
    out
}

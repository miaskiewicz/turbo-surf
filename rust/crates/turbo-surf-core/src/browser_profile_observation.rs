//! Compares measured browser facts without changing browser or native identity.
use crate::browser_profile::{BrowserProfileV1, ProfileBrand};
use crate::browser_sidecar::SidecarIdentity;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const MAX_APPLICATION: usize = 32768;
const LOW: &[&str] = &["brands", "mobile", "platform"];
const HIGH: &[&str] = &[
    "architecture",
    "bitness",
    "model",
    "platformVersion",
    "uaFullVersion",
    "fullVersionList",
    "wow64",
];
const HINTS: &[(&str, &str)] = &[
    ("sec-ch-ua", "brands"),
    ("sec-ch-ua-mobile", "mobile"),
    ("sec-ch-ua-platform", "platform"),
    ("sec-ch-ua-platform-version", "platformVersion"),
    ("sec-ch-ua-arch", "architecture"),
    ("sec-ch-ua-bitness", "bitness"),
    ("sec-ch-ua-model", "model"),
    ("sec-ch-ua-full-version", "uaFullVersion"),
    ("sec-ch-ua-full-version-list", "fullVersionList"),
    ("sec-ch-ua-wow64", "wow64"),
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Match,
    Mismatch,
    Unavailable,
    Invalid,
}
#[derive(Serialize)]
struct Field {
    field: String,
    status: Status,
    provenance: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum AgentStatus {
    Observed,
    Unavailable,
    Invalid,
    Error,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentObservation {
    status: AgentStatus,
    low: Map<String, Value>,
    high: Map<String, Value>,
    unavailable: Vec<String>,
    invalid: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientHints {
    requests: Vec<Request>,
    truncated: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    url: String,
    phase: Phase,
    headers: BTreeMap<String, String>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    Navigation,
    SameOriginResource,
}

fn invalid() -> String {
    "sidecar: invalid profile observations".into()
}
fn bounded(value: &Value) -> Result<(), String> {
    if serde_json::to_vec(value).map_err(|_| invalid())?.len() > MAX_APPLICATION {
        return Err("sidecar: profile application exceeds bounds".into());
    }
    Ok(())
}

/// A single admission step for managed navigation and managed legacy solving.
pub(crate) fn apply(
    profile: &BrowserProfileV1,
    identity: &mut SidecarIdentity,
    final_url: &str,
) -> Result<(), String> {
    profile.validate()?;
    let mut application = identity
        .details
        .get("profileApplication")
        .cloned()
        .unwrap_or_else(|| json!({"version":1,"certified":false}));
    bounded(&application)?;
    if !application.is_object() || application["version"] != 1 || application["certified"] != false
    {
        return Err(invalid());
    }
    let comparison = compare(profile, identity, &application, final_url)?;
    application["coherence"] = comparison;
    bounded(&application)?;
    identity
        .details
        .insert("profileApplication".into(), application);
    // This field predates the bounded contract and denotes broader certification.
    identity.profile_match = false;
    Ok(())
}

fn compare(
    profile: &BrowserProfileV1,
    identity: &SidecarIdentity,
    app: &Value,
    url: &str,
) -> Result<Value, String> {
    let observed = &app["observed"];
    let expected = expected_data(profile);
    let mut fields = Vec::new();
    compare_basic(profile, observed, &mut fields);
    compare_agent(observed.get("userAgentData"), &expected, &mut fields)?;
    compare_hints(observed.get("clientHints"), &expected, url, &mut fields)?;
    let majors = compare_identity(profile, identity, observed, &mut fields);
    push(
        &mut fields,
        "profile.unsupported",
        if profile.unsupported.is_empty() {
            Status::Match
        } else {
            Status::Unavailable
        },
        "validated requested profile",
    );
    compare_prior(app, &mut fields)?;
    let status = aggregate(&fields);
    Ok(json!({"version":1,"certified":false,"status":status,
        "supportedContractMatch":status=="matched","fields":fields,"majors":majors,
        "brandComparison":"exact-brand-version-multiset; order ignored; no brands omitted"}))
}

fn full_version(profile: &BrowserProfileV1) -> Value {
    let versions: BTreeSet<_> = profile
        .user_agent_data
        .full_version_list
        .iter()
        .filter(|item| matches!(item.brand.as_str(), "Chromium" | "Google Chrome"))
        .map(|item| &item.version)
        .collect();
    if versions.len() == 1 {
        json!(versions.first().unwrap())
    } else {
        Value::Null
    }
}
fn expected_data(profile: &BrowserProfileV1) -> Value {
    let mut value = serde_json::to_value(&profile.user_agent_data).expect("typed profile JSON");
    value["uaFullVersion"] = full_version(profile);
    value
}
fn basic_expected(profile: &BrowserProfileV1) -> Value {
    let mut value = serde_json::to_value(&profile.requested).expect("typed requested profile JSON");
    value["platform"] = json!(profile.platform);
    value["deviceScaleFactor"] = json!(profile.device_scale_factor);
    if let Some(viewport) = &profile.viewport {
        value["viewport"] = json!(viewport);
    }
    if let Some(locale) = &profile.locale {
        value["language"] = json!(locale);
    }
    value
}
fn basic_status(expected: &Value, actual: &Value) -> Status {
    if actual.is_null() {
        return Status::Unavailable;
    }
    if let Some(expected) = expected.as_f64() {
        return actual.as_f64().map_or(Status::Invalid, |actual| {
            if actual == expected {
                Status::Match
            } else {
                Status::Mismatch
            }
        });
    }
    let same_type = matches!(
        (expected, actual),
        (Value::String(_), Value::String(_)) | (Value::Array(_), Value::Array(_))
    );
    if !same_type {
        return Status::Invalid;
    }
    if expected == actual {
        Status::Match
    } else {
        Status::Mismatch
    }
}
fn basic_fields(expected: &Value, actual: &Value, prefix: &str, fields: &mut Vec<Field>) {
    if let Some(entries) = expected.as_object() {
        for (key, value) in entries {
            basic_fields(value, &actual[key], &format!("{prefix}.{key}"), fields);
        }
    } else {
        push(
            fields,
            prefix,
            basic_status(expected, actual),
            "selected profile / observed navigator and viewport",
        );
    }
}
fn compare_basic(profile: &BrowserProfileV1, observed: &Value, fields: &mut Vec<Field>) {
    basic_fields(&basic_expected(profile), observed, "basic", fields);
}
fn push(fields: &mut Vec<Field>, field: &str, status: Status, provenance: &str) {
    fields.push(Field {
        field: field.into(),
        status,
        provenance: provenance.into(),
    });
}
fn valid_string(value: &str) -> bool {
    value.encode_utf16().count() <= 256 && !value.chars().any(char::is_control)
}
fn brands(value: &Value) -> Option<Vec<(String, String)>> {
    let items = value.as_array().filter(|items| items.len() <= 8)?;
    let mut result = Vec::new();
    for item in items {
        let pair: ProfileBrand = serde_json::from_value(item.clone()).ok()?;
        if pair.brand.is_empty()
            || pair.version.is_empty()
            || !valid_string(&pair.brand)
            || !valid_string(&pair.version)
        {
            return None;
        }
        result.push((pair.brand, pair.version));
    }
    result.sort();
    Some(result)
}
fn normalized(field: &str, value: &Value) -> Option<Value> {
    match field {
        "brands" | "fullVersionList" => brands(value).map(|pairs| json!(pairs)),
        "mobile" | "wow64" => value.as_bool().map(|value| json!(value)),
        _ => value
            .as_str()
            .filter(|value| valid_string(value))
            .map(|value| json!(value)),
    }
}
fn compare_value(field: &str, expected: &Value, actual: Option<&Value>) -> Status {
    let Some(actual) = actual else {
        return Status::Unavailable;
    };
    let Some(actual) = normalized(field, actual) else {
        return Status::Invalid;
    };
    let Some(expected) = normalized(field, expected) else {
        return Status::Unavailable;
    };
    if actual == expected {
        Status::Match
    } else {
        Status::Mismatch
    }
}

fn agent_paths() -> BTreeSet<String> {
    LOW.iter()
        .map(|key| format!("low.{key}"))
        .chain(HIGH.iter().map(|key| format!("high.{key}")))
        .collect()
}
fn validate_agent(agent: &AgentObservation) -> Result<(), String> {
    let allowed = agent_paths();
    if agent.low.keys().any(|key| !LOW.contains(&key.as_str()))
        || agent.high.keys().any(|key| !HIGH.contains(&key.as_str()))
    {
        return Err(invalid());
    }
    for entries in [&agent.unavailable, &agent.invalid] {
        let unique: BTreeSet<_> = entries.iter().collect();
        if entries.len() > allowed.len()
            || unique.len() != entries.len()
            || entries.iter().any(|key| !allowed.contains(key))
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn agent_field(agent: &AgentObservation, section: &str, field: &str, expected: &Value) -> Status {
    let path = format!("{section}.{field}");
    if agent.invalid.contains(&path) {
        return Status::Invalid;
    }
    if agent.unavailable.contains(&path) {
        return Status::Unavailable;
    }
    let values = if section == "low" {
        &agent.low
    } else {
        &agent.high
    };
    compare_value(field, &expected[field], values.get(field))
}
fn compare_agent(
    value: Option<&Value>,
    expected: &Value,
    fields: &mut Vec<Field>,
) -> Result<(), String> {
    let agent = value
        .map(|value| {
            serde_json::from_value::<AgentObservation>(value.clone()).map_err(|_| invalid())
        })
        .transpose()?;
    if let Some(agent) = &agent {
        validate_agent(agent)?;
    }
    for (section, keys) in [("low", LOW), ("high", HIGH)] {
        for key in keys {
            let status = agent.as_ref().map_or(Status::Unavailable, |agent| {
                agent_field(agent, section, key, expected)
            });
            push(
                fields,
                &format!("userAgentData.{section}.{key}"),
                status,
                &format!("navigator.userAgentData.{section}"),
            );
        }
    }
    let status = agent
        .as_ref()
        .map_or(Status::Unavailable, |agent| match agent.status {
            AgentStatus::Observed => Status::Match,
            AgentStatus::Invalid => Status::Invalid,
            AgentStatus::Unavailable | AgentStatus::Error => Status::Unavailable,
        });
    push(
        fields,
        "userAgentData.collection",
        status,
        "navigator.userAgentData",
    );
    Ok(())
}

fn observation_url(value: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(value).map_err(|_| invalid())?;
    if value.len() > 16384
        || value.chars().any(char::is_control)
        || !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(invalid());
    }
    Ok(parsed)
}
fn validate_hints(hints: &ClientHints, final_url: &str) -> Result<(), String> {
    let origin = observation_url(final_url)?.origin();
    if hints.requests.len() > 8 {
        return Err(invalid());
    }
    for request in &hints.requests {
        if observation_url(&request.url)?.origin() != origin {
            return Err(invalid());
        }
        for (key, value) in &request.headers {
            if !HINTS.iter().any(|(name, _)| key == name)
                || value.len() > 1024
                || value.bytes().any(|byte| byte.is_ascii_control())
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
fn compare_hints(
    value: Option<&Value>,
    expected: &Value,
    final_url: &str,
    fields: &mut Vec<Field>,
) -> Result<(), String> {
    let hints = value
        .map(|value| serde_json::from_value::<ClientHints>(value.clone()).map_err(|_| invalid()))
        .transpose()?;
    if let Some(hints) = &hints {
        validate_hints(hints, final_url)?;
    }
    for (header, field) in HINTS {
        let (status, provenance) = wire_field(hints.as_ref(), header, field, &expected[field]);
        push(
            fields,
            &format!("clientHints.{header}"),
            status,
            &provenance,
        );
    }
    let complete = hints.as_ref().is_some_and(|hints| {
        !hints.truncated
            && hints
                .requests
                .iter()
                .any(|request| request.phase == Phase::Navigation)
    });
    push(
        fields,
        "clientHints.collection",
        if complete {
            Status::Match
        } else {
            Status::Unavailable
        },
        "actual same-origin request ledger",
    );
    Ok(())
}
fn wire_field(
    hints: Option<&ClientHints>,
    header: &str,
    field: &str,
    expected: &Value,
) -> (Status, String) {
    let mut statuses = Vec::new();
    let mut records = Vec::new();
    if let Some(hints) = hints {
        for (index, request) in hints.requests.iter().enumerate() {
            if let Some(raw) = request.headers.get(header) {
                records.push(index.to_string());
                statuses.push(parse_hint(field, raw).map_or(Status::Invalid, |value| {
                    compare_value(field, expected, Some(&value))
                }));
            }
        }
    }
    (
        worst(&statuses),
        format!("wire.requests[{}]", records.join(",")),
    )
}
fn parse_hint(field: &str, raw: &str) -> Option<Value> {
    use sfv::{BareItem, Item, List, ListEntry, Parser};
    if matches!(field, "brands" | "fullVersionList") {
        let entries = Parser::new(raw).parse::<List>().ok()?;
        if entries.len() > 8 {
            return None;
        }
        let mut brands = Vec::new();
        for entry in entries {
            let ListEntry::Item(item) = entry else {
                return None;
            };
            let BareItem::String(brand) = item.bare_item else {
                return None;
            };
            let Some(BareItem::String(version)) = item.params.get("v") else {
                return None;
            };
            if item.params.len() != 1 {
                return None;
            }
            brands.push(json!({"brand":brand.as_str(),"version":version.as_str()}));
        }
        return Some(json!(brands));
    }
    let item = Parser::new(raw).parse::<Item>().ok()?;
    if !item.params.is_empty() {
        return None;
    }
    match item.bare_item {
        BareItem::Boolean(value) if matches!(field, "mobile" | "wow64") => Some(json!(value)),
        BareItem::String(value) if !matches!(field, "mobile" | "wow64") => {
            Some(json!(value.as_str()))
        }
        _ => None,
    }
}

fn major(value: Option<&str>) -> Option<u16> {
    let ua = value?;
    for label in ["Chrome/", "Chromium/"] {
        if let Some((_, tail)) = ua.split_once(label) {
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            return digits.parse::<u16>().ok().filter(|major| *major > 0);
        }
    }
    None
}
fn identity_status(expected: &Value, actual: &Value) -> Status {
    if actual.is_null() {
        Status::Unavailable
    } else if expected == actual {
        Status::Match
    } else {
        Status::Mismatch
    }
}
fn compare_identity(
    profile: &BrowserProfileV1,
    identity: &SidecarIdentity,
    observed: &Value,
    fields: &mut Vec<Field>,
) -> Value {
    push(
        fields,
        "wireAcceptLanguage",
        basic_status(
            &json!(profile.accept_language),
            &observed["requestHeaders"]["accept-language"],
        ),
        "selected profile / actual request accept-language",
    );
    let requested = major(identity.requested_user_agent.as_deref());
    let navigator = major(observed["userAgent"].as_str());
    let wire = major(observed["requestHeaders"]["user-agent"].as_str());
    let native = json!(profile.native.chrome_major);
    for (field, actual) in [
        ("physicalBrowserMajor", json!(identity.browser_major)),
        ("reportedNativeMajor", json!(identity.native_major)),
        ("requestedUserAgentMajor", json!(requested)),
        ("navigatorUserAgentMajor", json!(navigator)),
        ("wireUserAgentMajor", json!(wire)),
    ] {
        push(
            fields,
            field,
            identity_status(&native, &actual),
            "physical engine / registry / actual UA observations",
        );
    }
    push(
        fields,
        "physicalBrowserFullVersion",
        identity_status(
            &json!(profile.native.full_version),
            &json!(identity.browser_version),
        ),
        "context.browser.version / native registry",
    );
    for (field, actual) in [
        ("requestedUserAgent", json!(identity.requested_user_agent)),
        ("navigatorUserAgent", observed["userAgent"].clone()),
        (
            "wireUserAgent",
            observed["requestHeaders"]["user-agent"].clone(),
        ),
    ] {
        push(
            fields,
            field,
            identity_status(&json!(profile.user_agent), &actual),
            "selected profile / actual UA observation",
        );
    }
    json!({"physicalBrowser":identity.browser_major,"native":profile.native.chrome_major,
        "requestedUserAgent":requested,"navigatorUserAgent":navigator,"wireUserAgent":wire})
}
fn compare_prior(application: &Value, fields: &mut Vec<Field>) -> Result<(), String> {
    for (key, nonempty) in [
        ("mismatched", Status::Mismatch),
        ("unavailable", Status::Unavailable),
        ("unsupported", Status::Unavailable),
    ] {
        let Some(value) = application.get(key) else {
            push(
                fields,
                &format!("profileApplication.{key}"),
                Status::Unavailable,
                "existing profile application report",
            );
            continue;
        };
        let entries = value
            .as_array()
            .filter(|entries| entries.len() <= 128)
            .ok_or_else(invalid)?;
        if entries
            .iter()
            .any(|entry| entry.as_str().is_none_or(|value| value.len() > 256))
        {
            return Err(invalid());
        }
        push(
            fields,
            &format!("profileApplication.{key}"),
            if entries.is_empty() {
                Status::Match
            } else {
                nonempty
            },
            "existing profile application report",
        );
    }
    Ok(())
}
fn worst(statuses: &[Status]) -> Status {
    for status in [Status::Invalid, Status::Mismatch, Status::Unavailable] {
        if statuses.contains(&status) {
            return status;
        }
    }
    if statuses.is_empty() {
        Status::Unavailable
    } else {
        Status::Match
    }
}
fn aggregate(fields: &[Field]) -> &'static str {
    let statuses: Vec<_> = fields.iter().map(|field| field.status).collect();
    match worst(&statuses) {
        Status::Invalid => "invalid",
        Status::Mismatch => "mismatched",
        Status::Unavailable => "incomplete",
        Status::Match => "matched",
    }
}

#[cfg(test)]
#[path = "browser_profile_observation_tests.rs"]
mod tests;

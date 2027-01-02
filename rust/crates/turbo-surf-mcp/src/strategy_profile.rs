//! Ordinary compatibility normalization, never an access-control retry policy.
use serde::Serialize;
use turbo_surf_core::fingerprint::{self, Profile};
use turbo_surf_page::strategy::Signals;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Selected,
    Retained,
    Unavailable,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Decision {
    pub action: Action,
    pub reason: &'static str,
    pub origin: String,
    pub applied: bool,
    pub committed: bool,
    pub attempted_compatibility_retry: bool,
    pub rollback: Option<&'static str>,
    policy: &'static str,
    scope: &'static str,
    retry_limit: u8,
    registry_major: u16,
    registry_full_version: &'static str,
    cross_engine_coherence_certified: bool,
    candidate_execution: &'static str,
    live_context_rebound: bool,
}
impl Decision {
    pub fn unavailable(&mut self, reason: &'static str) {
        self.action = Action::Unavailable;
        self.reason = reason;
    }
}

pub(super) fn origin(value: &str) -> Result<String, String> {
    if value.len() > 16384 || value.contains('\\') || value.chars().any(char::is_control) {
        return Err("Invalid compatibility profile URL".into());
    }
    let url = url::Url::parse(value).map_err(|_| "Invalid compatibility profile URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Invalid compatibility profile URL".into());
    }
    Ok(url.origin().ascii_serialization())
}

fn same_wire_identity(current: &Profile, baseline: &Profile) -> bool {
    current.user_agent == baseline.user_agent
        && current.chrome_major == baseline.chrome_major
        && current.full_version == baseline.full_version
        && current.sec_ch_ua == baseline.sec_ch_ua
        && current.sec_ch_ua_platform == baseline.sec_ch_ua_platform
        && current.accept_language == baseline.accept_language
        && current.device_memory == baseline.device_memory
}

fn classify(
    signals: &Signals,
    lock: Option<&'static str>,
    rate_limited: bool,
    drifted: bool,
) -> (Action, &'static str) {
    if let Some(reason) = lock {
        return (Action::Retained, reason);
    }
    if signals.usable() {
        return (Action::Retained, "usable-response");
    }
    if rate_limited || signals.status == 429 {
        return (Action::Retained, "retry-after-or-rate-limit");
    }
    // Auth and legal blocks cannot be repaired by a profile swap; retain
    // identity and let the caller handle credentials or jurisdiction.
    if matches!(signals.status, 401 | 407 | 451) {
        return (Action::Retained, "access-control-not-compatibility");
    }
    if signals.challenge || signals.denied {
        // Denial-driven matching: only when the caller has drifted off the
        // native baseline is there a known, validated alternative to try.
        return if drifted {
            (Action::Selected, "denial-with-identity-drift")
        } else {
            (Action::Retained, "access-control-not-compatibility")
        };
    }
    if !signals.vendors.is_empty() {
        return (Action::Retained, "vendor-evidence-not-identity-proof");
    }
    if !(200..300).contains(&signals.status) || signals.scripts == 0 {
        return (Action::Retained, "ordinary-render-evidence-unavailable");
    }
    if !drifted {
        return (Action::Retained, "already-native-baseline");
    }
    (Action::Selected, "implicit-profile-mismatch")
}

pub(super) fn decide(
    signals: &Signals,
    current: &Profile,
    lock: Option<&'static str>,
    rate_limited: bool,
) -> Result<Decision, String> {
    let baseline = fingerprint::default_profile();
    // Validate the fixed registry candidate before the caller can stage it.
    turbo_surf_core::browser_profile::resolve_identity(&baseline, None, None)?;
    let drifted = !same_wire_identity(current, &baseline);
    let (action, reason) = classify(signals, lock, rate_limited, drifted);
    Ok(Decision {
        action,
        reason,
        origin: origin(&signals.url)?,
        applied: false,
        committed: false,
        attempted_compatibility_retry: false,
        rollback: None,
        policy: "ordinary-native-baseline-v1",
        scope: "exact-origin",
        retry_limit: 1,
        registry_major: baseline.chrome_major,
        registry_full_version: baseline.full_version,
        cross_engine_coherence_certified: false,
        candidate_execution: "isolated-native-http-only",
        live_context_rebound: false,
    })
}

#[cfg(test)]
#[path = "strategy_profile_tests.rs"]
mod tests;

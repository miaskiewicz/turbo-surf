//! Validated context identity. No process-global mutable state is read here.
use serde_json::{json, Value};
use turbo_surf_core::browser_profile::{resolve_identity, ResolvedIdentity};

#[derive(Clone, Debug, PartialEq)]
pub struct RenderIdentity {
    resolved: ResolvedIdentity,
    request_ua: Option<String>,
    registry_ua: String,
}
impl Default for RenderIdentity {
    fn default() -> Self {
        Self::new(None, None).expect("native registry identity must validate")
    }
}
impl RenderIdentity {
    /// Fingerprint fields override registry values. Its UA overrides the session
    /// UA only in the navigator; native request UA keeps its existing meaning.
    pub fn new(user_agent: Option<&str>, fingerprint_json: Option<&str>) -> Result<Self, String> {
        let registry = turbo_surf_core::fingerprint::default_profile();
        let resolved = resolve_identity(&registry, user_agent, fingerprint_json)?;
        Ok(Self {
            resolved,
            request_ua: user_agent
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            registry_ua: registry.user_agent,
        })
    }
    /// The applied navigator UA, including any explicit fingerprint UA override.
    pub fn user_agent(&self) -> &str {
        self.resolved.fingerprint["userAgent"]
            .as_str()
            .expect("validated identity has a userAgent string")
    }
    /// The configured session request UA; None preserves native request defaults.
    pub fn request_user_agent(&self) -> Option<&str> {
        self.request_ua.as_deref()
    }
    pub(super) fn fingerprint(&self, locale: Option<&str>) -> String {
        let mut fingerprint = self.resolved.fingerprint.clone();
        if let Some(locale) = locale {
            fingerprint["languages"] = json!([locale]);
            fingerprint["locale"] = json!(locale);
        }
        fingerprint.to_string()
    }
    /// Configured identity sources, not a certificate of wire/browser equality.
    pub fn provenance(&self) -> Value {
        self.provenance_with_locale(None)
    }
    pub fn provenance_with_locale(&self, locale: Option<&str>) -> Value {
        let mut sources = self.resolved.provenance.clone();
        if locale.is_some() {
            sources.insert("languages".into(), "context-locale".into());
            sources.insert("locale".into(), "context-locale".into());
        }
        let request_ua = self.request_ua.as_deref().unwrap_or(&self.registry_ua);
        json!({
            "schemaVersion": 1,
            "binding": "context",
            "globalOverrides": "excluded",
            "effectiveNavigatorUA": self.user_agent(),
            "requestUA": request_ua,
            "requestUASource": if self.request_ua.is_some() { "session-user-agent" } else { "native-registry-fallback" },
            "requestUAObserved": false,
            "userAgentConflict": self.user_agent() != request_ua,
            "fieldSources": sources,
            "unsupported": self.resolved.unsupported,
            "localeOverride": locale,
        })
    }
}

#[cfg(test)]
#[path = "render_identity_tests.rs"]
mod tests;

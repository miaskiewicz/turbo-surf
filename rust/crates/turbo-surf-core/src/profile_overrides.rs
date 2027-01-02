//! Owned exact-origin native baseline choices. No caller headers are changed.
use super::ClientHints;
use crate::fingerprint::{self, Profile};
use std::collections::BTreeMap;
use std::sync::Arc;

const MAX_ORIGINS: usize = 128;

#[derive(Clone, Copy, Debug, Default)]
pub enum ProfileSelection {
    #[default]
    RegistryDefault,
    HostSelected,
}
impl ProfileSelection {
    pub fn profile_for(self, target: &str) -> Profile {
        match self {
            Self::RegistryDefault => fingerprint::default_profile(),
            Self::HostSelected => fingerprint::select(
                &crate::url::host_of(target).unwrap_or_else(|| target.to_owned()),
            ),
        }
    }
}

/// Only the existing measured registry baseline can be selected here.
#[derive(Clone, Debug, Default)]
pub struct ProfileOverrides(BTreeMap<String, Profile>);
impl ProfileOverrides {
    pub fn select_baseline(&mut self, url: &str) -> Result<(), String> {
        let origin = canonical_origin(url)?;
        if self.0.len() >= MAX_ORIGINS && !self.0.contains_key(&origin) {
            return Err("Native profile choices exceed 128 origins".into());
        }
        self.0.insert(origin, fingerprint::default_profile());
        Ok(())
    }
    pub fn contains(&self, url: &str) -> bool {
        self.get(url).is_some()
    }
    fn get(&self, url: &str) -> Option<&Profile> {
        self.0.get(&canonical_origin(url).ok()?)
    }
    pub fn snapshot(&self) -> BTreeMap<String, Profile> {
        self.0.clone()
    }
    pub fn profile_for(&self, url: &str, fallback: ProfileSelection) -> Profile {
        self.get(url)
            .cloned()
            .unwrap_or_else(|| fallback.profile_for(url))
    }
}
fn canonical_origin(value: &str) -> Result<String, String> {
    if value.len() > 16_384 || value.chars().any(char::is_control) || value.contains('\\') {
        return Err("Invalid native profile URL".into());
    }
    let url = url::Url::parse(value).map_err(|_| "Invalid native profile URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Native profile choice requires an HTTP(S) URL without credentials".into());
    }
    Ok(url.origin().ascii_serialization())
}

#[derive(Clone, Debug)]
pub(super) struct Selection {
    overrides: ProfileOverrides,
    fallback: ProfileSelection,
}
impl ClientHints {
    /// Freeze choices for this request/runtime. Mutable opt-ins and authority stay intact.
    pub fn with_profile_overrides(
        mut self,
        overrides: ProfileOverrides,
        fallback: ProfileSelection,
    ) -> Self {
        self.3 = Some(Arc::new(Selection {
            overrides,
            fallback,
        }));
        self
    }
    /// Select on every redirect hop; an unconfigured owner retains its existing default.
    pub fn selected_profile(&self, target: &str, fallback: &Profile) -> Profile {
        match &self.3 {
            Some(selection) => selection.overrides.profile_for(target, selection.fallback),
            None => fallback.clone(),
        }
    }
}

#[cfg(test)]
#[path = "profile_overrides_tests.rs"]
mod tests;

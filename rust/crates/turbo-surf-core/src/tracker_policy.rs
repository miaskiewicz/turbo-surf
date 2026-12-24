//! Dedicated, default-off tracker blocking. This does not change other policies.
use crate::host_patterns::HostPatterns;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A small curated vendor sample, not EasyList or a complete tracking taxonomy.
pub const TRACKER_LIST_VERSION: &str = "surf-0.8.11-v1";
pub const DEFAULT_TRACKER_HOSTS: &[&str] = &[
    "google-analytics.com",
    "*.google-analytics.com",
    "doubleclick.net",
    "*.doubleclick.net",
    "hotjar.com",
    "*.hotjar.com",
    "hotjar.io",
    "*.hotjar.io",
    "fpjs.io",
    "*.fpjs.io",
    "fingerprintjs.com",
    "*.fingerprintjs.com",
    "api-js.mixpanel.com",
    "api.mixpanel.com",
    "api-eu.mixpanel.com",
];
const MAX_PATTERNS: usize = 256;
const BLOCKED_REASON: &str = "Request blocked by tracker policy";

#[derive(Clone, Debug, Default)]
pub struct TrackerConfig {
    /// Enables only this policy; all other network and browser settings are independent.
    pub enabled: bool,
    /// None uses the curated list. Some(empty) intentionally removes all defaults.
    pub replace_hosts: Option<Vec<String>>,
    /// Appended to either the default or replacement block list.
    pub extra_hosts: Vec<String>,
    /// Exceptions to tracker blocking only; not exceptions to an egress allowlist.
    pub allow_hosts: Vec<String>,
}

/// A new configuration starts a new counter; its clones share that counter.
#[derive(Clone, Debug)]
pub struct TrackerPolicy {
    enabled: bool,
    denied: Option<HostPatterns>,
    allowed: Option<HostPatterns>,
    blocked: Arc<AtomicU64>,
}
impl Default for TrackerPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            denied: None,
            allowed: None,
            blocked: Arc::new(AtomicU64::new(0)),
        }
    }
}
fn patterns(hosts: &[String]) -> Result<Option<HostPatterns>, String> {
    if hosts.len() > MAX_PATTERNS {
        return Err("Tracker host list exceeds 256 patterns".into());
    }
    if hosts.is_empty() {
        return Ok(None);
    }
    HostPatterns::parse(hosts)
        .map(Some)
        .map_err(|_| "Invalid tracker host pattern".into())
}
impl TrackerPolicy {
    /// Validate supplied configuration even while disabled. No request occurs here.
    pub fn new(config: TrackerConfig) -> Result<Self, String> {
        if config.extra_hosts.len() > MAX_PATTERNS {
            return Err("Tracker extra list exceeds 256 patterns".into());
        }
        let mut denied = config.replace_hosts.unwrap_or_else(|| {
            DEFAULT_TRACKER_HOSTS
                .iter()
                .map(|host| (*host).into())
                .collect()
        });
        if denied.len().saturating_add(config.extra_hosts.len()) > MAX_PATTERNS {
            return Err("Tracker effective block list exceeds 256 patterns".into());
        }
        denied.extend(config.extra_hosts);
        Ok(Self {
            enabled: config.enabled,
            denied: patterns(&denied)?,
            allowed: patterns(&config.allow_hosts)?,
            blocked: Arc::new(AtomicU64::new(0)),
        })
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled()
    }
    /// Call once when admitting an actual request, not for status/probe display.
    /// URL syntax and general egress admission remain the caller's responsibility.
    /// Errors are static and never disclose the URL, credentials, query or host.
    pub fn check(&self, url: &str) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        if self
            .allowed
            .as_ref()
            .is_some_and(|allow| allow.matches_url(url))
        {
            return Ok(());
        }
        if self
            .denied
            .as_ref()
            .is_some_and(|deny| deny.matches_url(url))
        {
            let _ = self
                .blocked
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    Some(value.saturating_add(1))
                });
            return Err(BLOCKED_REASON);
        }
        Ok(())
    }
    pub fn blocked_count(&self) -> u64 {
        self.blocked.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list(hosts: &[&str]) -> Vec<String> {
        hosts.iter().map(|host| (*host).into()).collect()
    }
    fn custom() -> TrackerConfig {
        TrackerConfig {
            enabled: true,
            replace_hosts: Some(list(&["tracker.test", "*.tracker.test"])),
            ..Default::default()
        }
    }
    #[test]
    fn default_and_disabled_policy_do_not_block_count_or_validate_request_urls() {
        for policy in [
            TrackerPolicy::default(),
            TrackerPolicy::new(TrackerConfig::default()).unwrap(),
        ] {
            assert!(!policy.is_enabled());
            for url in [
                "https://google-analytics.com/collect?secret=value",
                "not a URL",
            ] {
                policy.check(url).unwrap();
            }
            assert_eq!(policy.blocked_count(), 0);
        }
    }
    #[test]
    fn explicit_flag_enables_only_the_curated_versioned_sample() {
        let policy = TrackerPolicy::new(TrackerConfig {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
        assert!(policy.is_enabled());
        assert_eq!(TRACKER_LIST_VERSION, "surf-0.8.11-v1");
        for url in [
            "https://google-analytics.com/collect",
            "https://www.google-analytics.com/collect",
            "https://stats.g.doubleclick.net/pixel",
            "https://api.fpjs.io/",
        ] {
            assert_eq!(policy.check(url), Err(BLOCKED_REASON));
        }
        for url in [
            "https://google.com/",
            "https://doubleclick.net.evil.test/",
            "https://normal.test/?url=https://google-analytics.com/",
        ] {
            policy.check(url).unwrap();
        }
        assert_eq!(policy.blocked_count(), 4);
    }
    #[test]
    fn replacement_and_extension_are_independent_and_empty_replacement_removes_defaults() {
        let mut config = custom();
        config.extra_hosts = list(&["extra.test"]);
        let policy = TrackerPolicy::new(config).unwrap();
        policy.check("https://google-analytics.com/").unwrap();
        assert!(policy.check("https://tracker.test/").is_err());
        assert!(policy.check("https://extra.test/").is_err());
        let empty = TrackerPolicy::new(TrackerConfig {
            enabled: true,
            replace_hosts: Some(vec![]),
            ..Default::default()
        })
        .unwrap();
        empty.check("https://google-analytics.com/").unwrap();
        assert_eq!(empty.blocked_count(), 0);
        let extension = TrackerPolicy::new(TrackerConfig {
            enabled: true,
            extra_hosts: list(&["extra.test"]),
            ..Default::default()
        })
        .unwrap();
        assert!(extension.check("https://extra.test/").is_err());
        assert!(extension
            .check("https://www.google-analytics.com/")
            .is_err());
    }
    #[test]
    fn explicit_allow_overrides_tracker_deny_without_broadening_other_hosts() {
        let mut config = custom();
        config.allow_hosts = list(&["safe.tracker.test", "*.safe.tracker.test"]);
        let policy = TrackerPolicy::new(config).unwrap();
        policy.check("https://safe.tracker.test/").unwrap();
        policy.check("https://a.safe.tracker.test/").unwrap();
        assert!(policy.check("https://unsafe.tracker.test/").is_err());
        assert!(policy.check("https://tracker.test/").is_err());
        assert_eq!(policy.blocked_count(), 2);
    }
    #[test]
    fn matching_respects_host_boundaries_not_url_substrings() {
        let policy = TrackerPolicy::new(custom()).unwrap();
        for url in [
            "https://nottracker.test/",
            "https://tracker.test.evil.test/",
            "https://ordinary.test/tracker.test",
            "https://ordinary.test/?host=tracker.test",
        ] {
            policy.check(url).unwrap();
        }
        assert!(policy.check("https://nested.tracker.test/").is_err());
        assert_eq!(policy.blocked_count(), 1);
    }
    #[test]
    fn malformed_config_is_rejected_even_when_disabled_and_lists_are_bounded() {
        for host in [
            "bad host",
            "tracker.test/path",
            "https://tracker.test",
            "bad\u{0}host",
        ] {
            for field in 0..3 {
                let mut config = TrackerConfig::default();
                match field {
                    0 => config.replace_hosts = Some(list(&[host])),
                    1 => config.extra_hosts = list(&[host]),
                    _ => config.allow_hosts = list(&[host]),
                }
                assert!(TrackerPolicy::new(config).is_err(), "{host:?}/{field}");
            }
        }
        for field in 0..3 {
            let mut config = TrackerConfig::default();
            let hosts = vec!["tracker.test".into(); 257];
            match field {
                0 => config.replace_hosts = Some(hosts),
                1 => config.extra_hosts = hosts,
                _ => config.allow_hosts = hosts,
            }
            assert!(TrackerPolicy::new(config).is_err());
        }
        let exact = TrackerPolicy::new(TrackerConfig {
            enabled: true,
            replace_hosts: Some((0..256).map(|n| format!("tracker{n}.test")).collect()),
            ..Default::default()
        })
        .unwrap();
        assert!(exact.check("https://tracker0.test/").is_err());
        assert!(TrackerPolicy::new(TrackerConfig {
            extra_hosts: vec!["extra.test".into(); 256],
            ..Default::default()
        })
        .is_err());
    }
    #[test]
    fn clones_share_saturating_denial_counts_and_errors_do_not_reveal_secrets() {
        let policy = TrackerPolicy::new(custom()).unwrap();
        let cloned = policy.clone();
        assert_eq!(
            cloned.check("https://user:secret@tracker.test/secret?token=secret"),
            Err(BLOCKED_REASON)
        );
        assert_eq!(policy.blocked_count(), 1);
        policy.blocked.store(u64::MAX - 1, Ordering::Relaxed);
        assert!(cloned.check("https://tracker.test/").is_err());
        assert!(policy.check("https://tracker.test/").is_err());
        assert_eq!(cloned.blocked_count(), u64::MAX);
        policy.check("https://normal.test/").unwrap();
        assert_eq!(policy.blocked_count(), u64::MAX);
        assert_eq!(TrackerPolicy::new(custom()).unwrap().blocked_count(), 0);
    }
}

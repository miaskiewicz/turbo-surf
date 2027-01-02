//! Owned request authority. Transport clones retain it across tasks and threads.
use crate::{
    host_patterns::HostPatterns,
    tracker_policy::{TrackerConfig, TrackerPolicy},
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, RwLock,
};

#[derive(Clone)]
pub struct NetworkAccess(Arc<State>);

struct State {
    parent: Option<NetworkAccess>,
    hosts: Mutex<Hosts>,
    trackers: RwLock<Trackers>,
    tracker_drops: AtomicU64,
}

struct Trackers {
    config: TrackerConfig,
    policy: TrackerPolicy,
}

#[derive(Default)]
struct Hosts {
    source: Option<Vec<String>>,
    compiled: Option<HostPatterns>,
    frozen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessDenied {
    DomainNotAllowed,
    TrackerBlocked,
}

impl std::fmt::Display for AccessDenied {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = match self {
            Self::DomainNotAllowed => "DOMAIN_NOT_ALLOWED",
            Self::TrackerBlocked => "TRACKER_BLOCKED",
        };
        write!(
            out,
            "{{\"code\":\"{code}\",\"message\":\"Request blocked by session network policy\"}}"
        )
    }
}

impl std::fmt::Debug for NetworkAccess {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("NetworkAccess")
            .field("domain_restricted", &self.domain_restricted())
            .field("tracker_drops", &self.blocked_tracker_count())
            .finish_non_exhaustive()
    }
}

impl Default for NetworkAccess {
    fn default() -> Self {
        Self::new(None)
    }
}

impl NetworkAccess {
    fn new(parent: Option<Self>) -> Self {
        Self(Arc::new(State {
            parent,
            hosts: Mutex::new(Hosts::default()),
            trackers: RwLock::new(Trackers {
                config: TrackerConfig::default(),
                policy: TrackerPolicy::default(),
            }),
            tracker_drops: AtomicU64::new(0),
        }))
    }

    /// Clones share authority; even identical independent policies do not.
    pub fn same_authority(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// New sessions may narrow an inherited authority; they cannot remove it.
    pub fn fork(&self) -> Self {
        let child = Self::new(Some(self.clone()));
        child
            .set_trackers(self.tracker_config())
            .expect("validated tracker configuration");
        child
    }

    /// Validate the whole update before changing either independent policy.
    pub fn configure(
        &self,
        patterns: Option<&[String]>,
        trackers: Option<TrackerConfig>,
    ) -> Result<(), String> {
        let compiled = patterns.map(HostPatterns::parse).transpose()?;
        let tracker_update = trackers
            .map(|config| {
                TrackerPolicy::new(config.clone()).map(|policy| Trackers { config, policy })
            })
            .transpose()?;
        let mut hosts = self.0.hosts.lock().unwrap();
        if let Some(patterns) = patterns {
            let changed = hosts.source.as_deref() != Some(patterns);
            if changed && (hosts.frozen || hosts.source.is_some()) {
                return Err(
                    "The session host allowlist is immutable after configuration or network use"
                        .into(),
                );
            }
            hosts.source = Some(patterns.to_vec());
            hosts.compiled = compiled;
        }
        if let Some(trackers) = tracker_update {
            *self.0.trackers.write().unwrap() = trackers;
        }
        Ok(())
    }

    /// Fix the allowlist before the first request. Identical repeats are inert.
    pub fn set_allowed_hosts(&self, patterns: &[String]) -> Result<(), String> {
        self.configure(Some(patterns), None)
    }

    /// This switch changes tracker admission only, never a host allowlist.
    pub fn set_trackers(&self, config: TrackerConfig) -> Result<(), String> {
        self.configure(None, Some(config))
    }

    pub fn tracker_config(&self) -> TrackerConfig {
        self.0.trackers.read().unwrap().config.clone()
    }

    pub fn domain_restricted(&self) -> bool {
        self.0.hosts.lock().unwrap().compiled.is_some()
            || self.0.parent.as_ref().is_some_and(Self::domain_restricted)
    }

    /// Manual redirect admission is needed for either independent policy.
    pub fn needs_hop_admission(&self) -> bool {
        self.domain_restricted() || self.0.trackers.read().unwrap().policy.enabled()
    }

    pub fn blocked_tracker_count(&self) -> u64 {
        self.0.tracker_drops.load(Ordering::Relaxed)
    }

    fn check_domains(&self, target: &str) -> Result<(), AccessDenied> {
        self.0.hosts.lock().unwrap().frozen = true;
        if let Some(parent) = &self.0.parent {
            parent.check_domains(target)?;
        }
        if self
            .0
            .hosts
            .lock()
            .unwrap()
            .compiled
            .as_ref()
            .is_some_and(|allowed| !allowed.matches_url(target))
        {
            return Err(AccessDenied::DomainNotAllowed);
        }
        Ok(())
    }

    /// Call before cache access, DNS, a connection or a redirect hop.
    pub fn check(&self, target: &str) -> Result<(), AccessDenied> {
        self.check_domains(target)?;
        if self
            .0
            .trackers
            .read()
            .unwrap()
            .policy
            .check(target)
            .is_err()
        {
            let _ =
                self.0
                    .tracker_drops
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                        Some(count.saturating_add(1))
                    });
            return Err(AccessDenied::TrackerBlocked);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn authority_identity_preserves_clones_but_separates_sessions() {
        let access = NetworkAccess::default();
        assert!(access.same_authority(&access.clone()));
        assert!(!access.same_authority(&NetworkAccess::default()));
        assert!(!access.same_authority(&access.fork()));
    }

    #[test]
    fn absent_is_neutral_but_first_network_use_freezes_the_authority() {
        let access = NetworkAccess::default();
        assert!(!access.domain_restricted());
        assert!(!access.needs_hop_admission());
        assert_eq!(access.check("https://any.test/"), Ok(()));
        assert!(access.set_allowed_hosts(&hosts(&["any.test"])).is_err());
        assert_eq!(access.blocked_tracker_count(), 0);
        assert!(format!("{access:?}").contains("false"));
    }

    #[test]
    fn configured_hosts_are_fixed_across_clones_and_repeats_do_not_widen() {
        let access = NetworkAccess::default();
        let allowed = hosts(&["*.example.test"]);
        access.set_allowed_hosts(&allowed).unwrap();
        access.set_allowed_hosts(&allowed).unwrap();
        assert!(access.set_allowed_hosts(&hosts(&["wider.test"])).is_err());
        let clone = access.clone();
        assert!(clone.domain_restricted());
        assert!(clone.needs_hop_admission());
        assert_eq!(clone.check("https://a.example.test/x"), Ok(()));
        assert_eq!(clone.check("https://example.test"), Ok(()));
        assert_eq!(
            clone.check("https://example.test.evil/"),
            Err(AccessDenied::DomainNotAllowed)
        );
        assert!(access.set_allowed_hosts(&hosts(&["evil.test"])).is_err());
        access.set_allowed_hosts(&allowed).unwrap();
        assert!(access.set_allowed_hosts(&[]).is_err());
    }

    #[test]
    fn children_can_only_intersect_parent_rules_and_keep_the_parent_lifetime() {
        let root = NetworkAccess::default();
        root.set_allowed_hosts(&hosts(&["*.example.test"])).unwrap();
        let child = root.fork();
        child
            .set_allowed_hosts(&hosts(&["a.example.test", "evil.test"]))
            .unwrap();
        drop(root);
        assert!(child.domain_restricted());
        assert_eq!(child.check("https://a.example.test"), Ok(()));
        assert_eq!(
            child.check("https://b.example.test"),
            Err(AccessDenied::DomainNotAllowed)
        );
        assert_eq!(
            child.check("https://evil.test"),
            Err(AccessDenied::DomainNotAllowed)
        );
    }

    #[test]
    fn tracker_switch_is_independent_and_counts_survive_toggle_and_saturate() {
        let access = NetworkAccess::default();
        let config = TrackerConfig {
            enabled: true,
            replace_hosts: Some(hosts(&["tracker.test"])),
            ..Default::default()
        };
        access.set_trackers(config.clone()).unwrap();
        assert!(!access.domain_restricted());
        assert!(access.needs_hop_admission());
        assert_eq!(
            access.check("https://tracker.test/beacon"),
            Err(AccessDenied::TrackerBlocked)
        );
        let child = access.fork();
        assert!(child.needs_hop_admission());
        assert_eq!(
            child.check("https://tracker.test/x"),
            Err(AccessDenied::TrackerBlocked)
        );
        assert_eq!(child.blocked_tracker_count(), 1);
        assert_eq!(access.blocked_tracker_count(), 1);
        access.set_trackers(TrackerConfig::default()).unwrap();
        assert!(!access.needs_hop_admission());
        assert_eq!(access.check("https://tracker.test/x"), Ok(()));
        assert_eq!(access.blocked_tracker_count(), 1);
        access.set_trackers(config).unwrap();
        access.0.tracker_drops.store(u64::MAX, Ordering::Relaxed);
        assert!(access.check("https://tracker.test").is_err());
        assert_eq!(access.blocked_tracker_count(), u64::MAX);
        assert_eq!(child.blocked_tracker_count(), 1);
    }

    #[test]
    fn whole_updates_are_atomic_and_snapshot_copies_cannot_change_authority() {
        let access = NetworkAccess::default();
        let valid_hosts = hosts(&["allowed.test"]);
        let invalid_tracker = TrackerConfig {
            enabled: true,
            extra_hosts: hosts(&["bad/path"]),
            ..Default::default()
        };
        assert!(access
            .configure(Some(&valid_hosts), Some(invalid_tracker))
            .is_err());
        assert!(!access.domain_restricted());
        access
            .set_trackers(TrackerConfig {
                enabled: true,
                replace_hosts: Some(hosts(&["tracker.test"])),
                ..Default::default()
            })
            .unwrap();
        assert!(access.check("https://tracker.test").is_err());
        let before = access.tracker_config();
        assert!(access
            .configure(Some(&valid_hosts), Some(TrackerConfig::default()))
            .is_err());
        assert!(access.tracker_config().enabled);
        assert_eq!(access.blocked_tracker_count(), 1);
        let mut snapshot = access.tracker_config();
        snapshot.enabled = false;
        snapshot.replace_hosts.as_mut().unwrap().clear();
        assert_eq!(access.tracker_config().replace_hosts, before.replace_hosts);
        access.configure(None, Some(snapshot)).unwrap();
        assert_eq!(access.check("https://tracker.test"), Ok(()));
        assert_eq!(access.blocked_tracker_count(), 1);
    }

    #[test]
    fn inherited_denial_still_freezes_child_and_tracker_switches_are_local() {
        let root = NetworkAccess::default();
        root.set_allowed_hosts(&hosts(&["allowed.test"])).unwrap();
        let child = root.fork();
        assert!(child.check("https://blocked.test").is_err());
        assert!(child.set_allowed_hosts(&hosts(&["allowed.test"])).is_err());
        let root = NetworkAccess::default();
        root.set_trackers(TrackerConfig {
            enabled: true,
            replace_hosts: Some(hosts(&["tracker.test"])),
            ..Default::default()
        })
        .unwrap();
        let child = root.fork();
        child.set_trackers(TrackerConfig::default()).unwrap();
        assert!(!child.needs_hop_admission());
        assert_eq!(child.check("https://tracker.test"), Ok(()));
        assert!(root.check("https://tracker.test").is_err());
        assert_eq!(child.blocked_tracker_count(), 0);
    }

    #[test]
    fn tracker_allow_override_never_overrides_domain_rules_or_installs_bad_config() {
        let access = NetworkAccess::default();
        access.set_allowed_hosts(&hosts(&["allowed.test"])).unwrap();
        access
            .set_trackers(TrackerConfig {
                enabled: true,
                allow_hosts: hosts(&["tracker.test"]),
                replace_hosts: Some(hosts(&["tracker.test"])),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            access.check("https://tracker.test"),
            Err(AccessDenied::DomainNotAllowed)
        );
        assert_eq!(access.blocked_tracker_count(), 0);
        assert!(access
            .set_trackers(TrackerConfig {
                enabled: true,
                extra_hosts: hosts(&["bad/path"]),
                ..Default::default()
            })
            .is_err());
        assert!(access.needs_hop_admission());
        for denial in [AccessDenied::DomainNotAllowed, AccessDenied::TrackerBlocked] {
            let value: serde_json::Value = serde_json::from_str(&denial.to_string()).unwrap();
            assert!(
                value["code"].as_str().unwrap().ends_with("ALLOWED")
                    || value["code"] == "TRACKER_BLOCKED"
            );
            assert!(!value.to_string().contains("tracker.test"));
        }
    }
}

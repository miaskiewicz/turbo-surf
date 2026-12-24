//! Optional host-owned egress admission, fixed on first native network use.
//!
//! `TURBO_SURF_ALLOWED_ORIGINS` is a JSON array of exact HTTP(S)/WS(S) origins.
//! An absent variable preserves unrestricted browsing; invalid or empty policy
//! denies all network origins. Guest code cannot change the captured policy.
use std::collections::BTreeSet;
use std::sync::OnceLock;

tokio::task_local! {
    static SESSION_ACCESS: crate::network_access::NetworkAccess;
}

/// Scope directly awaited legacy helpers; spawned work must carry an owned handle.
pub async fn scope<F: std::future::Future>(
    access: crate::network_access::NetworkAccess,
    future: F,
) -> F::Output {
    SESSION_ACCESS.scope(access, future).await
}

pub fn current_access() -> Option<crate::network_access::NetworkAccess> {
    SESSION_ACCESS.try_with(Clone::clone).ok()
}

const VARIABLE: &str = "TURBO_SURF_ALLOWED_ORIGINS";
const BLOCKED: &str = "Network origin blocked by host policy";
const INVALID: &str = "Invalid host network origin policy";

#[derive(Default)]
struct Policy {
    allowed: Option<Result<BTreeSet<String>, ()>>,
}

impl Policy {
    fn parse(value: Option<&str>) -> Self {
        Self {
            allowed: value.map(|value| {
                serde_json::from_str::<Vec<String>>(value)
                    .map_err(|_| ())?
                    .iter()
                    .map(|value| origin(value, true))
                    .collect()
            }),
        }
    }

    fn check(&self, target: &str) -> Result<(), &'static str> {
        match &self.allowed {
            None => Ok(()),
            Some(Err(())) => Err(INVALID),
            Some(Ok(allowed)) => origin(target, false)
                .ok()
                .filter(|target| allowed.contains(target))
                .map(|_| ())
                .ok_or(BLOCKED),
        }
    }
}

fn validate_origin_entry(value: &str) -> Result<(), ()> {
    let (_, authority) = value.split_once("://").ok_or(())?;
    if value.trim() != value
        || value.chars().any(char::is_control)
        || value.contains('\\')
        || authority
            .find('/')
            .is_some_and(|index| &authority[index..] != "/")
    {
        return Err(());
    }
    Ok(())
}

fn origin(value: &str, entry: bool) -> Result<String, ()> {
    if entry {
        validate_origin_entry(value)?;
    }
    let url = url::Url::parse(value).map_err(|_| ())?;
    let valid = matches!(url.scheme(), "http" | "https" | "ws" | "wss")
        && url.host_str().is_some_and(|host| !host.contains('*'))
        && url.username().is_empty()
        && url.password().is_none()
        && (!entry || url.path() == "/" && url.query().is_none() && url.fragment().is_none());
    if !valid {
        return Err(());
    }
    Ok(url.origin().ascii_serialization())
}

fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| match std::env::var(VARIABLE) {
        Ok(value) => Policy::parse(Some(&value)),
        Err(std::env::VarError::NotPresent) => Policy::default(),
        Err(std::env::VarError::NotUnicode(_)) => Policy {
            allowed: Some(Err(())),
        },
    })
}

/// Recognize native admission failures without inspecting or repeating a URL.
pub fn is_denial(error: &str) -> bool {
    let message = error.strip_prefix("Network: ").unwrap_or(error);
    matches!(
        message,
        BLOCKED
            | INVALID
            | "Session domain blocked by host policy"
            | "Request blocked by tracker policy"
    ) || message.starts_with("{\"code\":\"DOMAIN_NOT_ALLOWED\"")
        || message.starts_with("{\"code\":\"TRACKER_BLOCKED\"")
}

/// Whether the host selected restricted networking, including invalid policy.
pub fn configured() -> bool {
    policy().allowed.is_some()
        || SESSION_ACCESS
            .try_with(|access| access.domain_restricted())
            .unwrap_or(false)
}

/// Admit a real network URL before cache access, name resolution or transport.
/// Error strings contain no URL, credentials, path or query material.
pub fn check(target: &str) -> Result<(), &'static str> {
    policy().check(target)?;
    if let Some(access) = current_access() {
        access.check(target).map_err(|error| match error {
            crate::network_access::AccessDenied::DomainNotAllowed => {
                "Session domain blocked by host policy"
            }
            crate::network_access::AccessDenied::TrackerBlocked => {
                "Request blocked by tracker policy"
            }
        })?;
    }
    Ok(())
}

/// Explicit authority wins over task context; the process policy always applies.
pub fn check_with_access(
    target: &str,
    access: Option<&crate::network_access::NetworkAccess>,
) -> Result<(), String> {
    policy().check(target).map_err(str::to_owned)?;
    if let Some(access) = access {
        access.check(target).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_authorities_are_nested_isolated_and_tracker_only_is_not_domain_restriction() {
        use crate::{network_access::NetworkAccess, tracker_policy::TrackerConfig};
        assert!(current_access().is_none());
        let first = NetworkAccess::default();
        first.set_allowed_hosts(&["first.test".into()]).unwrap();
        let second = NetworkAccess::default();
        second.set_allowed_hosts(&["second.test".into()]).unwrap();
        scope(first.clone(), async {
            assert!(configured());
            assert!(check("https://first.test").is_ok());
            let error = check("https://second.test").unwrap_err();
            assert!(is_denial(error));
            let error =
                check_with_access("https://second.test", current_access().as_ref()).unwrap_err();
            assert!(is_denial(&error));
            assert!(is_denial(&format!("Network: {error}")));
            scope(second, async {
                assert!(check("https://second.test").is_ok());
                assert!(check("https://first.test").is_err());
            })
            .await;
            assert!(check("https://first.test").is_ok());
            assert!(tokio::spawn(async { current_access().is_none() })
                .await
                .unwrap());
        })
        .await;
        assert!(current_access().is_none());
        let tracker = NetworkAccess::default();
        tracker
            .set_trackers(TrackerConfig {
                enabled: true,
                replace_hosts: Some(vec!["tracker.test".into()]),
                ..Default::default()
            })
            .unwrap();
        scope(tracker.clone(), async {
            assert!(!configured());
            assert!(is_denial(check("https://tracker.test").unwrap_err()));
            assert!(is_denial(
                &check_with_access("https://tracker.test", Some(&tracker)).unwrap_err()
            ));
            assert!(!is_denial("ordinary network failure"));
        })
        .await;
        assert_eq!(tracker.blocked_tracker_count(), 2);
    }

    #[test]
    fn absent_policy_is_neutral_and_exact_origins_are_canonical() {
        assert!(Policy::parse(None).check("anything").is_ok());
        let policy = Policy::parse(Some(
            r#"["https://EXAMPLE.test:443","http://localhost:3301","ws://localhost:3301"]"#,
        ));
        for target in [
            "https://example.test/path?secret=value",
            "http://localhost:3301/",
            "ws://localhost:3301/socket",
        ] {
            assert!(policy.check(target).is_ok(), "{target}");
        }
        for target in [
            "https://example.test.evil/",
            "http://example.test/",
            "https://example.test:444/",
            "http://localhost:3302/",
            "wss://localhost:3301/",
            "https://user@example.test/",
            "data:text/plain,x",
        ] {
            assert_eq!(policy.check(target), Err(BLOCKED));
        }
    }

    #[test]
    fn invalid_or_empty_configuration_never_falls_back_to_unrestricted() {
        for value in [
            "",
            "null",
            "{}",
            "[1]",
            "not-json",
            r#"["https://*.test"]"#,
            r#"["https://user:secret@example.test"]"#,
            r#"["https://example.test/path"]"#,
            r#"["https://example.test/?secret=value"]"#,
            r#"["https://example.test/#fragment"]"#,
            r#"["file:///tmp"]"#,
            r#"["https://example.test/a/.."]"#,
            r#"["https://example.test/."]"#,
            r#"[" https://example.test"]"#,
            r#"["https://example.test","invalid"]"#,
        ] {
            assert_eq!(
                Policy::parse(Some(value)).check("https://example.test/"),
                Err(INVALID)
            );
        }
        assert_eq!(
            Policy::parse(Some("[]")).check("https://example.test/"),
            Err(BLOCKED)
        );
    }
}

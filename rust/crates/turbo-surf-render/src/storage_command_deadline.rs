//! Host-only leases stop expired or canceled storage work before publication.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

static NEXT_COMMAND: AtomicU64 = AtomicU64::new(1);
#[derive(Clone)]
struct Active {
    token: u64,
    deadline: Instant,
    canceled: Arc<AtomicBool>,
}
#[derive(Clone, Default)]
pub(super) struct CommandScope(Rc<RefCell<Option<Active>>>);
pub(super) struct Lease {
    scope: CommandScope,
    token: u64,
}
impl CommandScope {
    pub(super) fn issue(
        &self,
        deadline: Instant,
        canceled: Arc<AtomicBool>,
    ) -> Result<Lease, String> {
        let token = NEXT_COMMAND
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| "Storage command token space exhausted")?;
        self.0.replace(Some(Active {
            token,
            deadline,
            canceled,
        }));
        Ok(Lease {
            scope: self.clone(),
            token,
        })
    }
    pub(super) fn cancel(&self) {
        self.0.replace(None);
    }
    pub(super) fn validate(&self, token: &str) -> Result<(), String> {
        self.validate_at(token, Instant::now())
    }
    fn validate_at(&self, token: &str, now: Instant) -> Result<(), String> {
        let token = token
            .parse::<u64>()
            .map_err(|_| "Invalid storage command token")?;
        let active = self.0.borrow();
        let active = active
            .as_ref()
            .ok_or("Storage command is canceled or retired")?;
        if active.token != token {
            return Err("Storage command token is stale".into());
        }
        if active.canceled.load(Ordering::Acquire) {
            return Err("Storage command canceled before commit".into());
        }
        if now >= active.deadline {
            return Err("Storage command deadline expired before commit".into());
        }
        Ok(())
    }
}
impl Lease {
    pub(super) fn token(&self) -> String {
        self.token.to_string()
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut active = self.scope.0.borrow_mut();
        if active
            .as_ref()
            .is_some_and(|active| active.token == self.token)
        {
            *active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn lease_drop_cancels_old_work_without_canceling_a_new_command() {
        let scope = CommandScope::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        let first = scope.issue(deadline, Default::default()).unwrap();
        let first_token = first.token();
        scope.validate(&first_token).unwrap();
        let second = scope.issue(deadline, Default::default()).unwrap();
        assert_ne!(first_token, second.token());
        assert!(scope.validate(&first_token).unwrap_err().contains("stale"));
        drop(first);
        scope.validate(&second.token()).unwrap();
        let second_token = second.token();
        drop(second);
        assert!(scope
            .validate(&second_token)
            .unwrap_err()
            .contains("canceled"));
    }
    #[test]
    fn commit_checks_exact_monotonic_deadline_and_explicit_retirement() {
        let scope = CommandScope::default();
        let now = Instant::now();
        let lease = scope.issue(now, Default::default()).unwrap();
        assert!(scope
            .validate_at(&lease.token(), now)
            .unwrap_err()
            .contains("expired"));
        assert!(scope
            .validate_at("not-a-token", now)
            .unwrap_err()
            .contains("Invalid"));
        scope.cancel();
        assert!(scope
            .validate(&lease.token())
            .unwrap_err()
            .contains("canceled"));
    }
    #[test]
    fn staging_cancellation_is_observed_without_waiting_for_future_drop() {
        let scope = CommandScope::default();
        let flag = Arc::new(AtomicBool::new(false));
        let lease = scope
            .issue(Instant::now() + Duration::from_secs(30), flag.clone())
            .unwrap();
        scope.validate(&lease.token()).unwrap();
        flag.store(true, Ordering::Release);
        assert!(scope
            .validate(&lease.token())
            .unwrap_err()
            .contains("canceled before commit"));
        // A later command uses its own flag and cannot revive the old token.
        let next = scope
            .issue(Instant::now() + Duration::from_secs(30), Default::default())
            .unwrap();
        scope.validate(&next.token()).unwrap();
        assert!(scope
            .validate(&lease.token())
            .unwrap_err()
            .contains("stale"));
    }
}

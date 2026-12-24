//! Context-owned connectivity; cloned tabs share it, API contexts can fork it.
#[derive(Clone, Debug)]
pub struct NetworkConditions {
    offline: tokio::sync::watch::Sender<bool>,
    access: crate::network_access::NetworkAccess,
}

impl Default for NetworkConditions {
    fn default() -> Self {
        let (sender, _) = tokio::sync::watch::channel(false);
        Self {
            offline: sender,
            access: Default::default(),
        }
    }
}

impl NetworkConditions {
    /// API contexts keep the same authority while forking connectivity state.
    pub fn independent(&self) -> Self {
        Self {
            access: self.access.clone(),
            ..Default::default()
        }
    }
    pub fn with_access(mut self, access: crate::network_access::NetworkAccess) -> Self {
        self.access = access;
        self
    }
    pub fn access(&self) -> crate::network_access::NetworkAccess {
        self.access.clone()
    }
    pub fn check_url(&self, target: &str) -> Result<(), String> {
        self.check().map_err(str::to_owned)?;
        self.access.check(target).map_err(|error| error.to_string())
    }

    pub fn is_offline(&self) -> bool {
        *self.offline.borrow()
    }

    /// Return whether an actual transition occurred.
    pub fn set_offline(&self, offline: bool) -> bool {
        self.offline.send_if_modified(|current| {
            if *current == offline {
                return false;
            }
            *current = offline;
            true
        })
    }

    pub fn check(&self) -> Result<(), &'static str> {
        if self.is_offline() {
            Err("Network is offline")
        } else {
            Ok(())
        }
    }

    /// Only established WebSocket traffic waits; HTTP never queues for replay.
    pub async fn wait_online(&self) {
        let mut receiver = self.offline.subscribe();
        let _ = receiver.wait_for(|offline| !*offline).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_connectivity_keeps_the_same_immutable_network_authority() {
        let original = NetworkConditions::default();
        original
            .access()
            .set_allowed_hosts(&["allowed.test".into()])
            .unwrap();
        original.set_offline(true);
        let separate = original.independent();
        assert!(!separate.is_offline());
        assert!(original.is_offline());
        assert!(separate.check_url("https://allowed.test").is_ok());
        assert!(separate
            .check_url("https://other.test")
            .unwrap_err()
            .contains("DOMAIN_NOT_ALLOWED"));
        assert!(original
            .access()
            .set_allowed_hosts(&["other.test".into()])
            .is_err());
        assert!(original.check_url("https://allowed.test").is_err());
        let other = NetworkConditions::default().with_access(separate.access());
        assert!(other.check_url("https://other.test").is_err());
    }

    #[tokio::test]
    async fn clones_share_transitions_without_losing_reconnect_notifications() {
        let state = NetworkConditions::default();
        let clone = state.clone();
        assert!(state.set_offline(true));
        assert!(!state.set_offline(true));
        assert!(clone.check().is_err());
        let waiting = tokio::spawn(async move {
            clone.wait_online().await;
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        assert!(state.set_offline(false));
        waiting.await.unwrap();
        state.wait_online().await;
        assert!(!state.set_offline(false));
    }
}

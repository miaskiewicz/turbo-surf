//! Diagnostic hint state keeps host authority, never live response caches.
use super::{ClientHints, HintState};
use std::sync::{Arc, Mutex};

impl ClientHints {
    /// Copy origin opt-ins and trusted transport construction, with fresh pools.
    /// Host authority/offline revocation remain shared; preference reads are rebound by storage.
    pub fn isolated_snapshot(&self) -> Result<Self, String> {
        let origins = {
            let origins = self
                .0
                .origins
                .lock()
                .map_err(|_| "Client hint state unavailable")?;
            if origins.len() > 4096 {
                return Err("Diagnostic client hint snapshot exceeds 4096 origins".into());
            }
            let mut bytes = 0usize;
            for (origin, names) in origins.iter() {
                for size in std::iter::once(origin.len()).chain(names.iter().map(String::len)) {
                    bytes = bytes
                        .checked_add(size)
                        .filter(|bytes| *bytes <= 1024 * 1024)
                        .ok_or("Diagnostic client hint snapshot exceeds 1 MiB")?;
                }
            }
            origins.clone()
        };
        Ok(Self(
            Arc::new(HintState {
                origins: Mutex::new(origins),
                builder: self.0.builder.clone(),
                trust_anchor: self.0.trust_anchor.clone(),
                ..Default::default()
            }),
            self.1.clone(),
            None,
            self.3.clone(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn snapshot_has_independent_opt_ins_and_no_live_preference_capture() {
        let original = ClientHints::default().with_color_scheme(|| Some(true));
        original.observe("https://one.test/", Some("Sec-CH-UA-Arch"), false);
        let snapshot = original.isolated_snapshot().unwrap();
        assert!(!Arc::ptr_eq(&snapshot.0, &original.0));
        assert_eq!(
            *snapshot.0.origins.lock().unwrap(),
            *original.0.origins.lock().unwrap()
        );
        assert!(snapshot.2.is_none());
        snapshot.observe("https://two.test/", Some("Sec-CH-UA-Bitness"), false);
        assert_eq!(original.0.origins.lock().unwrap().len(), 1);
        assert_eq!(snapshot.0.origins.lock().unwrap().len(), 2);
        original.set_offline(true);
        assert!(snapshot.is_offline());
        original.set_offline(false);
        assert!(!snapshot.is_offline());
    }

    #[tokio::test]
    async fn snapshot_preserves_factory_and_trust_with_new_runtime_pools() {
        let original = ClientHints::with_client_builder(|| Ok(crate::net::client_builder()));
        let mut owned = Arc::try_unwrap(original.0).ok().unwrap();
        owned.trust_anchor = Some(vec![1, 2, 3]);
        let original = ClientHints(Arc::new(owned), Default::default(), None, None);
        let client = crate::net::client_builder().build().unwrap();
        *original.0.client.lock().unwrap() =
            Some((tokio::runtime::Handle::current().id(), client.clone()));
        *original.0.upload_client.lock().unwrap() =
            Some((tokio::runtime::Handle::current().id(), client));
        let snapshot = original.isolated_snapshot().unwrap();
        assert!(Arc::ptr_eq(
            original.0.builder.as_ref().unwrap(),
            snapshot.0.builder.as_ref().unwrap()
        ));
        assert_eq!(snapshot.0.trust_anchor, Some(vec![1, 2, 3]));
        assert!(snapshot.0.client.lock().unwrap().is_none());
        assert!(snapshot.0.upload_client.lock().unwrap().is_none());
        assert!(original.0.client.lock().unwrap().is_some());
        let access = original.network_conditions().access();
        access.set_allowed_hosts(&["allowed.test".into()]).unwrap();
        assert!(snapshot
            .network_conditions()
            .check_url("https://other.test/")
            .is_err());
        assert!(snapshot
            .network_conditions()
            .check_url("https://allowed.test/")
            .is_ok());
    }

    #[test]
    fn oversized_and_poisoned_origin_state_fails_without_partial_copy() {
        let original = ClientHints::default();
        *original.0.origins.lock().unwrap() = (0..4097)
            .map(|index| (index.to_string(), BTreeSet::new()))
            .collect();
        assert!(original.isolated_snapshot().is_err());
        *original.0.origins.lock().unwrap() =
            BTreeMap::from([("x".repeat(1024 * 1024 + 1), BTreeSet::new())]);
        assert!(original.isolated_snapshot().is_err());
        original.0.origins.lock().unwrap().clear();
        let state = original.0.clone();
        let _ = std::thread::spawn(move || {
            let _guard = state.origins.lock().unwrap();
            panic!("poison hint fixture");
        })
        .join();
        assert!(original.isolated_snapshot().is_err());
    }
}

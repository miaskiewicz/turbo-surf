//! A bounded native Web Storage copy with no live context owners.
use super::{BrowserStorage, StorageAreas, StorageKey, StorageTab};
use std::sync::{Arc, Mutex, RwLock};

#[derive(Clone, Copy)]
struct Limits {
    areas: usize,
    entries: usize,
    bytes: usize,
}
const LIMITS: Limits = Limits {
    areas: 4096,
    entries: 65_536,
    bytes: 8 * 1024 * 1024,
};

#[derive(Default)]
struct Count {
    areas: usize,
    entries: usize,
    bytes: usize,
}
fn bounded(value: &mut usize, add: usize, maximum: usize) -> Result<(), String> {
    *value = value
        .checked_add(add)
        .filter(|value| *value <= maximum)
        .ok_or("Diagnostic storage snapshot exceeds its bound")?;
    Ok(())
}
fn selected(key: &StorageKey, tab: u64) -> bool {
    key.partition == 0 && (!key.session || key.tab == tab)
}
fn copy_areas(source: &StorageAreas, tab: u64, limits: Limits) -> Result<StorageAreas, String> {
    let mut copied = StorageAreas::default();
    let mut count = Count::default();
    for (key, id) in source
        .by_origin
        .iter()
        .filter(|(key, _)| selected(key, tab))
    {
        let values = source
            .values
            .get(id)
            .ok_or("Diagnostic storage area unavailable")?;
        bounded(&mut count.areas, 1, limits.areas)?;
        bounded(&mut count.entries, values.len(), limits.entries)?;
        bounded(&mut count.bytes, key.origin.len(), limits.bytes)?;
        bounded(&mut count.bytes, key.site.len(), limits.bytes)?;
        for (name, value) in values {
            let units = name
                .len()
                .checked_add(value.len())
                .and_then(|size| size.checked_mul(2))
                .ok_or("Diagnostic storage snapshot exceeds its bound")?;
            bounded(&mut count.bytes, units, limits.bytes)?;
        }
        let mut key = key.clone();
        key.tab = 0;
        copied.next = copied
            .next
            .checked_add(1)
            .ok_or("Too many diagnostic storage areas")?;
        copied.by_origin.insert(key, copied.next);
        copied.values.insert(copied.next, values.clone());
    }
    Ok(copied)
}
impl BrowserStorage {
    /// Copy partition-zero local storage and this tab's session storage.
    /// Other stores, caches, reports and credentialless partitions start fresh.
    pub fn isolated_snapshot(&self) -> Result<Self, String> {
        let mut preferences = self
            .4
            .read()
            .map_err(|_| "Context preferences unavailable")?
            .clone();
        preferences.changed = Default::default();
        let copied = {
            let source = self.0.lock().map_err(|_| "Storage backing unavailable")?;
            copy_areas(&source, self.2.id, LIMITS)?
        };
        let areas = Arc::new(Mutex::new(copied));
        Ok(Self(
            areas.clone(),
            Default::default(),
            Arc::new(StorageTab { areas, id: 0 }),
            Default::default(),
            Arc::new(RwLock::new(preferences)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(session: bool, tab: u64, partition: u32, cross_site_ancestor: bool) -> StorageKey {
        StorageKey {
            partition,
            site: "https://site.test".into(),
            origin: "https://origin.test".into(),
            cross_site_ancestor,
            session,
            tab,
        }
    }
    fn insert(areas: &mut StorageAreas, key: StorageKey, value: u16) {
        areas.next += 1;
        areas.by_origin.insert(key, areas.next);
        areas
            .values
            .insert(areas.next, vec![(vec![0xd800], vec![value])]);
    }
    #[test]
    fn snapshot_copies_selected_tab_and_partition_keys_without_sharing_utf16_values() {
        let original = BrowserStorage::default();
        let tab = original.new_tab().unwrap();
        {
            let mut source = original.0.lock().unwrap();
            for (storage_key, value) in [
                (key(false, 0, 0, false), 1),
                (key(false, 0, 0, true), 2),
                (key(true, tab.2.id, 0, false), 3),
                (key(true, 0, 0, false), 4),
                (key(false, 0, 7, false), 5),
            ] {
                insert(&mut source, storage_key, value);
            }
        }
        let snapshot = tab.isolated_snapshot().unwrap();
        assert!(!Arc::ptr_eq(&snapshot.0, &tab.0));
        assert!(!Arc::ptr_eq(&snapshot.2, &tab.2));
        {
            let mut copied = snapshot.0.lock().unwrap();
            assert_eq!(copied.by_origin.len(), 3);
            assert!(copied
                .by_origin
                .keys()
                .all(|key| key.partition == 0 && key.tab == 0));
            let values: Vec<_> = copied
                .values
                .values()
                .map(|entries| entries[0].clone())
                .collect();
            assert!(values.iter().all(|(name, _)| name == &vec![0xd800]));
            let mut observed: Vec<_> = values.iter().map(|(_, value)| value[0]).collect();
            observed.sort();
            assert_eq!(observed, vec![1, 2, 3]);
            copied.values.values_mut().next().unwrap()[0].1[0] = 99;
            assert!(copied.subscribers.is_empty());
            assert!(copied.private_token_issuers.is_empty());
        }
        assert_eq!(original.0.lock().unwrap().values[&1][0].1, vec![1]);
        drop(snapshot);
        assert_eq!(original.0.lock().unwrap().by_origin.len(), 5);
    }
    #[test]
    fn snapshot_preferences_have_new_owners_and_preserve_actual_values() {
        let original = BrowserStorage::default();
        original
            .configure_emulation(r#"{"colorScheme":"dark","locale":"fr-FR"}"#)
            .unwrap();
        let snapshot = original.isolated_snapshot().unwrap();
        assert!(!Arc::ptr_eq(&original.4, &snapshot.4));
        assert!(!Arc::ptr_eq(
            &original.4.read().unwrap().changed,
            &snapshot.4.read().unwrap().changed
        ));
        assert_eq!(snapshot.emulation().locale.as_deref(), Some("fr-FR"));
        snapshot
            .configure_emulation(r#"{"colorScheme":"light"}"#)
            .unwrap();
        assert_eq!(original.emulation().color_scheme.as_deref(), Some("dark"));
        assert_eq!(snapshot.emulation().color_scheme.as_deref(), Some("light"));
        assert_eq!(
            snapshot.csp_report_diagnostics_for_testing()["jobs"],
            serde_json::json!(0)
        );
    }
    #[test]
    fn area_entry_and_byte_caps_fail_without_touching_source() {
        let mut source = StorageAreas::default();
        insert(&mut source, key(false, 0, 0, false), 1);
        for limits in [
            Limits { areas: 0, ..LIMITS },
            Limits {
                entries: 0,
                ..LIMITS
            },
            Limits { bytes: 0, ..LIMITS },
        ] {
            assert!(copy_areas(&source, 0, limits).is_err());
            assert_eq!(source.values[&1][0].1, vec![1]);
        }
        source.values.clear();
        assert!(copy_areas(&source, 0, LIMITS)
            .err()
            .unwrap()
            .contains("unavailable"));
        let mut counter = usize::MAX;
        assert!(bounded(&mut counter, 1, usize::MAX).is_err());
    }
    #[test]
    fn poisoned_backings_fail_instead_of_using_empty_or_default_state() {
        let original = BrowserStorage::default();
        let areas = original.0.clone();
        let _ = std::thread::spawn(move || {
            let _guard = areas.lock().unwrap();
            panic!("poison native fixture");
        })
        .join();
        assert!(original.isolated_snapshot().is_err());
        let original = BrowserStorage::default();
        let preferences = original.4.clone();
        let _ = std::thread::spawn(move || {
            let _guard = preferences.write().unwrap();
            panic!("poison preference fixture");
        })
        .join();
        assert!(original.isolated_snapshot().is_err());
    }
}

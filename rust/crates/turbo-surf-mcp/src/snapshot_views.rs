//! Bounded semantic snapshots and document-scoped references.
use serde::{Deserialize, Serialize};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub target: String,
    pub frame: Option<String>,
    pub document_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub key: String,
    pub role: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub disabled: bool,
    pub form: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub max_controls: usize,
    pub max_bytes: usize,
    pub forms_only: bool,
    pub observed_total: Option<usize>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            max_controls: 100,
            max_bytes: 32768,
            forms_only: false,
            observed_total: None,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(flatten)]
    pub control: Control,
}
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub view: &'static str,
    pub id: String,
    pub scope: Scope,
    pub url: String,
    pub title: String,
    pub controls: Vec<Entry>,
    pub total: usize,
    pub truncated: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct Change {
    pub before: Control,
    pub after: Control,
}
#[derive(Clone, Debug, Serialize)]
pub struct Diff {
    pub baseline: String,
    pub current: String,
    pub changed: Vec<Change>,
    pub added: Vec<Control>,
    pub removed: Vec<Control>,
    pub complete: bool,
}
#[derive(Clone)]
pub struct SnapshotStore {
    namespace: String,
    next: u64,
    snapshots: std::collections::VecDeque<Snapshot>,
}
impl Default for SnapshotStore {
    fn default() -> Self {
        static NEXT_STORE: AtomicU64 = AtomicU64::new(1);
        let sequence = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        let nonce = std::collections::hash_map::RandomState::new().hash_one(sequence);
        Self {
            namespace: format!("{nonce:016x}-{sequence}"),
            next: 0,
            snapshots: std::collections::VecDeque::new(),
        }
    }
}

impl SnapshotStore {
    pub fn capture(
        &mut self,
        scope: Scope,
        url: &str,
        title: &str,
        controls: &[Control],
        options: Options,
    ) -> Result<Snapshot, String> {
        self.capture_transform(scope, url, title, controls, options, Ok)
    }

    /// Commit only the final bounded projection after a successful transform.
    pub(super) fn capture_transform(
        &mut self,
        scope: Scope,
        url: &str,
        title: &str,
        controls: &[Control],
        options: Options,
        transform: impl FnOnce(Snapshot) -> Result<Snapshot, String>,
    ) -> Result<Snapshot, String> {
        options.validate()?;
        validate_scope(&scope)?;
        let next = self
            .next
            .checked_add(1)
            .ok_or("snapshot ID space exhausted")?;
        let mut snapshot = Snapshot {
            view: if options.forms_only {
                "forms"
            } else {
                "interactive"
            },
            id: format!("snapshot-{}-{next}", self.namespace),
            scope,
            url: url.into(),
            title: title.into(),
            controls: Vec::new(),
            total: 0,
            truncated: false,
        };
        if encoded_len(&snapshot) > options.max_bytes {
            return Err("snapshot metadata exceeds max_bytes".into());
        }
        let mut keys = std::collections::BTreeSet::new();
        for control in controls {
            if options.forms_only && control.form.is_none() {
                continue;
            }
            if !keys.insert(&control.key) {
                return Err("snapshot controls have duplicate identity keys".into());
            }
            snapshot.total += 1;
            append_control(&mut snapshot, control, options);
        }
        if let Some(total) = options.observed_total {
            snapshot.total = snapshot.total.max(total);
            snapshot.truncated |= snapshot.total > snapshot.controls.len();
        }
        // The total count can add digits after the last admitted control.
        trim_snapshot(&mut snapshot, options.max_bytes)?;
        crate::snapshot_hints::select(&mut snapshot.controls);
        let snapshot = transform(snapshot)?;
        self.next = next;
        self.snapshots.push_back(snapshot.clone());
        if self.snapshots.len() > 8 {
            self.snapshots.pop_front();
        }
        Ok(snapshot)
    }

    pub(super) fn entry_for_ref(&self, reference: &str) -> Result<(Scope, Control), String> {
        self.snapshots
            .iter()
            .find_map(|snapshot| {
                snapshot
                    .controls
                    .iter()
                    .find(|entry| entry.reference == reference)
                    .map(|entry| (snapshot.scope.clone(), entry.control.clone()))
            })
            .ok_or_else(|| "unknown or expired snapshot reference".into())
    }

    pub(super) fn native_keys_in_scope(
        &self,
        scope: &Scope,
    ) -> Result<std::collections::BTreeSet<u32>, String> {
        self.snapshots
            .iter()
            .filter(|snapshot| &snapshot.scope == scope)
            .flat_map(|snapshot| &snapshot.controls)
            .map(|entry| {
                entry
                    .control
                    .key
                    .parse::<u32>()
                    .map_err(|_| "Invalid native locator key".into())
            })
            .collect()
    }

    pub fn scope_for_ref(&self, reference: &str) -> Result<Scope, String> {
        self.snapshots
            .iter()
            .find(|snapshot| {
                snapshot
                    .controls
                    .iter()
                    .any(|entry| entry.reference == reference)
            })
            .map(|snapshot| snapshot.scope.clone())
            .ok_or_else(|| "unknown or expired snapshot reference".into())
    }

    pub fn resolve(
        &self,
        reference: &str,
        scope: &Scope,
        controls: &[Control],
    ) -> Result<String, String> {
        let (snapshot, entry) = self
            .snapshots
            .iter()
            .find_map(|snapshot| {
                snapshot
                    .controls
                    .iter()
                    .find(|entry| entry.reference == reference)
                    .map(|entry| (snapshot, entry))
            })
            .ok_or("unknown or expired snapshot reference")?;
        if snapshot.scope != *scope {
            return Err("stale snapshot reference: document scope changed".into());
        }
        if !controls
            .iter()
            .any(|control| control.key == entry.control.key)
        {
            return Err("stale snapshot reference: control was removed".into());
        }
        Ok(entry.control.key.clone())
    }

    pub fn get(&self, id: &str) -> Result<&Snapshot, String> {
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .ok_or_else(|| "unknown or expired snapshot baseline".into())
    }

    pub fn diff(&self, before: &str, after: &str, max_bytes: usize) -> Result<Diff, String> {
        validate_bytes(max_bytes)?;
        let before = self.get(before)?;
        let after = self.get(after)?;
        if before.view != after.view {
            return Err("snapshot baselines use different views".into());
        }
        let mut diff = Diff {
            baseline: before.id.clone(),
            current: after.id.clone(),
            changed: Vec::new(),
            added: Vec::new(),
            removed: Vec::new(),
            complete: !before.truncated && !after.truncated,
        };
        let old: std::collections::BTreeMap<_, _> = before
            .controls
            .iter()
            .map(|entry| (&entry.control.key, &entry.control))
            .collect();
        for entry in &after.controls {
            add_difference(
                &mut diff,
                old.get(&entry.control.key).copied(),
                &entry.control,
                !before.truncated,
            );
        }
        if !after.truncated {
            let new: std::collections::BTreeSet<_> = after
                .controls
                .iter()
                .map(|entry| &entry.control.key)
                .collect();
            diff.removed = before
                .controls
                .iter()
                .filter(|entry| !new.contains(&entry.control.key))
                .map(|entry| entry.control.clone())
                .collect();
        }
        if encoded_len(&diff) > max_bytes {
            return Err("snapshot diff exceeds max_bytes; request a smaller view".into());
        }
        Ok(diff)
    }
}

fn encoded_len(value: &impl Serialize) -> usize {
    serde_json::to_vec(value)
        .expect("snapshot records contain only JSON-safe values")
        .len()
}

fn validate_bytes(max_bytes: usize) -> Result<(), String> {
    if !(512..=65536).contains(&max_bytes) {
        return Err("max_bytes must be between 512 and 65536".into());
    }
    Ok(())
}

impl Options {
    pub fn validate(self) -> Result<(), String> {
        validate_bytes(self.max_bytes)?;
        if !(1..=256).contains(&self.max_controls) {
            return Err("max_controls must be between 1 and 256".into());
        }
        Ok(())
    }
}

fn validate_scope(scope: &Scope) -> Result<(), String> {
    if scope.target.is_empty() || scope.target.len() > 128 {
        return Err("snapshot target must contain 1 to 128 bytes".into());
    }
    if scope
        .frame
        .as_ref()
        .is_some_and(|frame| frame.is_empty() || frame.len() > 128)
    {
        return Err("snapshot frame must contain 1 to 128 bytes".into());
    }
    Ok(())
}

fn append_control(snapshot: &mut Snapshot, control: &Control, options: Options) {
    if snapshot.controls.len() >= options.max_controls {
        snapshot.truncated = true;
        return;
    }
    let entry = Entry {
        reference: format!("{}:e{}", snapshot.id, snapshot.total),
        control: control.clone(),
    };
    snapshot.controls.push(entry);
    if encoded_len(snapshot) > options.max_bytes {
        snapshot.controls.pop();
        snapshot.truncated = true;
    }
}

fn trim_snapshot(snapshot: &mut Snapshot, max_bytes: usize) -> Result<(), String> {
    while encoded_len(snapshot) > max_bytes {
        if snapshot.controls.pop().is_none() {
            return Err("snapshot metadata exceeds max_bytes".into());
        }
        snapshot.truncated = true;
    }
    Ok(())
}

fn add_difference(
    diff: &mut Diff,
    before: Option<&Control>,
    after: &Control,
    complete_baseline: bool,
) {
    match before {
        Some(before) if before != after => diff.changed.push(Change {
            before: before.clone(),
            after: after.clone(),
        }),
        None if complete_baseline => diff.added.push(after.clone()),
        _ => {}
    }
}

#[cfg(test)]
#[path = "snapshot_views_tests.rs"]
mod tests;

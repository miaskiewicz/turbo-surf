//! Bounded semantic snapshots and document-scoped references.
use serde::{Deserialize, Serialize};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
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
#[derive(Clone, Debug)]
pub struct ScopedControl {
    pub scope: Scope,
    pub control: Control,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiffControl {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(flatten)]
    pub control: Control,
}
impl std::ops::Deref for DiffControl {
    type Target = Control;
    fn deref(&self) -> &Control {
        &self.control
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    pub before: Control,
    pub after: Control,
}
#[derive(Clone, Debug, Serialize)]
pub struct Diff {
    pub baseline: String,
    pub current: String,
    pub changed: Vec<Change>,
    pub added: Vec<DiffControl>,
    pub removed: Vec<DiffControl>,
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
        let scoped: Vec<_> = controls
            .iter()
            .map(|control| ScopedControl {
                scope: scope.clone(),
                control: control.clone(),
            })
            .collect();
        self.capture_scoped_transform(scope, url, title, &scoped, options, transform)
    }

    pub(super) fn capture_scoped(
        &mut self,
        scope: Scope,
        url: &str,
        title: &str,
        controls: &[ScopedControl],
        options: Options,
    ) -> Result<Snapshot, String> {
        self.capture_scoped_transform(scope, url, title, controls, options, Ok)
    }

    /// One atomic ref commit can contain several physical documents.
    pub(super) fn capture_scoped_transform(
        &mut self,
        scope: Scope,
        url: &str,
        title: &str,
        controls: &[ScopedControl],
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
        for scoped in controls {
            validate_scope(&scoped.scope)?;
            let control = &scoped.control;
            if options.forms_only && control.form.is_none() {
                continue;
            }
            if !keys.insert((&scoped.scope, &control.key)) {
                return Err("snapshot controls have duplicate identity keys".into());
            }
            snapshot.total += 1;
            append_control(&mut snapshot, scoped, options);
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
                    .map(|entry| (entry_scope(snapshot, entry).clone(), entry.control.clone()))
            })
            .ok_or_else(|| "unknown or expired snapshot reference".into())
    }

    pub(super) fn native_keys_in_scope(
        &self,
        scope: &Scope,
    ) -> Result<std::collections::BTreeSet<u32>, String> {
        self.snapshots
            .iter()
            .flat_map(|snapshot| {
                snapshot
                    .controls
                    .iter()
                    .filter(move |entry| entry_scope(snapshot, entry) == scope)
            })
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
        self.entry_for_ref(reference).map(|(scope, _)| scope)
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
        if entry_scope(snapshot, entry) != scope {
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
            .map(|entry| {
                (
                    (diff_scope(before, entry), &entry.control.key),
                    &entry.control,
                )
            })
            .collect();
        for entry in &after.controls {
            add_difference(
                &mut diff,
                old.get(&(diff_scope(after, entry), &entry.control.key))
                    .copied(),
                entry,
                !before.truncated,
            );
        }
        if !after.truncated {
            let new: std::collections::BTreeSet<_> = after
                .controls
                .iter()
                .map(|entry| (diff_scope(after, entry), &entry.control.key))
                .collect();
            diff.removed = before
                .controls
                .iter()
                .filter(|entry| !new.contains(&(diff_scope(before, entry), &entry.control.key)))
                .map(diff_control)
                .collect();
        }
        if encoded_len(&diff) > max_bytes {
            return Err("snapshot diff exceeds max_bytes; request a smaller view".into());
        }
        Ok(diff)
    }
}

// Static tree rebuilds keep legacy root diff identity. Live frames retain generation.
fn diff_scope<'a>(snapshot: &'a Snapshot, entry: &'a Entry) -> Option<&'a Scope> {
    entry
        .scope
        .as_ref()
        .or_else(|| snapshot.scope.frame.as_ref().map(|_| &snapshot.scope))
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

fn entry_scope<'a>(snapshot: &'a Snapshot, entry: &'a Entry) -> &'a Scope {
    entry.scope.as_ref().unwrap_or(&snapshot.scope)
}

fn append_control(snapshot: &mut Snapshot, scoped: &ScopedControl, options: Options) {
    if snapshot.controls.len() >= options.max_controls {
        snapshot.truncated = true;
        return;
    }
    let entry = Entry {
        reference: format!("{}:e{}", snapshot.id, snapshot.total),
        scope: (scoped.scope != snapshot.scope).then(|| scoped.scope.clone()),
        control: scoped.control.clone(),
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
    entry: &Entry,
    complete_baseline: bool,
) {
    let after = &entry.control;
    match before {
        Some(before) if before != after => diff.changed.push(Change {
            scope: entry.scope.clone(),
            before: before.clone(),
            after: after.clone(),
        }),
        None if complete_baseline => diff.added.push(diff_control(entry)),
        _ => {}
    }
}

fn diff_control(entry: &Entry) -> DiffControl {
    DiffControl {
        scope: entry.scope.clone(),
        control: entry.control.clone(),
    }
}

#[cfg(test)]
#[path = "snapshot_views_tests.rs"]
mod tests;

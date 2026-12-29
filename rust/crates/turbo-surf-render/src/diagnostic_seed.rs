//! Owned optional diagnostic services; absent on normal render paths.
use crate::diagnostic_budget::{DiagnosticBudget, SourceKind, SourceTicket};
use crate::diagnostic_request::DiagnosticRequestSnapshot;
use crate::runtime::diagnostic_ops::ReadCollector;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type ClassicSources = BTreeMap<(String, [u8; 32]), Vec<SourceTicket>>;

#[derive(Clone)]
pub(crate) struct Seed(Arc<Inner>);
struct Inner {
    pub(crate) budget: DiagnosticBudget,
    pub(crate) requests: DiagnosticRequestSnapshot,
    pub(crate) reads: ReadCollector,
    classics: Mutex<ClassicSources>,
    errors: Mutex<Vec<String>>,
    deadline: std::time::Instant,
    preparation_bytes: AtomicUsize,
    preparation_nodes: AtomicUsize,
}
#[derive(Clone)]
pub(crate) struct ScriptRequest {
    pub(crate) seed: Seed,
    pub(crate) kind: SourceKind,
    pub(crate) identity: String,
}
impl Seed {
    #[cfg(test)]
    pub(crate) fn new(requests: DiagnosticRequestSnapshot) -> Self {
        Self::with_deadline(
            requests,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
        )
    }
    pub(crate) fn with_deadline(
        requests: DiagnosticRequestSnapshot,
        deadline: std::time::Instant,
    ) -> Self {
        let budget = DiagnosticBudget::new();
        let failure = budget.clone();
        Self(Arc::new(Inner {
            budget,
            requests,
            deadline,
            reads: ReadCollector::with_failure_signal(move |reason| {
                failure.fail(reason);
            }),
            classics: Mutex::new(BTreeMap::new()),
            errors: Mutex::new(Vec::new()),
            preparation_bytes: AtomicUsize::new(0),
            preparation_nodes: AtomicUsize::new(0),
        }))
    }
    pub(crate) fn budget(&self) -> &DiagnosticBudget {
        &self.0.budget
    }
    pub(crate) fn requests(&self) -> &DiagnosticRequestSnapshot {
        &self.0.requests
    }
    pub(crate) fn reads(&self) -> &ReadCollector {
        &self.0.reads
    }
    pub(crate) fn request(&self, kind: SourceKind, identity: String) -> ScriptRequest {
        ScriptRequest {
            seed: self.clone(),
            kind,
            identity,
        }
    }
    pub(crate) fn remember_classic(
        &self,
        url: &str,
        source: &str,
        ticket: SourceTicket,
    ) -> Result<(), String> {
        self.0
            .classics
            .lock()
            .map_err(|_| "Diagnostic source ledger unavailable")?
            .entry((url.into(), Sha256::digest(source.as_bytes()).into()))
            .or_default()
            .push(ticket);
        Ok(())
    }
    pub(crate) fn take_classic(&self, url: &str, source: &str) -> Result<SourceTicket, String> {
        let key = (url.into(), Sha256::digest(source.as_bytes()).into());
        let mut pending = self
            .0
            .classics
            .lock()
            .map_err(|_| "Diagnostic source ledger unavailable")?;
        let ticket = pending.get_mut(&key).and_then(Vec::pop);
        if pending.get(&key).is_some_and(Vec::is_empty) {
            pending.remove(&key);
        }
        ticket.ok_or_else(|| {
            self.budget()
                .fail("Classic compilation has no matching admitted source")
        })
    }

    pub(crate) fn note_error(&self, error: &str) {
        if let Ok(mut errors) = self.0.errors.lock() {
            if errors.len() < 32 {
                errors.push(error.chars().take(256).collect());
            }
        } else {
            self.budget().fail("Diagnostic error ledger unavailable");
        }
    }
    pub(crate) fn errors(&self) -> Result<Vec<String>, String> {
        self.0
            .errors
            .lock()
            .map(|errors| errors.clone())
            .map_err(|_| "Diagnostic error ledger unavailable".into())
    }
}

impl Seed {
    /// A separate conservative work cap before producer preparation copies text.
    pub(crate) fn charge_preparation(&self, bytes: usize) -> Result<(), String> {
        self.budget().check()?;
        self.0
            .preparation_bytes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|sum| *sum <= 4 * 1024 * 1024)
            })
            .map(|_| ())
            .map_err(|_| {
                self.budget()
                    .fail("Diagnostic script preparation work exceeds 4 MiB")
            })
    }
}

#[cfg(test)]
#[path = "diagnostic_seed_tests.rs"]
mod tests;

impl Seed {
    pub(crate) fn check_source_identity(&self, value: &str) -> Result<(), String> {
        self.budget().check()?;
        if value.len() > 4 * 1024 * 1024 + 64 * 1024 {
            return Err(self
                .budget()
                .fail("Diagnostic source URL exceeds 4 MiB plus 64 KiB"));
        }
        Ok(())
    }
    pub(crate) fn preparation_remaining(&self) -> (usize, usize) {
        (
            (4 * 1024 * 1024usize).saturating_sub(self.0.preparation_bytes.load(Ordering::Acquire)),
            65_536usize.saturating_sub(self.0.preparation_nodes.load(Ordering::Acquire)),
        )
    }
    pub(crate) fn charge_preparation_nodes(&self, nodes: usize) -> Result<(), String> {
        self.budget().check()?;
        self.0
            .preparation_nodes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(nodes).filter(|sum| *sum <= 65_536)
            })
            .map(|_| ())
            .map_err(|_| {
                self.budget()
                    .fail("Diagnostic script preparation exceeds 65536 child visits")
            })
    }
}

impl Seed {
    pub(crate) fn deadline(&self) -> std::time::Instant {
        self.0.deadline
    }
    pub(crate) fn check_deadline(&self) -> Result<(), String> {
        self.budget().check()?;
        if std::time::Instant::now() >= self.deadline() {
            return Err(self.budget().fail("Diagnostic document deadline exceeded"));
        }
        Ok(())
    }
}

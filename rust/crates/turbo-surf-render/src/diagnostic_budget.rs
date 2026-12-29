//! Diagnostic-only script work limits. Normal rendering owns no budget.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

pub(crate) const MAX_SOURCES: usize = 32;
pub(crate) const MAX_SOURCE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_NETWORK_BYTES: usize = 1024 * 1024;
const MAX_REASON_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceKind {
    Classic,
    Module,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct SourceRef {
    pub id: u32,
    pub kind: SourceKind,
    pub identity_sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SourceSnapshot {
    #[serde(flatten)]
    pub source: SourceRef,
    pub decoded_bytes: Option<usize>,
    pub compiled: bool,
    pub script_id: Option<i32>,
    pub evaluated: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct BudgetSnapshot {
    pub sources: Vec<SourceSnapshot>,
    pub decoded_source_bytes: usize,
    /// Includes conservative debit for an abandoned partial response.
    pub network_charged_bytes: usize,
    /// Current body-memory allowance: pre-receipt cap, then retained body bytes.
    /// This is not added to the cumulative network work debit above.
    pub network_reserved_bytes: usize,
    pub cancelled: bool,
    pub fatal_reason: Option<String>,
}

#[derive(Default)]
struct State {
    sources: Vec<SourceSnapshot>,
    modules: BTreeMap<[u8; 32], usize>,
    scripts: BTreeMap<i32, usize>,
    decoded: usize,
    network: usize,
    reserved: usize,
    fatal: Option<String>,
}

struct Inner {
    state: Mutex<State>,
    gate: Arc<Semaphore>,
    changed: Notify,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(crate) struct DiagnosticBudget(Arc<Inner>);

#[derive(Clone)]
pub(crate) struct SourceTicket {
    budget: DiagnosticBudget,
    index: usize,
}

pub(crate) struct NetworkPermit {
    budget: DiagnosticBudget,
    reserved: usize,
    completed: bool,
    _permit: OwnedSemaphorePermit,
}

fn bounded_reason(reason: &str) -> String {
    let mut out = String::new();
    for character in reason.chars() {
        if out.len() + character.len_utf8() > MAX_REASON_BYTES {
            break;
        }
        out.push(character);
    }
    if out.is_empty() {
        out.push_str("Diagnostic script work cancelled");
    }
    out
}

impl DiagnosticBudget {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            gate: Arc::new(Semaphore::new(1)),
            changed: Notify::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }))
    }

    /// First fatal wins. Wake network admission and in-flight cancellation waits.
    pub(crate) fn fail(&self, reason: &str) -> String {
        let reason = bounded_reason(reason);
        let first = if let Ok(mut state) = self.0.state.lock() {
            state.fatal.get_or_insert(reason).clone()
        } else {
            "Diagnostic budget state unavailable".into()
        };
        self.0.cancelled.store(true, Ordering::Release);
        self.0.gate.close();
        self.0.changed.notify_waiters();
        first
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, State>, String> {
        match self.0.state.lock() {
            Ok(state) => Ok(state),
            Err(poisoned) => {
                // The error owns a guard. Release it before fail reacquires.
                drop(poisoned);
                Err(self.fail("Diagnostic budget state unavailable"))
            }
        }
    }

    pub(crate) fn cancel(&self, reason: &str) {
        self.fail(reason);
    }

    /// Share the same monotonic signal with the native execution watchdog.
    pub(crate) fn cancel_signal(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0.cancelled)
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        let state = self.lock_state()?;
        match &state.fatal {
            Some(reason) => Err(reason.clone()),
            None if self.is_cancelled() => Err("Diagnostic budget state unavailable".into()),
            None => Ok(()),
        }
    }

    fn edit<T>(
        &self,
        action: impl FnOnce(&mut State) -> Result<T, &'static str>,
    ) -> Result<T, String> {
        let outcome = {
            let mut state = self.lock_state()?;
            if let Some(reason) = &state.fatal {
                return Err(reason.clone());
            }
            let outcome = action(&mut state);
            if let Err(reason) = outcome.as_ref() {
                state.fatal = Some(bounded_reason(reason));
            }
            outcome
        };
        outcome.map_err(|reason| self.fail(reason))
    }

    pub(crate) fn admit(&self, kind: SourceKind, identity: &str) -> Result<SourceTicket, String> {
        self.check()?;
        // A 1 MiB source fits even with percent/base64 URL encoding.
        if identity.len() > MAX_SOURCE_BYTES * 4 {
            return Err(self.fail("Diagnostic script identity exceeds 4 MiB"));
        }
        let digest: [u8; 32] = Sha256::digest(identity.as_bytes()).into();
        let index = self.edit(|state| {
            if kind == SourceKind::Module {
                if let Some(index) = state.modules.get(&digest) {
                    return Ok(*index);
                }
            }
            if state.sources.len() == MAX_SOURCES {
                return Err("Diagnostic script count exceeds 32");
            }
            let index = state.sources.len();
            state.sources.push(SourceSnapshot {
                source: SourceRef {
                    id: index as u32,
                    kind,
                    identity_sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
                },
                decoded_bytes: None,
                compiled: false,
                script_id: None,
                evaluated: false,
            });
            if kind == SourceKind::Module {
                state.modules.insert(digest, index);
            }
            Ok(index)
        })?;
        Ok(SourceTicket {
            budget: self.clone(),
            index,
        })
    }

    pub(crate) fn snapshot(&self) -> Result<BudgetSnapshot, String> {
        let state = self.lock_state()?;
        Ok(BudgetSnapshot {
            sources: state.sources.clone(),
            decoded_source_bytes: state.decoded,
            network_charged_bytes: state.network,
            network_reserved_bytes: state.reserved,
            cancelled: state.fatal.is_some() || self.is_cancelled(),
            fatal_reason: state.fatal.clone(),
        })
    }

    /// Only actual host compile IDs qualify; resource/sourceURL strings do not.
    pub(crate) fn source_ref(&self, script_id: i32) -> Option<SourceRef> {
        let state = self.lock_state().ok()?;
        let index = *state.scripts.get(&script_id)?;
        Some(state.sources[index].source.clone())
    }

    pub(crate) async fn cancelled(&self) {
        loop {
            let notified = self.0.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    /// Serial only in diagnostics. No mutex is held while awaiting the permit.
    pub(crate) async fn network_permit(&self) -> Result<NetworkPermit, String> {
        self.check()?;
        let permit = Arc::clone(&self.0.gate)
            .acquire_owned()
            .await
            .map_err(|_| {
                self.check()
                    .err()
                    .unwrap_or_else(|| "Diagnostic source network closed".into())
            })?;
        let reserved = self.edit(|state| {
            let remaining = MAX_NETWORK_BYTES - state.network;
            if remaining == 0 {
                return Err("Diagnostic script network bytes exceed 1 MiB");
            }
            state.reserved = remaining;
            Ok(remaining)
        })?;
        Ok(NetworkPermit {
            budget: self.clone(),
            reserved,
            completed: false,
            _permit: permit,
        })
    }

    fn settle_network(&self, reserved: usize, received: usize) -> Result<(), String> {
        {
            let mut state = self.lock_state()?;
            state.network += received.min(reserved);
            state.reserved = received.min(reserved);
        }
        if received > reserved {
            return Err(self.fail("Diagnostic source body exceeded its reserved limit"));
        }
        self.check()
    }
}

impl SourceTicket {
    #[cfg(test)]
    pub(crate) fn source_ref(&self) -> SourceRef {
        self.budget.0.state.lock().unwrap().sources[self.index]
            .source
            .clone()
    }

    /// Call before storing/compiling the decoded text, including cache/data/blob.
    pub(crate) fn charge_decoded(&self, bytes: usize) -> Result<(), String> {
        self.budget.edit(|state| {
            if let Some(previous) = state.sources[self.index].decoded_bytes {
                return if previous == bytes {
                    Ok(())
                } else {
                    Err("Diagnostic source byte count changed after admission")
                };
            }
            if bytes > MAX_SOURCE_BYTES - state.decoded {
                return Err("Diagnostic decoded script bytes exceed 1 MiB");
            }
            state.decoded += bytes;
            state.sources[self.index].decoded_bytes = Some(bytes);
            Ok(())
        })
    }

    pub(crate) fn mark_compiled(&self, script_id: i32) -> Result<(), String> {
        self.budget.edit(|state| {
            if script_id < 0 || state.sources[self.index].decoded_bytes.is_none() {
                return Err("Diagnostic compile identity lacks admitted source");
            }
            if state
                .scripts
                .get(&script_id)
                .is_some_and(|index| *index != self.index)
                || state.sources[self.index]
                    .script_id
                    .is_some_and(|previous| previous != script_id)
            {
                return Err("Diagnostic compile identity changed");
            }
            state.scripts.insert(script_id, self.index);
            state.sources[self.index].compiled = true;
            state.sources[self.index].script_id = Some(script_id);
            Ok(())
        })
    }

    /// Only call after actual evaluation completion, never graph readiness/TLA pending.
    pub(crate) fn mark_evaluated(&self) -> Result<(), String> {
        self.budget.edit(|state| {
            if state.sources[self.index].decoded_bytes.is_none() {
                return Err("Diagnostic evaluation lacks admitted source");
            }
            state.sources[self.index].compiled = true;
            state.sources[self.index].evaluated = true;
            Ok(())
        })
    }
}

impl NetworkPermit {
    pub(crate) fn max_bytes(&self) -> usize {
        self.reserved
    }

    /// Debit all received body bytes before HTTP/MIME/SRI policy handling.
    pub(crate) fn complete(&mut self, received: usize) -> Result<(), String> {
        if self.completed {
            return Err(self
                .budget
                .fail("Diagnostic source receipt already recorded"));
        }
        let result = self.budget.settle_network(self.reserved, received);
        self.completed = true;
        result
    }
}

impl Drop for NetworkPermit {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.budget.settle_network(self.reserved, self.reserved);
            self.budget
                .fail("Diagnostic source network request did not complete");
        }
        if let Ok(mut state) = self.budget.lock_state() {
            state.reserved = 0;
        }
    }
}

#[cfg(test)]
#[path = "diagnostic_budget_tests.rs"]
mod tests;

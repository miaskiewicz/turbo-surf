//! Shared owned diagnostic history; safe to read while guest execution is paused.
use crate::{SessionEvent, MAX_EVENTS};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Default)]
pub struct EventHub(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    cursor: u64,
    rows: VecDeque<SessionEvent>,
    bytes: usize,
}
const MAX_BYTES: usize = 8 * 1024 * 1024;
impl EventHub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
    pub fn record(&self, kind: &str, target: Option<String>, body: Option<Value>) {
        let mut state = self.state();
        state.cursor = state.cursor.checked_add(1).expect("event cursor exhausted");
        let mut row = SessionEvent {
            cursor: state.cursor,
            kind: kind.chars().take(64).collect(),
            target: target.map(|target| target.chars().take(1024).collect()),
            at_secs: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_secs())
                .unwrap_or(0),
            body,
        };
        if size(&row) > 32 * 1024 {
            row.body = Some(json!({"truncated":true,"reason":"event exceeds32KiB"}));
        }
        let bytes = size(&row);
        while state.rows.len() >= MAX_EVENTS || state.bytes.saturating_add(bytes) > MAX_BYTES {
            let Some(old) = state.rows.pop_front() else {
                break;
            };
            state.bytes = state.bytes.saturating_sub(size(&old));
        }
        state.bytes = state.bytes.saturating_add(bytes);
        state.rows.push_back(row);
    }
    pub fn read(&self, after: Option<u64>) -> (Vec<SessionEvent>, u64) {
        let state = self.state();
        (
            state
                .rows
                .iter()
                .filter(|row| row.cursor > after.unwrap_or(0))
                .cloned()
                .collect(),
            state.cursor,
        )
    }
    pub fn response(&self, after: Option<u64>) -> Value {
        let state = self.state();
        let oldest = state.rows.front().map(|row| row.cursor);
        let gap = after
            .is_some_and(|cursor| oldest.is_some_and(|oldest| cursor.saturating_add(1) < oldest));
        let rows: Vec<_> = state
            .rows
            .iter()
            .filter(|row| row.cursor > after.unwrap_or(0))
            .collect();
        json!({"events":rows,"nextCursor":state.cursor,"oldestCursor":oldest,"cursorGap":gap})
    }
    pub fn clear(&self) {
        let mut state = self.state();
        state.rows.clear();
        state.bytes = 0;
    }
}
fn size(row: &SessionEvent) -> usize {
    serde_json::to_vec(row)
        .map(|bytes| bytes.len())
        .unwrap_or(0)
}

impl crate::Session {
    pub fn event_access(&self) -> crate::event_access::EventAccess {
        crate::event_access::EventAccess::new(
            self.event_hub.clone(),
            self.named_sessions
                .iter()
                .map(|(name, session)| (name.clone(), session.event_hub.clone()))
                .collect(),
        )
    }
}
#[cfg(test)]
#[path = "event_hub_tests.rs"]
mod tests;

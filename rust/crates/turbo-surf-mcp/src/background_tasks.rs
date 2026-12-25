//! Session-owned, bounded task state for optional host work.
use futures_util::FutureExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{oneshot, watch};
use tokio::task::AbortHandle;

const MAX_ACTIVE: usize = 4;
const MAX_TASKS: usize = 32;
const DEFAULT_TTL_MS: u64 = 900_000;
const MAX_TTL_MS: u64 = 3_600_000;
const MAX_RUN_MS: u64 = 900_000;
const MAX_MESSAGE_BYTES: usize = 256;
const MAX_RESULT_BYTES: usize = 1_048_576;
const POLL_INTERVAL_MS: u64 = 500;
const RELATED_TASK: &str = "io.modelcontextprotocol/related-task";
static NAMESPACE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
type Outcome = Result<Value, String>;
type CaughtOutcome = Result<Outcome, Box<dyn std::any::Any + Send>>;
type RpcResult = Result<Value, (i64, String)>;

#[derive(Clone, Copy)]
struct Now {
    steady: Instant,
    wall_ms: u64,
}

trait Clock: Send + Sync {
    fn now(&self) -> Now;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Now {
        let wall_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        Now {
            steady: Instant::now(),
            wall_ms,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Working,
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

struct Entry {
    id: String,
    status: Status,
    message: String,
    created_ms: u64,
    updated_ms: u64,
    expires: Instant,
    ttl_ms: u64,
    outcome: Option<Result<Value, String>>,
    changed: watch::Sender<u64>,
    abort: Option<AbortHandle>,
}

impl Entry {
    fn view(&self) -> Value {
        json!({
            "taskId": self.id,
            "status": self.status.name(),
            "statusMessage": self.message,
            "createdAt": timestamp(self.created_ms),
            "lastUpdatedAt": timestamp(self.updated_ms),
            "ttl": self.ttl_ms,
            "pollInterval": POLL_INTERVAL_MS,
        })
    }

    fn signal(&self) {
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    fn stop(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.signal();
    }
}

#[derive(Default)]
struct Store {
    tasks: BTreeMap<String, Entry>,
    namespace: Option<String>,
    sequence: u64,
    closed: bool,
}

struct Shared {
    store: Mutex<Store>,
    clock: Arc<dyn Clock>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn current(&self) -> (MutexGuard<'_, Store>, Now) {
        let mut store = self.lock();
        let now = self.clock.now();
        store.tasks.retain(|_, entry| {
            if now.steady < entry.expires {
                return true;
            }
            entry.stop();
            false
        });
        (store, now)
    }

    fn finish(&self, id: &str, outcome: Result<Value, String>) {
        let (mut store, now) = self.current();
        let Some(entry) = store.tasks.get_mut(id) else {
            return;
        };
        if entry.status != Status::Working {
            entry.abort = None;
            return;
        }
        let _ = finish_entry(entry, outcome, now.wall_ms);
        entry.abort = None;
    }
}

/// Keep one registry per owning session. Dropping it aborts all its jobs.
pub(crate) struct Registry {
    shared: Arc<Shared>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemClock))
    }
}

impl Registry {
    fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            shared: Arc::new(Shared {
                store: Mutex::new(Store::default()),
                clock,
            }),
        }
    }

    pub(crate) fn access(&self) -> Access {
        Access {
            shared: Arc::clone(&self.shared),
        }
    }

    /// `make` returns the underlying tool payload; apply output policy on retrieval.
    pub(crate) fn start<F, Fut>(
        &self,
        ttl_ms: Option<u64>,
        run_timeout: Duration,
        make: F,
    ) -> Result<Value, String>
    where
        F: FnOnce(Progress) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Value, String>> + Send + 'static,
    {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "Background tasks need an active Tokio runtime")?;
        if run_timeout < Duration::from_millis(1) || run_timeout > Duration::from_millis(MAX_RUN_MS)
        {
            return Err("Task execution deadline must be between 1 and 900000 ms".into());
        }
        let ttl_ms = ttl_ms.unwrap_or(DEFAULT_TTL_MS).clamp(1_000, MAX_TTL_MS);
        let (id, view) = self.insert(ttl_ms)?;
        let progress = Progress {
            shared: Arc::downgrade(&self.shared),
            id: id.clone(),
        };
        let shared = Arc::downgrade(&self.shared);
        let bounded_run = run_timeout.min(Duration::from_millis(ttl_ms));
        let (begin, ready) = oneshot::channel();
        let handle = runtime.spawn(async move {
            // Install the abort handle before any caller work can run.
            if ready.await.is_err() {
                return;
            }
            let task = AssertUnwindSafe(async move { make(progress).await }).catch_unwind();
            let outcome = execution_result(tokio::time::timeout(bounded_run, task).await);
            if let Some(shared) = shared.upgrade() {
                shared.finish(&id, outcome);
            }
        });
        self.set_abort(&view["taskId"], handle.abort_handle());
        let _ = begin.send(());
        Ok(json!({"task": view}))
    }

    fn insert(&self, ttl_ms: u64) -> Result<(String, Value), String> {
        let (mut store, now) = self.shared.current();
        ensure_open(&store)?;
        if store.tasks.len() == MAX_TASKS {
            return Err("Task retention limit reached (32 tasks)".into());
        }
        if store
            .tasks
            .values()
            .filter(|task| task.status == Status::Working)
            .count()
            == MAX_ACTIVE
        {
            return Err("Task concurrency limit reached (4 tasks)".into());
        }
        let id = next_id(&mut store)?;
        let expires = now
            .steady
            .checked_add(Duration::from_millis(ttl_ms))
            .ok_or("Task deadline is outside the monotonic clock range")?;
        let (changed, _) = watch::channel(0);
        let entry = Entry {
            id: id.clone(),
            status: Status::Working,
            message: "Task started".into(),
            created_ms: now.wall_ms,
            updated_ms: now.wall_ms,
            expires,
            ttl_ms,
            outcome: None,
            changed,
            abort: None,
        };
        let view = entry.view();
        store.tasks.insert(id.clone(), entry);
        Ok((id, view))
    }

    fn set_abort(&self, id: &Value, abort: AbortHandle) {
        let mut store = self.shared.lock();
        let Some(entry) = id.as_str().and_then(|id| store.tasks.get_mut(id)) else {
            abort.abort();
            return;
        };
        if entry.status == Status::Working {
            entry.abort = Some(abort);
        } else {
            abort.abort();
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        let mut store = self.shared.lock();
        store.closed = true;
        for entry in store.tasks.values_mut() {
            entry.stop();
        }
        store.tasks.clear();
    }
}

/// Progress is host text only. Do not pass credentials or remote page content.
#[derive(Clone)]
pub(crate) struct Progress {
    shared: Weak<Shared>,
    id: String,
}

impl Progress {
    /// Commit a short host-state change and successful outcome under one lock.
    /// The action must not reenter this registry. Lock order is registry -> host state.
    pub(crate) fn commit_success<F>(&self, value: Value, action: F) -> Result<Value, String>
    where
        F: FnOnce() -> Result<(), String>,
    {
        let value = bounded_outcome(Ok(value))?;
        let shared = self.shared.upgrade().ok_or("Task owner has closed")?;
        let (mut store, now) = shared.current();
        ensure_open(&store)?;
        let entry = store.tasks.get_mut(&self.id).ok_or_else(not_found)?;
        if entry.status != Status::Working {
            return Err("Task is no longer working".into());
        }
        let outcome = action().map(|()| value);
        finish_entry(entry, outcome, now.wall_ms)
    }

    pub(crate) fn update(&self, message: &str) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let (mut store, now) = shared.current();
        let Some(entry) = store.tasks.get_mut(&self.id) else {
            return;
        };
        if entry.status != Status::Working {
            return;
        }
        entry.message = bounded_message(message);
        entry.updated_ms = entry.updated_ms.max(now.wall_ms);
        entry.signal();
    }
}

fn finish_entry(entry: &mut Entry, outcome: Outcome, wall_ms: u64) -> Outcome {
    let outcome = bounded_outcome(outcome);
    let failed = outcome
        .as_ref()
        .map_or(true, |value| value["isError"] == true);
    entry.status = if failed {
        Status::Failed
    } else {
        Status::Completed
    };
    entry.message = if failed {
        "Task failed"
    } else {
        "Task completed"
    }
    .into();
    entry.updated_ms = entry.updated_ms.max(wall_ms);
    entry.outcome = Some(outcome.clone());
    entry.signal();
    outcome
}

/// Clone this before borrowing the session for a long-running request.
#[derive(Clone)]
pub(crate) struct Access {
    shared: Arc<Shared>,
}

impl Access {
    pub(crate) fn is_open(&self) -> bool {
        !self.shared.lock().closed
    }

    pub(crate) fn owns(&self, id: &str) -> bool {
        let (store, _) = self.shared.current();
        !store.closed && store.tasks.contains_key(id)
    }

    pub(crate) fn get(&self, id: &str) -> Result<Value, String> {
        let (store, _) = self.shared.current();
        ensure_open(&store)?;
        store.tasks.get(id).map(Entry::view).ok_or_else(not_found)
    }

    pub(crate) fn list(&self, cursor: Option<&str>) -> Result<Value, String> {
        if cursor.is_some() {
            return Err("Invalid task cursor".into());
        }
        let (store, _) = self.shared.current();
        ensure_open(&store)?;
        Ok(json!({"tasks": store.tasks.values().map(Entry::view).collect::<Vec<_>>()}))
    }

    pub(crate) fn cancel(&self, id: &str) -> Result<Value, String> {
        let (mut store, now) = self.shared.current();
        ensure_open(&store)?;
        let entry = store.tasks.get_mut(id).ok_or_else(not_found)?;
        if entry.status != Status::Working {
            return Err(format!(
                "Cannot cancel task: already in terminal status '{}'",
                entry.status.name()
            ));
        }
        entry.status = Status::Cancelled;
        entry.message = "The task was cancelled by request".into();
        entry.updated_ms = entry.updated_ms.max(now.wall_ms);
        entry.outcome = Some(Err("Task cancelled".into()));
        entry.stop();
        Ok(entry.view())
    }

    pub(crate) async fn result(&self, id: &str) -> Result<Result<Value, String>, String> {
        let (mut changed, expires) = {
            let (store, _) = self.shared.current();
            ensure_open(&store)?;
            let entry = store.tasks.get(id).ok_or_else(not_found)?;
            (entry.changed.subscribe(), entry.expires)
        };
        loop {
            if let Some(outcome) = self.outcome(id)? {
                return Ok(outcome);
            }
            let change = tokio::time::timeout_at(expires.into(), changed.changed()).await;
            match change {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(not_found()),
                Err(_) => {
                    self.remove(id);
                    return Err("Task has expired".into());
                }
            }
        }
    }

    fn outcome(&self, id: &str) -> Result<Option<Result<Value, String>>, String> {
        let (store, _) = self.shared.current();
        ensure_open(&store)?;
        store
            .tasks
            .get(id)
            .map(|entry| entry.outcome.clone())
            .ok_or_else(not_found)
    }

    fn remove(&self, id: &str) {
        if let Some(mut entry) = self.shared.lock().tasks.remove(id) {
            entry.stop();
        }
    }

    /// Handle task RPCs even while another call borrows the owning session.
    pub(crate) async fn rpc<F>(&self, request: &Value, format_result: F) -> Option<Value>
    where
        F: FnOnce(Result<Value, String>) -> Result<Value, String>,
    {
        let method = request["method"].as_str()?;
        if !matches!(
            method,
            "tasks/get" | "tasks/result" | "tasks/list" | "tasks/cancel"
        ) {
            return None;
        }
        let id = request.get("id")?;
        let params = &request["params"];
        let result = match method {
            "tasks/list" => task_cursor(params)
                .and_then(|cursor| self.list(cursor))
                .map_err(invalid),
            "tasks/get" => task_id(params).and_then(|id| self.get(id)).map_err(invalid),
            "tasks/cancel" => task_id(params)
                .and_then(|id| self.cancel(id))
                .map_err(invalid),
            _ => self.rpc_result(params, format_result).await,
        };
        Some(match result {
            Ok(value) => json!({"jsonrpc":"2.0", "id":id, "result":value}),
            Err((code, message)) => {
                json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
            }
        })
    }

    async fn rpc_result<F>(&self, params: &Value, format_result: F) -> RpcResult
    where
        F: FnOnce(Result<Value, String>) -> Result<Value, String>,
    {
        let id = task_id(params).map_err(invalid)?;
        let outcome = self.result(id).await.map_err(invalid)?;
        let mut value = format_result(outcome).map_err(internal)?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| internal("Task result formatter must return an object".into()))?;
        let metadata = object.entry("_meta").or_insert_with(|| json!({}));
        let metadata = metadata
            .as_object_mut()
            .ok_or_else(|| internal("Task result metadata must be an object".into()))?;
        metadata.insert(RELATED_TASK.into(), json!({"taskId":id}));
        Ok(value)
    }
}

fn invalid(message: String) -> (i64, String) {
    (-32602, message)
}

fn internal(message: String) -> (i64, String) {
    (-32603, message)
}

fn task_id(params: &Value) -> Result<&str, String> {
    params
        .get("taskId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Missing or invalid taskId".into())
}

fn task_cursor(params: &Value) -> Result<Option<&str>, String> {
    if !params.is_null() && !params.is_object() {
        return Err("Task params must be an object".into());
    }
    params
        .get("cursor")
        .map(|value| value.as_str().ok_or_else(|| "Invalid task cursor".into()))
        .transpose()
}

fn ensure_open(store: &Store) -> Result<(), String> {
    if store.closed {
        Err("Task owner has closed".into())
    } else {
        Ok(())
    }
}

fn not_found() -> String {
    "Task not found or expired".into()
}

fn next_id(store: &mut Store) -> Result<String, String> {
    if store.namespace.is_none() {
        let mut entropy = [0; 16];
        getrandom::fill(&mut entropy).map_err(|error| format!("Task ID entropy: {error}"))?;
        let serial = NAMESPACE_SEQUENCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| "Task namespace exhausted")?;
        let hex = entropy
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        store.namespace = Some(format!("task-{hex}-{serial:x}"));
    }
    store.sequence = store
        .sequence
        .checked_add(1)
        .ok_or("Task sequence exhausted")?;
    Ok(format!(
        "{}-{:x}",
        store.namespace.as_deref().unwrap_or_default(),
        store.sequence
    ))
}

fn execution_result(result: Result<CaughtOutcome, tokio::time::error::Elapsed>) -> Outcome {
    match result {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Err("Task panicked".into()),
        Err(_) => Err("Task execution deadline elapsed".into()),
    }
}

fn bounded_outcome(outcome: Result<Value, String>) -> Result<Value, String> {
    match outcome {
        Ok(value) if value.to_string().len() > MAX_RESULT_BYTES => {
            Err("Task result exceeds 1 MiB".into())
        }
        Ok(value) => Ok(value),
        Err(message) => Err(bounded_message(&message)),
    }
}

fn bounded_message(message: &str) -> String {
    let end = message
        .char_indices()
        .map(|(index, _)| index)
        .find(|index| *index > MAX_MESSAGE_BYTES)
        .unwrap_or(message.len());
    let end = if end > MAX_MESSAGE_BYTES {
        message[..end]
            .char_indices()
            .last()
            .map_or(0, |(index, _)| index)
    } else {
        end
    };
    message[..end]
        .chars()
        .filter(|ch| !ch.is_control())
        .collect()
}

fn timestamp(unix_ms: u64) -> String {
    let unix_ms = unix_ms.min(253_402_300_799_999);
    let days = (unix_ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let month_part = (5 * doy + 2) / 153;
    let day = doy - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    let second = unix_ms / 1_000;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        second / 3_600 % 24,
        second / 60 % 60,
        second % 60,
        unix_ms % 1_000
    )
}

#[cfg(test)]
#[path = "background_tasks_tests.rs"]
mod tests;

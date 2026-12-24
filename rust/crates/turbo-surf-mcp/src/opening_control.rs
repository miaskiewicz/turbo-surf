//! Host-only lifecycle control shared before a mutable create call starts.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, Weak,
};
use std::time::Duration;
use tokio::sync::{watch, Notify};
use turbo_surf_render::NetworkEventLog;

static NEXT: AtomicU64 = AtomicU64::new(1);
const LIMIT: usize = 64;
#[derive(Clone, Default)]
pub(crate) struct Registry(Arc<Mutex<BTreeMap<String, Control>>>);
#[derive(Clone)]
pub(crate) struct Control(Arc<Entry>);
struct Entry {
    id: String,
    cancel: Arc<AtomicBool>,
    wake: watch::Sender<bool>,
    network: NetworkEventLog,
    state: Mutex<State>,
    finished: AtomicBool,
    joined: AtomicBool,
    finished_wake: Notify,
    thread: Mutex<Thread>,
}
#[derive(Default)]
struct State {
    ready: bool,
    job: Option<Weak<AtomicBool>>,
}
#[derive(Default)]
enum Thread {
    #[default]
    Pending,
    Running(std::thread::JoinHandle<()>),
    Joined,
}
pub(crate) struct WorkerLease(Control);
pub(crate) struct AdmissionGuard(Option<Control>);
impl AdmissionGuard {
    pub(crate) fn disarm(mut self) {
        self.0.take();
    }
}
impl Drop for AdmissionGuard {
    fn drop(&mut self) {
        if let Some(control) = self.0.take() {
            control.cancel();
            let _ = control.join();
        }
    }
}
pub(crate) struct JobLease {
    control: Control,
    flag: Arc<AtomicBool>,
}
impl Registry {
    pub(crate) fn register(
        &self,
        session_name: Option<&str>,
        network: NetworkEventLog,
    ) -> Result<(Control, WorkerLease), String> {
        let key = session_key(session_name)?;
        let mut entries = self.0.lock().unwrap();
        if let Some(old) = entries.get(&key) {
            if !old.0.finished.load(Ordering::Acquire) {
                return Err("A retained actor already owns this session".into());
            }
            old.join()?;
        }
        if entries.len() >= LIMIT && !entries.contains_key(&key) {
            return Err("Actor control registry exceeds 64 sessions".into());
        }
        let control = Control(Arc::new(Entry {
            id: format!("opening-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
            cancel: Arc::new(AtomicBool::new(false)),
            wake: watch::channel(false).0,
            network,
            state: Mutex::new(State::default()),
            finished: AtomicBool::new(false),
            joined: AtomicBool::new(false),
            finished_wake: Notify::new(),
            thread: Mutex::new(Thread::Pending),
        }));
        entries.insert(key, control.clone());
        Ok((control.clone(), WorkerLease(control)))
    }
    fn select(&self, args: &Value) -> Result<Control, String> {
        let name = match args.get("session_name") {
            None => None,
            Some(v) => Some(v.as_str().ok_or("session_name must be a string")?),
        };
        let key = session_key(name)?;
        self.0
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| "No registered retained actor".into())
    }
    pub(crate) async fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        let timeout = validate(name, args)?;
        let control = self.select(args)?;
        if name == "opening_state" {
            return Ok(control.snapshot());
        }
        let id = args["id"]
            .as_str()
            .ok_or("id must be an opening_state lifecycle token")?;
        control.request_close(id, name == "close_opening_target")?;
        tokio::time::timeout(Duration::from_millis(timeout), control.wait())
            .await
            .map_err(|_| "Actor close requested but owner completion timed out")??;
        control.join()?;
        Ok(json!({"id":id,"closed":true,"phase":"closed"}))
    }
}
/// A clone-only host view; it never borrows the busy mutable session.
pub struct OpeningAccess {
    root: Registry,
    named: BTreeMap<String, Registry>,
}
impl crate::Session {
    pub fn opening_access(&self) -> OpeningAccess {
        OpeningAccess {
            root: self.opening_controls.clone(),
            named: self
                .named_sessions
                .iter()
                .map(|(name, session)| (name.clone(), session.opening_controls.clone()))
                .collect(),
        }
    }
}
impl OpeningAccess {
    pub async fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        crate::network_config::validate_tool(name, args)?;
        let mut args = args
            .as_object()
            .ok_or("Opening control arguments must be an object")?
            .clone();
        let registry = match args.remove("session_name") {
            None => &self.root,
            Some(Value::String(name)) => {
                session_key(Some(&name))?;
                self.named.get(&name).ok_or("unknown session")?
            }
            Some(_) => return Err("session_name must be a string".into()),
        };
        registry.call(name, &Value::Object(args)).await
    }
    pub async fn rpc(&self, request: &Value) -> Option<Value> {
        let id = request.get("id")?;
        if request["method"] != "tools/call" {
            return None;
        }
        let name = request["params"]["name"].as_str()?;
        if !handles(name) {
            return None;
        }
        let empty = json!({});
        let args = match request["params"].get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(value @ Value::Object(_)) => value,
            Some(_) => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"tools/call: 'arguments' must be an object"}}),
                )
            }
        };
        let result = crate::output_policy::tool_result(
            self.call(name, args).await,
            crate::output_policy::Origin::Unavailable(
                "Busy control output may include multiple or historical origins".into(),
            ),
        );
        let result = match result {
            Ok(result) => result,
            Err(error) => return Some(crate::err(id.clone(), -32603, &error)),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
impl Control {
    pub(crate) fn is_closed(&self) -> bool {
        self.0.finished.load(Ordering::Acquire) && self.0.joined.load(Ordering::Acquire)
    }
    pub(crate) fn admission(&self) -> AdmissionGuard {
        AdmissionGuard(Some(self.clone()))
    }
    pub(crate) fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.0.cancel.clone()
    }
    pub(crate) fn cancellation(&self) -> watch::Receiver<bool> {
        self.0.wake.subscribe()
    }
    pub(crate) fn mark_ready(&self) -> Result<(), String> {
        let mut state = self.0.state.lock().unwrap();
        if self.0.cancel.load(Ordering::Acquire) || self.0.finished.load(Ordering::Acquire) {
            return Err("Retained actor opening cancelled".into());
        }
        state.ready = true;
        Ok(())
    }
    pub(crate) fn job(&self, flag: Arc<AtomicBool>) -> Result<JobLease, String> {
        let mut state = self.0.state.lock().unwrap();
        if self.0.cancel.load(Ordering::Acquire) || self.0.finished.load(Ordering::Acquire) {
            flag.store(true, Ordering::Release);
            return Err("Retained actor closed".into());
        }
        if state.job.as_ref().and_then(Weak::upgrade).is_some() {
            return Err("Retained actor already has an active job".into());
        }
        state.job = Some(Arc::downgrade(&flag));
        Ok(JobLease {
            control: self.clone(),
            flag,
        })
    }
    pub(crate) fn cancel(&self) {
        let state = self.0.state.lock().unwrap();
        self.cancel_locked(&state);
    }
    fn cancel_locked(&self, state: &State) {
        self.0.cancel.store(true, Ordering::Release);
        if let Some(flag) = state.job.as_ref().and_then(Weak::upgrade) {
            flag.store(true, Ordering::Release);
        }
        self.0.network.close();
        self.0.wake.send_replace(true);
    }
    fn request_close(&self, id: &str, opening: bool) -> Result<(), String> {
        if id != self.0.id {
            return Err("Stale or foreign actor lifecycle token".into());
        }
        {
            let state = self.0.state.lock().unwrap();
            if opening && state.ready {
                return Err(
                    "Actor opening already published; use close_actor or close_target".into(),
                );
            }
            self.cancel_locked(&state);
        }
        Ok(())
    }
    pub(crate) fn set_thread(&self, thread: std::thread::JoinHandle<()>) -> Result<(), String> {
        let mut current = self.0.thread.lock().unwrap();
        if !matches!(*current, Thread::Pending) {
            drop(current);
            self.cancel();
            let _ = thread.join();
            return Err("Actor worker already registered".into());
        }
        *current = Thread::Running(thread);
        self.0.finished_wake.notify_waiters();
        Ok(())
    }
    pub(crate) fn spawn_failed(&self) {
        let mut thread = self.0.thread.lock().unwrap();
        if matches!(*thread, Thread::Pending) {
            *thread = Thread::Joined;
            self.0.joined.store(true, Ordering::Release);
        }
        self.cancel();
        self.0.finished_wake.notify_waiters();
    }
    pub(crate) fn join(&self) -> Result<(), String> {
        let mut state = self.0.thread.lock().unwrap();
        let result = match std::mem::replace(&mut *state, Thread::Joined) {
            Thread::Running(thread) => thread
                .join()
                .map_err(|_| "Retained actor worker panicked".into()),
            Thread::Joined => Ok(()),
            Thread::Pending => {
                *state = Thread::Pending;
                Err("Retained actor worker not registered".into())
            }
        };
        if !matches!(*state, Thread::Pending) {
            self.0.joined.store(true, Ordering::Release);
        }
        result
    }
    async fn wait(&self) -> Result<(), String> {
        loop {
            let changed = self.0.finished_wake.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.0.finished.load(Ordering::Acquire)
                && !matches!(*self.0.thread.lock().unwrap(), Thread::Pending)
            {
                return Ok(());
            }
            changed.await;
        }
    }
    fn snapshot(&self) -> Value {
        let state = self.0.state.lock().unwrap();
        let finished = self.0.finished.load(Ordering::Acquire);
        let phase = if self.is_closed() {
            "closed"
        } else if finished || self.0.cancel.load(Ordering::Acquire) {
            "closing"
        } else if state.ready {
            "ready"
        } else {
            "opening"
        };
        json!({"id":self.0.id,"phase":phase,"ready":state.ready})
    }
}
impl Drop for WorkerLease {
    fn drop(&mut self) {
        self.0 .0.network.close();
        self.0 .0.finished.store(true, Ordering::Release);
        self.0 .0.finished_wake.notify_waiters();
    }
}
impl Drop for JobLease {
    fn drop(&mut self) {
        let mut state = self.control.0.state.lock().unwrap();
        if state
            .job
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|flag| Arc::ptr_eq(&flag, &self.flag))
        {
            state.job = None;
        }
    }
}
fn session_key(name: Option<&str>) -> Result<String, String> {
    match name {
        None => Ok(String::new()),
        Some(name) if !name.is_empty() && name.len() <= 128 => Ok(name.into()),
        _ => Err("session_name must contain 1 to 128 bytes".into()),
    }
}
fn validate(name: &str, args: &Value) -> Result<u64, String> {
    if !handles(name) {
        return Err("Unknown opening control".into());
    }
    let object = args
        .as_object()
        .ok_or("Opening control arguments must be an object")?;
    for key in object.keys() {
        if !matches!(key.as_str(), "session_name" | "id" | "timeout_ms") {
            return Err(format!("Unsupported opening control argument {key}"));
        }
    }
    match args.get("timeout_ms") {
        None => Ok(5000),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=30000).contains(n))
            .ok_or_else(|| "timeout_ms must be an integer from 1 to 30000".into()),
    }
}
pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "opening_state" | "close_opening_target" | "close_actor"
    )
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for name in ["opening_state", "close_opening_target", "close_actor"] {
        let mut schema = json!({"name":name,"description":"Host-only retained actor lifecycle control, available while create_page or guest work is pending. opening_state returns an opaque lifecycle token. close_opening_target cancels only unpublished initial admission and all its unpublished targets; close_actor retires all targets. Close succeeds only after native owner completion and join; stale lifecycle tokens reject.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"session_name":{"type":"string","minLength":1,"maxLength":128},"id":{"type":"string"},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}}}});
        if name != "opening_state" {
            schema["inputSchema"]["required"] = json!(["id"]);
        }
        list.push(schema);
    }
}
#[cfg(test)]
#[path = "opening_control_tests.rs"]
mod tests;

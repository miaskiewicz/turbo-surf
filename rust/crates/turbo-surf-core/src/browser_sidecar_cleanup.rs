//! Runtime-independent owned-process retirement and shutdown barrier.
use super::{Child, ProcessGroup, ProfileRoot};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};
#[derive(Default)]
struct Counts {
    pending: usize,
    error: Option<String>,
}
#[derive(Default)]
struct State {
    counts: Mutex<Counts>,
    changed: Notify,
}
fn state() -> Arc<State> {
    static S: OnceLock<Arc<State>> = OnceLock::new();
    S.get_or_init(|| Arc::new(State::default())).clone()
}
struct Lease {
    state: Arc<State>,
    done: bool,
}
impl Lease {
    fn new(state: Arc<State>) -> Self {
        state
            .counts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending += 1;
        Self { state, done: false }
    }
    fn finish(&mut self, result: &Result<(), String>) {
        if self.done {
            return;
        }
        self.done = true;
        let mut c = self.state.counts.lock().unwrap_or_else(|e| e.into_inner());
        c.pending = c.pending.saturating_sub(1);
        if let Err(e) = result {
            c.error.get_or_insert_with(|| e.clone());
        }
        drop(c);
        self.state.changed.notify_waiters();
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.finish(&Err("Sidecar cleanup worker ended before retirement".into()));
    }
}
pub(super) async fn drain() -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(8), drain_state(state()))
        .await
        .map_err(|_| "Sidecar cleanup drain deadline exceeded".to_owned())?
}
async fn drain_state(state: Arc<State>) -> Result<(), String> {
    loop {
        let changed = state.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        {
            let c = state.counts.lock().unwrap_or_else(|e| e.into_inner());
            if c.pending == 0 {
                return c.error.clone().map_or(Ok(()), Err);
            }
        }
        changed.await;
    }
}
#[derive(Clone, Copy)]
struct Bounds {
    grace: Duration,
    force: Duration,
}
impl Default for Bounds {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(3),
            force: Duration::from_secs(2),
        }
    }
}
pub(super) struct Ticket {
    send: Option<mpsc::Sender<Work>>,
    done: Option<oneshot::Receiver<Result<(), String>>>,
    profile: Option<ProfileRoot>,
    lease: Option<Lease>,
    bounds: Bounds,
}
impl Ticket {
    pub(super) fn new(profile: Option<ProfileRoot>) -> Result<Self, String> {
        Self::prepare(profile, state(), Bounds::default())
    }
    fn prepare(
        profile: Option<ProfileRoot>,
        state: Arc<State>,
        bounds: Bounds,
    ) -> Result<Self, String> {
        Self::prepare_with_worker(profile, state, bounds, |receive, done| {
            std::thread::Builder::new()
                .name("surf-sidecar-reap".into())
                .spawn(move || {
                    if let Ok(work) = receive.recv() {
                        let _ = done.send(work.run());
                    }
                })
                .map(|_| ())
        })
    }
    fn prepare_with_worker(
        mut profile: Option<ProfileRoot>,
        state: Arc<State>,
        bounds: Bounds,
        starter: impl FnOnce(
            mpsc::Receiver<Work>,
            oneshot::Sender<Result<(), String>>,
        ) -> std::io::Result<()>,
    ) -> Result<Self, String> {
        let mut lease = Lease::new(state);
        let (send, receive) = mpsc::channel::<Work>();
        let (done, wait) = oneshot::channel();
        let thread = starter(receive, done);
        if thread.is_err() {
            let result = profile.take().map_or(Ok(()), ProfileRoot::remove);
            let error = result
                .err()
                .unwrap_or_else(|| "Sidecar cleanup worker could not start".into());
            lease.finish(&Err(error.clone()));
            return Err(error);
        }
        Ok(Self {
            send: Some(send),
            done: Some(wait),
            profile,
            lease: Some(lease),
            bounds,
        })
    }
    fn dispatch(&mut self, child: Option<Child>, group: Option<ProcessGroup>) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        let mut work = Work {
            child,
            group,
            profile: self.profile.take(),
            lease: Some(lease),
            bounds: self.bounds,
            initial: None,
        };
        work.initial = work.signal(true).err();
        if let Some(send) = self.send.take() {
            if let Err(error) = send.send(work) {
                let _ = error.0.run();
            }
        } else {
            let _ = work.run();
        }
    }
    pub(super) fn detach(mut self, child: Option<Child>, group: Option<ProcessGroup>) {
        self.dispatch(child, group);
    }
    pub(super) async fn finish(
        mut self,
        child: Option<Child>,
        group: Option<ProcessGroup>,
    ) -> Result<(), String> {
        self.dispatch(child, group);
        let done = self
            .done
            .take()
            .ok_or("Sidecar cleanup completion is unavailable")?;
        done.await
            .map_err(|_| "Sidecar cleanup worker lost its result".to_owned())?
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.dispatch(None, None);
    }
}
struct Work {
    child: Option<Child>,
    group: Option<ProcessGroup>,
    profile: Option<ProfileRoot>,
    lease: Option<Lease>,
    bounds: Bounds,
    initial: Option<String>,
}
impl Work {
    fn signal(&mut self, grace: bool) -> Result<(), String> {
        if let Some(group) = &mut self.group {
            if grace {
                group.graceful()
            } else {
                group.force()
            }
        } else {
            if let Some(child) = &mut self.child {
                let _ = child.start_kill();
            }
            Ok(())
        }
    }
    fn reap_child(&mut self) -> Result<bool, String> {
        let Some(child) = &mut self.child else {
            return Ok(true);
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                self.child.take();
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(_) => Err("Sidecar cleanup could not reap its child".into()),
        }
    }
    fn wait(&mut self, budget: Duration) -> Result<bool, String> {
        let deadline = Instant::now() + budget;
        loop {
            let child_done = self.reap_child()?;
            let group_done = match &self.group {
                Some(group) => !group.alive()?,
                None => true,
            };
            if child_done && group_done {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn clean(&mut self) -> Result<(), String> {
        if let Some(error) = self.initial.take() {
            return Err(error);
        }
        if !self.wait(self.bounds.grace)? {
            self.signal(false)?;
            if !self.wait(self.bounds.force)? {
                return Err("Sidecar cleanup exceeded its process retirement deadline".into());
            }
            if self.profile.is_some() {
                if let Some(group) = &mut self.group {
                    group.release();
                }
                return Err(
                    "Forced sidecar shutdown could not certify detached browser retirement".into(),
                );
            }
        }
        if let Some(group) = &mut self.group {
            group.release();
        }
        self.profile.take().map_or(Ok(()), ProfileRoot::remove)
    }
    fn run(mut self) -> Result<(), String> {
        let result = self.clean();
        if result.is_err() {
            let _ = self.signal(false);
            if let Some(profile) = self.profile.take() {
                profile.preserve();
            }
        }
        if let Some(mut lease) = self.lease.take() {
            lease.finish(&result);
        }
        result
    }
}
#[cfg(test)]
#[path = "browser_sidecar_cleanup_tests.rs"]
mod tests;

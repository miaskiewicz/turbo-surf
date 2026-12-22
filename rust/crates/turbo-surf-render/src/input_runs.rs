//! Captured input runs survive a dropped host future until scoped cancellation.
use super::*;
use std::collections::BTreeMap;

type Key = (u64, u64);
#[derive(Clone, Default)]
struct CommandCancelFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);
pub(super) fn command_cancel_flag(
    state: &OpState,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    state
        .try_borrow::<CommandCancelFlag>()
        .map(|flag| flag.0.clone())
        .unwrap_or_default()
}

pub(super) fn install_cancel_flag(
    rt: &mut JsRuntime,
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    rt.v8_isolate().set_slot(host_cancel::Signal(flag.clone()));
    rt.op_state().borrow_mut().put(CommandCancelFlag(flag));
}

struct Pending {
    context: v8::Global<v8::Context>,
    cancel: v8::Global<v8::Function>,
    deadline: std::time::Instant,
    canceled: Rc<tokio::sync::Notify>,
    command_cancel: CommandCancelFlag,
}
#[derive(Default)]
struct Runs(BTreeMap<Key, Pending>);
pub(super) struct Started {
    pub(super) key: Key,
    pub(super) callback: v8::Global<v8::Function>,
}

fn cancel(rt: &mut JsRuntime, pending: Pending) {
    pending.canceled.notify_one();
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, pending.context);
    let scope = &mut v8::ContextScope::new(scope, context);
    // Retirement can make device cleanup unavailable. Private timer cleanup runs first.
    v8::tc_scope!(let scope, scope);
    let callback = v8::Local::new(scope, pending.cancel);
    let receiver = v8::undefined(scope).into();
    callback.call(scope, receiver, &[]);
}

pub(super) fn begin(
    rt: &mut JsRuntime,
    selected: &v8::Global<v8::Context>,
    owner: u64,
    budget_ms: u64,
) -> Result<Started, String> {
    begin_with(rt, selected, owner, budget_ms, |driver| &driver.input)
}

/// A fresh owner-scoped maintenance authority for hover reconciliation. It is a
/// new run keyed by this document's physical identity — never a reused or
/// completed input run — recognized by `op_host_input_check`, and drives the
/// driver's private `reconcile` callback.
pub(super) fn begin_maintenance(
    rt: &mut JsRuntime,
    selected: &v8::Global<v8::Context>,
    owner: u64,
    budget_ms: u64,
) -> Result<Started, String> {
    begin_with(rt, selected, owner, budget_ms, |driver| &driver.reconcile)
}

fn begin_with(
    rt: &mut JsRuntime,
    selected: &v8::Global<v8::Context>,
    owner: u64,
    budget_ms: u64,
    select: impl Fn(&HostInputDriver) -> &v8::Weak<v8::Function>,
) -> Result<Started, String> {
    let abandoned = {
        let shared = rt.op_state();
        let mut state = shared.borrow_mut();
        if !state.has::<Runs>() {
            state.put(Runs::default());
        }
        std::mem::take(&mut state.borrow_mut::<Runs>().0)
    };
    // Exclusive PageSession access means prior retained runs came from dropped futures.
    for (_, pending) in abandoned {
        cancel(rt, pending);
    }
    let command_cancel = CommandCancelFlag(command_cancel_flag(&rt.op_state().borrow()));
    let (key, callback, pending) = {
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let document = input_documents::describe(scope, context, owner)?;
        let driver = context
            .get_slot::<HostInputDriver>()
            .ok_or("Host input driver unavailable")?;
        let callback = crate::context_ownership::local(scope, select(driver.as_ref()));
        let cancel = crate::context_ownership::local(scope, &driver.cancel);
        (
            (document.token(), document.generation()),
            v8::Global::new(scope, callback),
            Pending {
                context: selected.clone(),
                cancel: v8::Global::new(scope, cancel),
                canceled: Rc::new(tokio::sync::Notify::new()),
                command_cancel,
                deadline: std::time::Instant::now() + std::time::Duration::from_millis(budget_ms),
            },
        )
    };
    rt.op_state()
        .borrow_mut()
        .borrow_mut::<Runs>()
        .0
        .insert(key, pending);
    Ok(Started { key, callback })
}

pub(super) fn finish(rt: &mut JsRuntime, key: Key, failed: bool) {
    let pending = rt
        .op_state()
        .borrow_mut()
        .borrow_mut::<Runs>()
        .0
        .remove(&key)
        .expect("an input future exclusively owns its registered run");
    if failed {
        cancel(rt, pending);
    }
}

impl PageSession {
    /// Install this command's thread-safe cancellation signal. Each command must use
    /// a fresh flag; the signal carries no isolate or document handle across threads.
    pub fn set_command_cancel_flag(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        install_cancel_flag(&mut self.rt, flag);
    }

    /// Cancel a retained input run after dropping its future. The original document
    /// reference remains valid for cancellation after navigation or closure.
    /// Returns false when no run with that physical identity belongs to this session.
    /// Already-dispatched events and admitted navigation are not rolled back.
    pub fn cancel_document_input(&mut self, document: &DocumentHandle) -> Result<bool, String> {
        let _activation = self.rt.activation_key().enter();
        let pending = {
            let shared = self.rt.op_state();
            let mut state = shared.borrow_mut();
            if !state.has::<Runs>() {
                return Ok(false);
            }
            state
                .borrow_mut::<Runs>()
                .0
                .remove(&(document.token(), document.generation()))
        };
        let Some(pending) = pending else {
            return Ok(false);
        };
        cancel(&mut self.rt, pending);
        Ok(true)
    }
}

// A binding event dispatcher may contain V8 termination. Check the host deadline
// again before granting another event or default action to the same input run.
#[op2(fast)]
pub(super) fn op_host_input_check(state: &mut OpState) -> Result<(), JsErrorBox> {
    check_host_input(state)
}

pub(super) fn check_host_input(state: &mut OpState) -> Result<(), JsErrorBox> {
    let pending = state.borrow::<Runs>().0.values().next();
    if pending.is_some_and(|run| {
        run.command_cancel
            .0
            .load(std::sync::atomic::Ordering::Acquire)
    }) {
        return Err(JsErrorBox::generic("Host input was canceled"));
    }
    if pending.is_some_and(|run| std::time::Instant::now() < run.deadline) {
        Ok(())
    } else {
        Err(JsErrorBox::generic(
            "Host input exceeded the session execution budget",
        ))
    }
}

// Gesture timing is host time even when the page uses accelerated hydration timers.
#[op2]
pub(super) async fn op_host_input_delay(state: Rc<RefCell<OpState>>, milliseconds: u32) {
    let canceled = state
        .borrow()
        .borrow::<Runs>()
        .0
        .values()
        .next()
        .expect("a private input delay belongs to an active run")
        .canceled
        .clone();
    tokio::select! {
        _ = tokio::time::sleep(std::time::Duration::from_millis(milliseconds.into())) => {},
        _ = canceled.notified() => {},
    }
}

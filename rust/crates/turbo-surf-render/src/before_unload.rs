//! A cancellable native document-leave gate, before history/network retirement.
use super::*;
use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub(super) const CANCELED: &str = "Navigation canceled by beforeunload";
const MAX_DOCUMENTS: usize = 256;

#[derive(Default)]
struct Running(Cell<bool>);
struct Guard(Vec<Rc<Running>>);
impl Drop for Guard {
    fn drop(&mut self) {
        for flag in &self.0 {
            flag.0.set(false);
        }
    }
}
#[derive(Default)]
struct TerminationNesting(Rc<Cell<usize>>);
struct Firing(Rc<Cell<usize>>);
impl Drop for Firing {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// HTML termination nesting belongs to the agent, including sibling popup calls.
pub(super) fn simple_dialogs_blocked(scope: &v8::PinScope) -> bool {
    simple_dialogs_blocked_state(&JsRuntime::op_state_from(scope).borrow())
}

pub(super) fn simple_dialogs_blocked_state(state: &OpState) -> bool {
    state
        .try_borrow::<TerminationNesting>()
        .is_some_and(|nesting| nesting.0.get() != 0)
}

fn begin_firing(scope: &v8::PinScope) -> Result<Firing, String> {
    let shared = JsRuntime::op_state_from(scope);
    let mut state = shared.borrow_mut();
    if !state.has::<TerminationNesting>() {
        state.put(TerminationNesting::default());
    }
    let nesting = state.borrow::<TerminationNesting>().0.clone();
    let next = nesting
        .get()
        .checked_add(1)
        .ok_or("beforeunload termination nesting overflow")?;
    nesting.set(next);
    Ok(Firing(nesting))
}

struct Lease<'s> {
    context: v8::Local<'s, v8::Context>,
    document: v8::Local<'s, v8::Object>,
}

pub(super) fn dispatching(context: v8::Local<v8::Context>) -> bool {
    context
        .get_slot::<Running>()
        .is_some_and(|flag| flag.0.get())
}

fn alive(scope: &mut v8::PinScope, lease: &Lease<'_>) -> bool {
    lease.context.get_slot::<FrameRetired>().is_none()
        && lease
            .context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .is_some_and(|document| document == lease.document)
}

fn documents<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    root: v8::Local<'s, v8::Context>,
) -> Result<Vec<Lease<'s>>, String> {
    let mut contexts = vec![root];
    let mut index = 0;
    while index < contexts.len() {
        let children = frame_children(scope, contexts[index]);
        if contexts.len().saturating_add(children.len()) > MAX_DOCUMENTS {
            return Err("beforeunload exceeds 256 active documents".into());
        }
        contexts.extend(children);
        index += 1;
    }
    contexts
        .into_iter()
        .map(|context| {
            let document = context
                .get_slot::<ActiveDocument>()
                .and_then(|document| document.0.to_local(scope))
                .ok_or("beforeunload document is unavailable")?;
            Ok(Lease { context, document })
        })
        .collect()
}

fn enter(leases: &[Lease<'_>]) -> Result<Guard, String> {
    if leases.iter().any(|lease| dispatching(lease.context)) {
        return Err("Reentrant navigation during beforeunload is blocked".into());
    }
    let mut flags = Vec::new();
    for lease in leases {
        let flag = lease.context.get_slot::<Running>().unwrap_or_else(|| {
            let flag = Rc::new(Running::default());
            lease.context.set_slot(flag.clone());
            flag
        });
        flag.0.set(true);
        flags.push(flag);
    }
    Ok(Guard(flags))
}

fn interrupted(
    scope: &v8::PinScope,
    deadline: Option<Instant>,
    canceled: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    if canceled.load(Ordering::Acquire) {
        return Err("beforeunload execution canceled".into());
    }
    if Watchdog::has_exceeded(scope)
        || scope.is_execution_terminating()
        || deadline.is_some_and(|deadline| Instant::now() >= deadline)
    {
        return Err("beforeunload exceeded its execution deadline".into());
    }
    Ok(())
}

fn fire<'s>(scope: &mut v8::PinScope<'s, '_>, lease: &Lease<'s>) -> Result<bool, String> {
    let _firing = begin_firing(scope)?;
    let context = lease.context;
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let result = async_owner::with_document(scope, context, |scope| {
        let callback = host_capability(scope, context, "beforeUnload")
            .ok_or("Native beforeunload host capability is unavailable")?;
        let undefined = v8::undefined(scope);
        let value = callback
            .call(scope, undefined.into(), &[])
            .ok_or("Native beforeunload dispatch failed")?;
        if !value.is_boolean() {
            return Err("Native beforeunload verdict is not a boolean");
        }
        Ok(value.is_true())
    })?;
    if scope.has_terminated() {
        return Err("beforeunload exceeded its execution deadline".into());
    }
    if let Some(error) = scope.exception() {
        return Err(error.to_rust_string_lossy(scope));
    }
    result.map_err(str::to_owned)
}

fn may_prompt(context: v8::Local<v8::Context>, requested: bool, shown: bool) -> bool {
    requested
        && !shown
        && user_activation::has_been_active(context)
        && !context
            .get_slot::<FrameSandbox>()
            .is_some_and(|policy| policy.modals_blocked)
}

fn ask<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    deadline: Option<Instant>,
    canceled: &std::sync::atomic::AtomicBool,
) -> Result<bool, String> {
    let metadata = request_frame_metadata(scope, context, None);
    let target = auxiliary_pages::top_level_identity(scope, context).map(|id| id.0.to_string());
    let shared = JsRuntime::op_state_from(scope);
    let (log, primary) = {
        let state = shared.borrow();
        let primary = target.as_ref().is_none_or(|target| {
            state
                .borrow::<auxiliary_pages::Pages>()
                .events
                .root()
                .as_ref()
                == Some(target)
        });
        (state.borrow::<NetworkLog>().clone(), primary)
    };
    let request = crate::DialogRequest {
        id: 0,
        owner: target.unwrap_or_else(|| "legacy-root".into()),
        primary,
        kind: crate::DialogKind::BeforeUnload,
        message: Vec::new(),
        default_value: Vec::new(),
    };
    let reply = log.dialogs().request(request, deadline,
        || Watchdog::has_exceeded(scope) || scope.is_execution_terminating() || canceled.load(Ordering::Acquire),
        |request| log.push(serde_json::json!({"event":"dialog","id":request.id.to_string(),"type":"beforeunload","messageUnits":[],"defaultValueUnits":[],"context":{"frame":metadata}})),
    );
    // Normalize cancellation/deadline even when the modal broker reports it first.
    interrupted(scope, deadline, canceled)?;
    Ok(reply?.accepted)
}

fn live_source(scope: &mut v8::PinScope, lease: &Lease<'_>, root: bool) -> Result<bool, String> {
    if alive(scope, lease) {
        return Ok(true);
    }
    if root {
        return Err("beforeunload source document changed or retired".into());
    }
    Ok(false)
}

fn dispatch_live<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    lease: &Lease<'s>,
    root: bool,
    deadline: Option<Instant>,
    canceled: &std::sync::atomic::AtomicBool,
) -> Result<Option<bool>, String> {
    interrupted(scope, deadline, canceled)?;
    if !live_source(scope, lease, root)? {
        return Ok(None);
    }
    let requested = fire(scope, lease)?;
    interrupted(scope, deadline, canceled)?;
    Ok(live_source(scope, lease, root)?.then_some(requested))
}

/// The caller must own an active execution watchdog when entering through V8.
/// No history, request, document retirement, or close is admitted on a false/error.
pub(super) fn check_scope<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    root: v8::Local<'s, v8::Context>,
    deadline: Option<Instant>,
) -> Result<bool, String> {
    if dispatching(root) || simple_dialogs_blocked(scope) {
        return Ok(false);
    }
    // Observe a pre-set cancel flag before any expensive documents() /
    // enter() work so slow CI runners can't deadline-bust an already-canceled
    // check. The subsequent loop still re-checks on every dispatch boundary.
    let canceled = input_runs::command_cancel_flag(&JsRuntime::op_state_from(scope).borrow());
    interrupted(scope, deadline, &canceled)?;
    let leases = documents(scope, root)?;
    let _guard = enter(&leases)?;
    let mut shown = false;
    let mut allowed = true;
    for (index, lease) in leases.iter().enumerate() {
        let Some(requested) = dispatch_live(scope, lease, index == 0, deadline, &canceled)? else {
            continue;
        };
        if may_prompt(lease.context, requested, shown) {
            shown = true;
            if !ask(scope, lease.context, deadline, &canceled)? {
                allowed = false;
            }
        }
    }
    interrupted(scope, deadline, &canceled)?;
    Ok(allowed)
}

/// A weak source lease; it never keeps a guest realm alive in a request queue.
pub(super) struct Permit {
    document: v8::Weak<v8::Object>,
    pub(super) started: Instant,
}

pub(super) fn admit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<Option<Permit>, String> {
    let started = Instant::now();
    if !check_scope(scope, context, None)? {
        return Ok(None);
    }
    let document = context
        .get_slot::<ActiveDocument>()
        .and_then(|document| document.0.to_local(scope))
        .ok_or("beforeunload source document unavailable")?;
    Ok(Some(Permit {
        document: v8::Weak::new(scope, document),
        started,
    }))
}

pub(super) fn permits(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    permit: &Permit,
) -> bool {
    let document = context
        .get_slot::<ActiveDocument>()
        .and_then(|document| document.0.to_local(scope));
    permit
        .document
        .to_local(scope)
        .is_some_and(|source| Some(source) == document)
}

/// Driver entry; the absolute deadline covers event handlers and the modal reply.
pub(super) fn check(rt: &mut OwnedRuntime, target: u64, budget_ms: u64) -> Result<bool, String> {
    if budget_ms == 0 {
        return Err("beforeunload budget must be positive".into());
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(budget_ms))
        .ok_or("beforeunload deadline is outside the clock range")?;
    check_until(rt, target, deadline)
}

pub(super) fn check_until(
    rt: &mut OwnedRuntime,
    target: u64,
    deadline: Instant,
) -> Result<bool, String> {
    let _activation = rt.activation_key().enter();
    let watchdog = Watchdog::until(rt.v8_isolate(), deadline);
    let result = (|| {
        deno_core::scope!(scope, rt);
        let root = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        )?;
        check_scope(scope, root, Some(deadline))
    })();
    let exceeded = watchdog.exceeded.clone();
    drop(watchdog);
    // check_scope's own cancel/deadline detection runs with the current flag
    // state, so keep its error whenever it reported one. Only fall back to the
    // watchdog's own "exceeded" when check_scope returned Ok but the watchdog
    // had already tripped (a healthy path that ran past the deadline).
    if let Err(error) = &result {
        if exceeded.load(Ordering::Relaxed) && !Watchdog::any_active(rt.v8_isolate()) {
            rt.v8_isolate().cancel_terminate_execution();
        }
        return Err(error.clone());
    }
    if exceeded.load(Ordering::Relaxed) {
        if !Watchdog::any_active(rt.v8_isolate()) {
            rt.v8_isolate().cancel_terminate_execution();
        }
        return Err("beforeunload exceeded its execution deadline".into());
    }
    result
}

pub(super) fn require(rt: &mut OwnedRuntime, target: u64, budget_ms: u64) -> Result<(), String> {
    if check(rt, target, budget_ms)? {
        Ok(())
    } else {
        Err(CANCELED.into())
    }
}

#[derive(Default)]
struct FrameCancellation(Cell<bool>);

pub(super) fn clear_frame_cancellation(context: v8::Local<v8::Context>) {
    if let Some(flag) = context.get_slot::<FrameCancellation>() {
        flag.0.set(false);
    }
}

pub(super) fn take_frame_cancellation(context: v8::Local<v8::Context>) -> bool {
    context
        .get_slot::<FrameCancellation>()
        .is_some_and(|flag| flag.0.replace(false))
}

/// Invoked before either frame-source path changes epochs or retires a realm.
#[op2(reentrant)]
pub(super) fn op_before_unload_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    #[string] source_url: Option<String>,
) -> Result<bool, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    if simple_dialogs_blocked(scope) {
        return Ok(false);
    }
    for context in frame_children(scope, parent) {
        let matched = context
            .get_slot::<FrameHost>()
            .and_then(|host| host.0.to_local(scope))
            == Some(host);
        if !matched {
            continue;
        }
        clear_frame_cancellation(context);
        if let Some(url) = source_url
            .as_deref()
            .and_then(|url| ModuleSpecifier::parse(url).ok())
        {
            v8::tc_scope!(let scope, scope);
            let handled = window_proxy::navigate_fragment(scope, context, &url, false);
            if scope.has_terminated() {
                return Err(JsErrorBox::generic(
                    "Frame fragment navigation exceeded its execution deadline",
                ));
            }
            if let Some(error) = scope.exception() {
                return Err(JsErrorBox::generic(error.to_rust_string_lossy(scope)));
            }
            // A handled fragment preserves the realm, so the caller must skip load.
            if handled {
                return Ok(false);
            }
        }
        let allowed = check_scope(scope, context, None).map_err(JsErrorBox::generic)?;
        if !allowed {
            let flag = Rc::new(FrameCancellation(Cell::new(true)));
            context.set_slot(flag);
        }
        return Ok(allowed);
    }
    Ok(true)
}

fn document_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, document);
    let handle = turbo_dom_browser_env::host_internals::handle_of(scope, document)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    if turbo_dom_browser_env::host_internals::with_tree(|tree| tree.node_type_id(handle)) != Some(9)
    {
        return Err(JsErrorBox::type_error("Illegal invocation"));
    }
    document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Document realm is unavailable"))
}

#[op2(nofast, reentrant)]
pub(super) fn op_before_unload_document_allowed<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    let context = document_context(scope, document)?;
    let active = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope));
    Ok(active != Some(document) || !dispatching(context))
}

#[op2(nofast, reentrant)]
pub(super) fn op_before_unload_reset<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = document_context(scope, document)?;
    let active = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope));
    if active != Some(document) {
        return Ok(());
    }
    let callback = host_capability(scope, context, "resetBeforeUnload")
        .ok_or_else(|| JsErrorBox::generic("Native beforeunload reset is unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let undefined = v8::undefined(scope);
    callback
        .call(scope, undefined.into(), &[])
        .ok_or_else(|| JsErrorBox::generic("Native beforeunload reset failed"))?;
    Ok(())
}

#[cfg(test)]
#[path = "before_unload_tests.rs"]
mod tests;

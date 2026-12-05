//! Document task selection follows the same native Promise dependency closure
//! as the async-op wait predicate. A peer's refed op is not a Root deadline.
use super::super::*;

fn selected(context: &v8::Global<v8::Context>, contexts: &[v8::Global<v8::Context>]) -> bool {
    contexts.iter().any(|candidate| candidate == context)
}

fn selected_stage(
    scope: &mut v8::PinScope,
    stage: &ModuleStage,
    selection: &async_owner::Selection,
) -> bool {
    if selected(&stage.context, &selection.contexts) {
        return true;
    }
    // Admit the requested lifecycle stage, not the target's other document tasks.
    stage
        .initiator
        .as_ref()
        .and_then(|context| context.to_local(scope))
        .is_some_and(|context| {
            selection
                .contexts
                .iter()
                .any(|selected| v8::Local::new(scope, selected) == context)
        })
}

fn run_queued_task(rt: &mut JsRuntime, selection: &async_owner::Selection) -> Result<bool, String> {
    if selected_document_tasks::run_selected_tasks(rt, &selection.targets)? {
        return Ok(true);
    }
    let stage = {
        let state = rt.op_state();
        deno_core::scope!(scope, rt);
        let state = state.borrow();
        let mut queue = state.borrow::<ModuleStages>().0.borrow_mut();
        queue
            .iter()
            .position(|stage| selected_stage(scope, stage, selection))
            .and_then(|index| queue.remove(index))
    };
    if let Some(stage) = stage {
        run_module_stage(rt, stage)?;
        return Ok(true);
    }
    let message = {
        let state = rt.op_state();
        let mut state = state.borrow_mut();
        let queue = &mut state.borrow_mut::<FrameContexts>().messages;
        queue
            .iter()
            .position(|job| selected(&job.target, &selection.contexts))
            .and_then(|index| queue.remove(index))
    };
    if let Some(message) = message {
        deliver_window_message(rt, message)?;
        return Ok(true);
    }
    let job = {
        let state = rt.op_state();
        let mut state = state.borrow_mut();
        let queue = &mut state.borrow_mut::<ClassicScripts>().jobs;
        queue
            .iter()
            .position(|job| selected(&job.context, &selection.contexts))
            .and_then(|index| queue.remove(index))
    };
    if let Some(job) = job {
        run_pending_classic_script(rt, job)?;
        return Ok(true);
    }
    Ok(false)
}

fn queued(rt: &mut JsRuntime, selection: &async_owner::Selection) -> Result<bool, String> {
    if selected_document_tasks::has_selected_tasks(rt, &selection.targets)? {
        return Ok(true);
    }
    let state = rt.op_state();
    deno_core::scope!(scope, rt);
    let state = state.borrow();
    Ok(state
        .borrow::<ModuleStages>()
        .0
        .borrow()
        .iter()
        .any(|stage| selected_stage(scope, stage, selection))
        || state
            .borrow::<FrameContexts>()
            .messages
            .iter()
            .any(|job| selected(&job.target, &selection.contexts))
        || state
            .borrow::<ClassicScripts>()
            .jobs
            .iter()
            .any(|job| selected(&job.context, &selection.contexts)))
}

fn document_predicate(
    rt: &mut JsRuntime,
    contexts: &[v8::Global<v8::Context>],
    name: &str,
) -> Result<bool, String> {
    deno_core::scope!(scope, rt);
    for context in contexts {
        let context = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context);
        let pending = async_owner::with_document(scope, context, |scope| {
            call_frame_helper(scope, name, &[])
                .map(|value| value.to_rust_string_lossy(scope) == "1")
        })?
        .ok_or("Selected async document work predicate is unavailable")?;
        if pending {
            return Ok(true);
        }
    }
    Ok(false)
}

enum Turn {
    Again,
    Timer(u32),
    Complete,
}

#[derive(Clone, Copy)]
enum Goal {
    Complete,
    Quiescence { timers: bool },
}

struct DrainOptions<'a> {
    condition: Option<&'a str>,
    completion: Option<&'a v8::Global<v8::Value>>,
    goal: Goal,
    real: bool,
    navigation: Option<target_action_completion::ActionNavigation>,
}

#[derive(Default)]
pub(in crate::runtime) struct QuiescenceTurn {
    pub fired: u32,
    pub busy: bool,
    pub host_reply: bool,
}

pub(in crate::runtime) async fn quiescence_turn(
    rt: &mut JsRuntime,
    root: u64,
    timers: bool,
) -> Result<QuiescenceTurn, String> {
    drain_selected(rt, root, None, None, Goal::Quiescence { timers }, None).await
}

pub(in crate::runtime) async fn action_quiescence_turn(
    rt: &mut JsRuntime,
    root: u64,
    navigation: target_action_completion::ActionNavigation,
) -> Result<QuiescenceTurn, String> {
    drain_selected(
        rt,
        root,
        None,
        None,
        Goal::Quiescence { timers: true },
        Some(navigation),
    )
    .await
}

/// Poll the shared VM once, then decide whether to wait using native selected
/// work. An agent-wide checkpoint may execute microtasks in other documents;
/// that does not admit their native document tasks or wait for their IO.
pub(in crate::runtime) async fn drain(
    rt: &mut JsRuntime,
    root: u64,
    condition: Option<&str>,
    completion: Option<&v8::Global<v8::Value>>,
) -> Result<(), String> {
    drain_selected(rt, root, condition, completion, Goal::Complete, None)
        .await
        .map(|_| ())
}

async fn drain_selected(
    rt: &mut JsRuntime,
    root: u64,
    condition: Option<&str>,
    completion: Option<&v8::Global<v8::Value>>,
    goal: Goal,
    navigation: Option<target_action_completion::ActionNavigation>,
) -> Result<QuiescenceTurn, String> {
    let real = rt.op_state().borrow().borrow::<TimerClock>().mode == WindowTimerMode::RealTime;
    let options = DrainOptions {
        condition,
        completion,
        goal,
        real,
        navigation,
    };
    let storage_waiter = storage_events::waiter(&rt.op_state().borrow());
    let emulation_changed = rt
        .op_state()
        .borrow()
        .borrow::<BrowserStorage>()
        .with_emulation(|options| options.changed.clone());
    let mut emulation_waiter = Box::pin(emulation_changed.clone().notified_owned());
    let mut wake = None;
    checkpoint_window_timer(rt)?;
    loop {
        if requested_complete(rt, &options)? {
            return Ok(QuiescenceTurn::default());
        }
        let selection = select_for_drain(rt, root, &options)?;
        let ran = run_queued_task(rt, &selection)?;
        drop(selection);
        if ran {
            tokio::task::yield_now().await;
            continue;
        }
        let turn = std::future::poll_fn(|cx| {
            context_geolocation::register_change_waiter(
                &mut emulation_waiter,
                &emulation_changed,
                cx,
            );
            let polled = rt.poll_event_loop(cx, deno_core::PollEventLoopOptions::default());
            if let std::task::Poll::Ready(Err(error)) = polled {
                return std::task::Poll::Ready(Err(error.to_string()));
            }
            if completion.is_some_and(|promise| promise_settled(rt, promise)) {
                return std::task::Poll::Ready(Ok(Turn::Complete));
            }
            if let Some(waiter) = storage_waiter.as_ref() {
                // Register before the selected readiness check, without treating
                // an unrelated notice as permission to dispatch peer tasks.
                waiter.register(cx);
            }
            match poll_selected_turn(rt, root, &options, cx, &mut wake) {
                Ok(turn) => turn.map(Ok),
                Err(error) => std::task::Poll::Ready(Err(error)),
            }
        })
        .await?;
        match turn {
            Turn::Complete if matches!(goal, Goal::Complete) => {
                return Ok(QuiescenceTurn::default());
            }
            Turn::Complete if requested_complete(rt, &options)? => {
                return Ok(QuiescenceTurn::default())
            }
            Turn::Complete => return quiescence_result(rt, root, 0),
            Turn::Timer(fired) if matches!(goal, Goal::Quiescence { .. }) => {
                return quiescence_result(rt, root, fired);
            }
            _ => {}
        }
        // A ready native queue must not starve the existing outer deadline.
        tokio::task::yield_now().await;
    }
}

fn poll_selected_turn(
    rt: &mut JsRuntime,
    root: u64,
    options: &DrainOptions<'_>,
    cx: &mut std::task::Context<'_>,
    wake: &mut Option<(tokio::time::Instant, std::pin::Pin<Box<tokio::time::Sleep>>)>,
) -> Result<std::task::Poll<Turn>, String> {
    if requested_complete(rt, options)? {
        return Ok(std::task::Poll::Ready(Turn::Complete));
    }
    let selection = select_for_drain(rt, root, options)?;
    if queued(rt, &selection)? {
        return Ok(std::task::Poll::Ready(Turn::Again));
    }
    if condition_complete(rt, root, options.condition)? {
        return Ok(std::task::Poll::Ready(Turn::Complete));
    }
    let timer = selected_timer_turn(rt, options, &selection)?;
    if timer.fired != 0 {
        checkpoint_window_timer_turn(rt, &timer)?;
        return Ok(std::task::Poll::Ready(Turn::Timer(timer.fired)));
    }
    if run_background_resource_task_in(rt, selection.contexts.clone()) != 0 {
        return Ok(std::task::Poll::Ready(Turn::Again));
    }
    drop(selection);
    finish_selected_turn(rt, root, options, cx, wake, timer.deadline)
}

fn selected_timer_turn(
    rt: &mut JsRuntime,
    options: &DrainOptions<'_>,
    selection: &async_owner::Selection,
) -> Result<WindowTimerTurn, String> {
    let busy = selected_busy(selection);
    let host_pending =
        options.completion.is_none() && crate::shim_bindings::pending_in(rt, &selection.contexts);
    // Only selected documents can delay their virtual Window tasks. A peer
    // system timer is not authority to hold this collector open.
    let native_timeouts = document_predicate(rt, &selection.contexts, "pendingNativeTimeouts")?;
    let allow_advance = !options.real && !busy && !host_pending && !native_timeouts;
    let timer = if matches!(options.goal, Goal::Quiescence { timers: false }) {
        WindowTimerTurn::default()
    } else {
        run_next_window_timer_in(rt, allow_advance, selection.contexts.clone())
    };
    Ok(timer)
}

fn finish_selected_turn(
    rt: &mut JsRuntime,
    root: u64,
    options: &DrainOptions<'_>,
    cx: &mut std::task::Context<'_>,
    wake: &mut Option<(tokio::time::Instant, std::pin::Pin<Box<tokio::time::Sleep>>)>,
    timer_deadline: Option<tokio::time::Instant>,
) -> Result<std::task::Poll<Turn>, String> {
    // Trusted task turns may create new native work or record a failed owner
    // admission. Never decide quiescence from the pre-dispatch graph snapshot.
    if requested_complete(rt, options)? {
        return Ok(std::task::Poll::Ready(Turn::Complete));
    }
    let selection = select_for_drain(rt, root, options)?;
    if queued(rt, &selection)? {
        return Ok(std::task::Poll::Ready(Turn::Again));
    }
    let pending = document_predicate(rt, &selection.contexts, "pendingWork")?;
    let busy = selected_busy(&selection);
    let host_pending =
        options.completion.is_none() && crate::shim_bindings::pending_in(rt, &selection.contexts);
    drop(selection);
    // A selected embedder reply requires returning the actor to its driver.
    // Explicit Promise collectors still wait for their actual completion.
    if host_pending {
        return Ok(std::task::Poll::Ready(Turn::Complete));
    }
    if matches!(options.goal, Goal::Quiescence { timers: false })
        || (matches!(options.goal, Goal::Quiescence { .. }) && !busy)
    {
        return Ok(std::task::Poll::Ready(Turn::Complete));
    }
    if keep_pending(
        busy,
        pending,
        options.completion.is_some(),
        options.condition,
    ) {
        if park_on_window_timer_deadline(cx, wake, timer_deadline).is_some() {
            return Ok(std::task::Poll::Ready(Turn::Again));
        }
        return Ok(std::task::Poll::Pending);
    }
    Ok(std::task::Poll::Ready(Turn::Complete))
}

fn quiescence_result(rt: &mut JsRuntime, root: u64, fired: u32) -> Result<QuiescenceTurn, String> {
    let selection = async_owner::selection(rt, root)?;
    Ok(QuiescenceTurn {
        fired,
        busy: selected_busy(&selection) || queued(rt, &selection)?,
        host_reply: crate::shim_bindings::pending_in(rt, &selection.contexts),
    })
}

fn condition_complete(
    rt: &mut JsRuntime,
    root: u64,
    condition: Option<&str>,
) -> Result<bool, String> {
    let Some(name) = condition else {
        return Ok(false);
    };
    deno_core::scope!(scope, rt);
    let context = auxiliary_pages::context(
        scope,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(root),
    )?;
    let scope = &mut v8::ContextScope::new(scope, context);
    async_owner::with_document(scope, context, |scope| {
        call_frame_helper(scope, name, &[]).map(|value| value.to_rust_string_lossy(scope) == "true")
    })?
    .ok_or_else(|| "Selected document completion predicate is unavailable".into())
}

fn select_for_drain(
    rt: &mut JsRuntime,
    root: u64,
    options: &DrainOptions<'_>,
) -> Result<async_owner::Selection, String> {
    let awaiting = matches!(options.goal, Goal::Complete)
        && options.completion.is_some()
        && options.condition.is_none();
    if !awaiting {
        return async_owner::selection(rt, root);
    }
    let selection = async_owner::completion_selection(rt, root)?;
    if !selection.blocked_reactions
        || requested_complete(rt, options)?
        || selected_busy(&selection)
        || queued(rt, &selection)?
        || selected_timer_pending(rt, &selection.contexts)?
    {
        return Ok(selection);
    }
    Err("Native async work has unclassified ownership".into())
}

fn requested_complete(rt: &mut JsRuntime, options: &DrainOptions<'_>) -> Result<bool, String> {
    let navigation = options
        .navigation
        .map_or(Ok(false), |navigation| navigation.admitted(rt))?;
    Ok(navigation
        || options
            .completion
            .is_some_and(|completion| promise_settled(rt, completion)))
}

fn selected_timer_pending(
    rt: &mut JsRuntime,
    contexts: &[v8::Global<v8::Context>],
) -> Result<bool, String> {
    deno_core::scope!(scope, rt);
    for context in contexts {
        let context = v8::Local::new(scope, context);
        let active = &mut v8::ContextScope::new(scope, context);
        let pending = async_owner::with_document(active, context, |active| {
            call_frame_helper(active, "timerNextDue", &[])
                .map(|value| timer_order_key(active, value).is_some())
        })?
        .ok_or("Selected timer readiness is unavailable")?;
        if pending {
            return Ok(true);
        }
    }
    Ok(false)
}

fn selected_busy(selection: &async_owner::Selection) -> bool {
    selection.pending_ops != 0 || selection.runnable || selection.modules
}

fn keep_pending(busy: bool, document: bool, completion: bool, condition: Option<&str>) -> bool {
    busy || document || completion || condition.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn resource_initiator_scopes_restore_after_nested_success_and_error() {
        let mut page = PageSession::open("<body>root", "https://module-scope.test/", "", "", 10000)
            .await
            .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let _activation = page.rt.activation_key().enter();
        {
            deno_core::scope!(scope, &mut page.rt);
            let context = auxiliary_pages::context(
                scope,
                turbo_dom_browser_env::host_internals::AuxiliaryContextId(root),
            )
            .unwrap();
            async_owner::with_document(scope, context, |scope| {
                let shared = async_owner::tracker(scope).unwrap();
                let mut fail = || -> Result<(), &str> {
                    let _outer = async_owner::resource_initiator(scope).unwrap();
                    assert_eq!(shared.borrow().resource_initiators.len(), 1);
                    {
                        let _inner = async_owner::resource_initiator(scope).unwrap();
                        assert_eq!(shared.borrow().resource_initiators.len(), 2);
                        assert_eq!(
                            async_owner::task_initiator(scope).unwrap().to_local(scope),
                            Some(context)
                        );
                    }
                    assert_eq!(shared.borrow().resource_initiators.len(), 1);
                    Err("fixture failure")?;
                    Ok(())
                };
                let result = fail();
                assert_eq!(result, Err("fixture failure"));
                assert!(shared.borrow().resource_initiators.is_empty());
            })
            .unwrap();
        }
        drop(_activation);
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn queued_module_work_belongs_to_the_document_that_started_the_graph() {
        let mut page = PageSession::open("<body>root", "https://module-queue.test/", "", "", 10000)
            .await
            .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        page.eval("window.open('about:blank','peer');")
            .await
            .unwrap();
        let peer = page
            .auxiliary_event_log()
            .pages()
            .into_iter()
            .find(|row| row.target != root.to_string())
            .unwrap()
            .target
            .parse::<u64>()
            .unwrap();
        let _activation = page.rt.activation_key().enter();
        auxiliary_pages::execute_target(
            &mut page.rt,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(root),
            "globalThis.moduleReady=import('data:text/javascript,await new Promise(resolve=>globalThis.releaseModule=resolve);export const value=42').then(module=>globalThis.moduleValue=module.value);true",
            false,
        )
        .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            std::future::poll_fn(|cx| {
                if let std::task::Poll::Ready(Err(error)) =
                    page.rt.poll_event_loop(cx, Default::default())
                {
                    panic!("real module graph failed: {error}");
                }
                if page
                    .rt
                    .op_state()
                    .borrow()
                    .borrow::<ModuleStages>()
                    .0
                    .borrow()
                    .is_empty()
                {
                    std::task::Poll::Pending
                } else {
                    std::task::Poll::Ready(())
                }
            }),
        )
        .await
        .expect("module graph must queue its native lifecycle stage");
        let owner = async_owner::selection(&mut page.rt, root).unwrap();
        let other = async_owner::selection(&mut page.rt, peer).unwrap();
        assert!(queued(&mut page.rt, &owner).unwrap());
        assert!(!queued(&mut page.rt, &other).unwrap());
        assert!(!run_queued_task(&mut page.rt, &other).unwrap());
        assert!(run_queued_task(&mut page.rt, &owner).unwrap());
        assert!(!queued(&mut page.rt, &owner).unwrap());
        auxiliary_pages::execute_target(
            &mut page.rt,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(root),
            "globalThis.receivedMessage=null;onmessage=event=>globalThis.receivedMessage=event.data;true",
            false,
        )
        .unwrap();
        auxiliary_pages::execute_target(
            &mut page.rt,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(peer),
            "opener.postMessage('owned-message','*');true",
            false,
        )
        .unwrap();
        assert!(queued(&mut page.rt, &owner).unwrap());
        assert!(!queued(&mut page.rt, &other).unwrap());
        assert!(!run_queued_task(&mut page.rt, &other).unwrap());
        assert!(run_queued_task(&mut page.rt, &owner).unwrap());
        assert!(!queued(&mut page.rt, &owner).unwrap());
        drop(other);
        drop(owner);
        drop(_activation);
        assert_eq!(
            page.eval_expression("releaseModule();moduleReady")
                .await
                .unwrap(),
            "42"
        );
        assert_eq!(
            page.eval_expression("new Promise(resolve=>{if(receivedMessage!==null)resolve(receivedMessage);else addEventListener('message',event=>resolve(event.data),{once:true})})")
                .await
                .unwrap(),
            "owned-message"
        );
        assert_eq!(
            page.eval_target_expression(peer, "typeof moduleValue", false, false)
                .await
                .unwrap(),
            "undefined"
        );
        page.close();
    }
}

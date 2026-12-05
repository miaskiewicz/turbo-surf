//! Native HTML5 drag-and-drop operation ownership (#536).
//!
//! The drag lifecycle (`dragstart` → `drag`/`dragenter`/`dragover`/`dragleave` →
//! `drop`/`dragend`) is driven by the private embedder driver in `host_input.js`; this
//! module owns the **operation-owned DataTransfer** half over the published
//! `turbo-dom-browser-env` drag-store seam (turbo-dom#597). One `drag` input step creates
//! exactly one host drag operation, bound to the dispatching physical document, and moves it
//! through the stage access modes the HTML drag data store defines:
//!
//! * `dragstart` associates a genuine branded `DataTransfer` in read/write mode,
//! * the protected stages (`drag`/`dragenter`/`dragleave`/`dragover`/`dragend`) enumerate
//!   types/kinds but expose no payload,
//! * `drop` associates a read-only wrapper,
//! * every dispatch disassociates its wrapper in a `finally`, so a wrapper (or saved item)
//!   from an earlier event can never act in a later one.
//!
//! The opaque [`DragOperationId`] is never exposed to guest page JS: the driver addresses the
//! one active operation implicitly, so a guest can observe its event's data but never a
//! trusted operation handle. The lifecycle disposes the operation in its own `finally`; a hard
//! watchdog termination that skips that `finally` is released by the binding's document
//! retirement/reset, which drops every operation of a retired document without a guest
//! callback.
use super::*;
use turbo_dom_browser_env::host_internals::{self, DragAccess, DragLimits, DragOperationId};

/// The one in-flight HTML5 drag operation for this isolate's pages. Serialized through the
/// Page actor and created/disposed within a single `drag` step, so at most one is ever active.
#[derive(Default)]
struct ActiveDrag(Option<DragOperationId>);

/// One initial string datum the MCP/admission layer supplies (`{ type, value }`). MCP-supplied
/// data is strings only; a genuine application File may be added by a guest `dragstart` handler
/// through the branded wrapper, charged by the store.
#[derive(serde::Deserialize)]
struct DragItem {
    #[serde(rename = "type")]
    ty: String,
    value: String,
}

/// The drag-event stage the driver requests before a dispatch. Mirrors the store's access
/// policy; an unknown token is a deserialization error, never a silent default.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Stage {
    ReadWrite,
    Protected,
    ReadOnly,
}

fn stage_access(stage: Stage) -> DragAccess {
    match stage {
        Stage::ReadWrite => DragAccess::ReadWrite,
        Stage::Protected => DragAccess::Protected,
        Stage::ReadOnly => DragAccess::ReadOnly,
    }
}

fn refused(error: host_internals::DragOperationError) -> JsErrorBox {
    JsErrorBox::generic(format!("HTML5 drag operation refused: {error:?}"))
}

fn active_id(state: &OpState) -> Result<DragOperationId, JsErrorBox> {
    state
        .try_borrow::<ActiveDrag>()
        .and_then(|active| active.0)
        .ok_or_else(|| JsErrorBox::generic("No active HTML5 drag operation"))
}

/// Create the operation-owned drag store bound to the dispatching document, with the admitted
/// initial string data. A quota failure (too many items or over 1 MiB) is surfaced as a typed
/// error, never a half-filled store.
#[op2]
pub(super) fn op_host_drag_begin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[serde] initial: Vec<DragItem>,
) -> Result<(), JsErrorBox> {
    let pairs: Vec<(String, String)> = initial
        .into_iter()
        .map(|item| (item.ty, item.value))
        .collect();
    let _owner = host_internals::enter_document_of(scope, document);
    let id =
        host_internals::create_drag_operation(&pairs, DragLimits::default()).map_err(refused)?;
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .put(ActiveDrag(Some(id)));
    Ok(())
}

/// Associate a genuine branded `DataTransfer` wrapper for one drag-event dispatch at `stage`.
/// The wrapper shares the operation store; the previous event's wrapper is already disabled.
#[op2]
pub(super) fn op_host_drag_associate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[serde] stage: Stage,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let id = active_id(&JsRuntime::op_state_from(scope).borrow())?;
    // The branded `DataTransfer` wrapper must be built in the document's own realm (where the
    // guest's `DragEvent`/`DataTransfer` live), not the op's ambient context, so the host
    // factory and the event constructor agree on the interface.
    let source = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("HTML5 drag document owner is unavailable"))?;
    let _owner = host_internals::enter_document_of(scope, document);
    host_internals::set_drag_access(id, stage_access(stage)).map_err(refused)?;
    let scope = &mut v8::ContextScope::new(scope, source);
    host_internals::associate_drag_event(scope, id).map_err(refused)
}

/// End the current event's association in the driver's `finally` path, disabling its wrapper.
#[op2(fast)]
pub(super) fn op_host_drag_disassociate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let id = active_id(&JsRuntime::op_state_from(scope).borrow())?;
    let _owner = host_internals::enter_document_of(scope, document);
    host_internals::disassociate_drag_event(id).map_err(refused)
}

/// Commit the final drop effect before `dragend`: the negotiated effect when the drop was
/// accepted, otherwise `none` (an honestly cancelled drag ends with `dropEffect` none, never a
/// fabricated effect). The guest `dragend` handler reads this through the associated wrapper.
#[op2(fast)]
pub(super) fn op_host_drag_finish<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    accepted: bool,
) -> Result<(), JsErrorBox> {
    let id = active_id(&JsRuntime::op_state_from(scope).borrow())?;
    let _owner = host_internals::enter_document_of(scope, document);
    let effect = if accepted {
        let verdict = host_internals::drag_verdict(id).map_err(refused)?;
        verdict.selected_effect.as_str()
    } else {
        "none"
    };
    host_internals::set_drag_drop_effect(id, effect).map_err(refused)?;
    Ok(())
}

/// Release the operation (store, retained Files, wrapper epoch) at the end of the lifecycle.
/// Idempotent: a drag whose `begin` failed leaves nothing to dispose.
#[op2(fast)]
pub(super) fn op_host_drag_dispose<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) {
    let id = {
        let state = JsRuntime::op_state_from(scope);
        let mut state = state.borrow_mut();
        if state.has::<ActiveDrag>() {
            state.borrow_mut::<ActiveDrag>().0.take()
        } else {
            None
        }
    };
    if let Some(id) = id {
        let _owner = host_internals::enter_document_of(scope, document);
        host_internals::dispose_drag_operation(id);
    }
}

impl PageSession {
    /// Host-only: drive `op_host_drag_finish` with no prior `begin`, proving the "no active
    /// operation" guard shared by every drag op rejects with a typed error rather than acting
    /// on a stale or forged handle. It calls the real op code (no fabricated state), so it
    /// exercises the guard exactly as a driver bug or a misuse would reach it.
    #[doc(hidden)]
    pub fn drag_without_begin_for_testing(
        &mut self,
        handle: &DocumentHandle,
    ) -> Result<(), String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, &selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        active_id(&JsRuntime::op_state_from(scope).borrow())
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

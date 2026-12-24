//! One host-recognized tap; the producer owns contact and trusted event state.
use super::*;
use crate::browser_env::{TouchError, TouchPolicy};
use std::cell::Cell;
use turbo_dom_browser_env::host_internals as host;
use turbo_dom_parser::rtdom::tree::{Handle, Tree};

struct Policy {
    backdrop: Cell<bool>,
    initial_backdrop: Cell<Option<Handle>>,
}

fn check(scope: &mut v8::PinScope) -> Result<(), TouchError> {
    let state = JsRuntime::op_state_from(scope);
    let result = input_runs::check_host_input(&mut state.borrow_mut());
    result.map_err(|_| TouchError::Interrupted)
}

// The producer callback permits independently scoped input handles.
fn activate(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) {
    let document = v8::Local::new(scope, document);
    user_activation::activate_host_document(scope, document);
}

fn document_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    let _document = host::enter_document_of(scope, document);
    let handle = host::handle_of(scope, document)
        .ok_or_else(|| JsErrorBox::generic("Native touch document owner unavailable"))?;
    if host::with_tree(Tree::root) != Some(handle) {
        return Err(JsErrorBox::generic(
            "Native touch receiver is not its physical document root",
        ));
    }
    if !host::is_browsing_context() {
        return Err(JsErrorBox::generic(
            "Native touch document is retired or inert",
        ));
    }
    let creation = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Native touch document creation context unavailable"))?;
    if host::current_document_context(scope) != Some(creation) {
        return Err(JsErrorBox::generic(
            "Native touch installed and creation contexts differ",
        ));
    }
    Ok(creation)
}

impl Policy {
    fn hit<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        document: v8::Local<'s, v8::Object>,
        client: [f64; 2],
    ) -> Result<Option<v8::Local<'s, v8::Object>>, TouchError> {
        check(scope)?;
        let candidates = crate::live_layout_backend::touch_hit_candidates(scope, document, client)
            .map_err(|_| TouchError::Unavailable)?;
        self.choose(scope, document, candidates)
    }

    fn choose<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        document: v8::Local<'s, v8::Object>,
        candidates: v8::Local<'s, v8::Array>,
    ) -> Result<Option<v8::Local<'s, v8::Object>>, TouchError> {
        let _document = host::enter_document_of(scope, document);
        let membership =
            host::top_layer_membership(scope, document, 1024).ok_or(TouchError::Unavailable)?;
        if membership.truncated {
            return Err(TouchError::Capacity);
        }
        let modal_nodes = membership.modal_dialogs;
        for index in 0..candidates.length() {
            let value = candidates
                .get_index(scope, index)
                .ok_or(TouchError::Interrupted)?;
            let target =
                v8::Local::<v8::Object>::try_from(value).map_err(|_| TouchError::InvalidTarget)?;
            if let Some(target) = self.candidate(scope, target, &modal_nodes)? {
                return Ok(Some(target));
            }
        }
        Ok(None)
    }

    fn candidate<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        target: v8::Local<'s, v8::Object>,
        modal_nodes: &[Handle],
    ) -> Result<Option<v8::Local<'s, v8::Object>>, TouchError> {
        let handle = host::handle_of(scope, target).ok_or(TouchError::InvalidTarget)?;
        let eligible = host::with_tree(|tree| eligibility(tree, handle, modal_nodes))
            .ok_or(TouchError::Unavailable)?;
        match eligible {
            None => Ok(None),
            Some(true) => Err(TouchError::InvalidTarget),
            Some(false) => self.backdrop_target(scope, target, handle),
        }
    }

    fn backdrop_target<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        target: v8::Local<'s, v8::Object>,
        handle: Handle,
    ) -> Result<Option<v8::Local<'s, v8::Object>>, TouchError> {
        let backdrop = crate::browser_env::modal_backdrop(scope, target);
        if let Some(dialog) = backdrop {
            let dialog_handle = host::handle_of(scope, dialog).ok_or(TouchError::InvalidTarget)?;
            let inert_backdrop = host::with_tree(|tree| tree.has_attribute(dialog_handle, "inert"))
                .ok_or(TouchError::Unavailable)?;
            if inert_backdrop {
                // An inert modal blocks its backdrop too; only HTML remains hit.
                let root = host::with_tree(|tree| tree.local_name(handle) == Some("html"))
                    .ok_or(TouchError::Unavailable)?;
                self.backdrop.set(false);
                return Ok(root.then_some(target));
            }
        }
        self.backdrop.set(backdrop.is_some());
        Ok(Some(backdrop.unwrap_or(target)))
    }
}

// None means inert; true means an unsupported initial shadow hit.
fn eligibility(tree: &Tree, handle: Handle, modal_nodes: &[Handle]) -> Option<bool> {
    let mut node = Some(handle);
    let mut shadow = false;
    while let Some(current) = node {
        if tree.has_attribute(current, "inert") {
            return None;
        }
        shadow |= tree.shadow_root(current).is_some();
        // A modal escapes inherited inertness, not its own inert attribute.
        if modal_nodes.contains(&current) {
            break;
        }
        node = tree.parent(current);
    }
    Some(shadow)
}

impl TouchPolicy for Policy {
    fn compatibility_hit<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        document: v8::Local<'s, v8::Object>,
        _original_hit: v8::Local<'s, v8::Object>,
        client: [f64; 2],
    ) -> Result<Option<v8::Local<'s, v8::Object>>, TouchError> {
        if let Some(dialog) = self.initial_backdrop.get() {
            let _document = host::enter_document_of(scope, document);
            let open =
                host::with_tree(|tree| tree.is_live(dialog) && tree.has_attribute(dialog, "open"));
            // Match the native mouse policy: a dismissed backdrop cannot click behind it.
            if open != Some(true) {
                return Ok(None);
            }
        }
        self.hit(scope, document, client)
    }

    fn pointer_default<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        _document: v8::Local<'s, v8::Object>,
        _hit: v8::Local<'s, v8::Object>,
        _client: [f64; 2],
        event: v8::Local<'s, v8::Object>,
    ) -> Result<(), TouchError> {
        check(scope)?;
        crate::browser_env::light_dismiss(scope, event, self.backdrop.get());
        check(scope)
    }
}

#[op2(reentrant)]
pub(super) fn op_host_touch_hit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = document_context(scope, document)?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let policy = Policy {
        backdrop: Cell::new(false),
        initial_backdrop: Cell::new(None),
    };
    policy
        .hit(scope, document, [x, y])
        .map(|target| target.map_or_else(|| v8::null(scope).into(), Into::into))
        .map_err(|error| {
            JsErrorBox::generic(format!(
                "Native touch hit unsupported (including initial shadow targets): {error:?}"
            ))
        })
}

struct TouchFocus(v8::Global<v8::Function>);

fn focus(scope: &mut v8::PinScope, target: v8::Local<v8::Object>) {
    let context = scope.get_current_context();
    if let Some(hook) = context.get_slot::<TouchFocus>() {
        let callback = v8::Local::new(scope, &hook.0);
        let receiver = v8::undefined(scope);
        let _ = callback.call(scope, receiver.into(), &[target.into()]);
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Coordinates {
    client: [f64; 2],
    screen: [f64; 2],
}

#[op2(reentrant)]
pub(super) fn op_host_touch<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[serde] coordinates: Coordinates,
    focus_hook: v8::Local<'s, v8::Function>,
) -> Result<(), JsErrorBox> {
    let state = JsRuntime::op_state_from(scope);
    input_runs::check_host_input(&mut state.borrow_mut())?;
    let context = document_context(scope, document)?;
    let scope = &mut v8::ContextScope::new(scope, context);
    if context.get_slot::<TouchFocus>().is_some() {
        return Err(JsErrorBox::generic("Native touch is busy"));
    }
    let _document = host::enter_document_of(scope, document);
    let policy = Policy {
        backdrop: Cell::new(false),
        initial_backdrop: Cell::new(None),
    };
    let hit = policy
        .hit(scope, document, coordinates.client)
        .map_err(|error| JsErrorBox::generic(format!("Native touch hit unavailable: {error:?}")))?
        .ok_or_else(|| JsErrorBox::generic("Native touch requires an element under the point"))?;
    let target = host::handle_of(scope, hit)
        .ok_or_else(|| JsErrorBox::type_error("Native touch target unavailable"))?;
    if policy.backdrop.get() {
        policy.initial_backdrop.set(Some(target));
    }
    let internal = host::with_tree(|tree| match tree.local_name(target) {
        Some("textarea") => true,
        Some("input") => !matches!(
            tree.get_attribute(target, "type")
                .unwrap_or("text")
                .to_ascii_lowercase()
                .as_str(),
            "button"
                | "checkbox"
                | "color"
                | "date"
                | "datetime-local"
                | "file"
                | "hidden"
                | "image"
                | "month"
                | "radio"
                | "range"
                | "reset"
                | "submit"
                | "time"
                | "week"
        ),
        _ => false,
    })
    .ok_or_else(|| JsErrorBox::generic("Native touch document unavailable"))?;
    let page = crate::live_layout_backend::touch_page_coordinates(context, coordinates.client);
    let mut point = crate::browser_env::TouchPoint {
        identifier: 1,
        hit,
        internal_hit: internal,
        client: coordinates.client,
        page,
        screen: coordinates.screen,
        radius: [1.0, 1.0],
        force: 1.0,
        tap_count: 1,
    };
    context.set_slot(Rc::new(TouchFocus(v8::Global::new(scope, focus_hook))));
    let mut phase = "start";
    let result = crate::browser_env::host_touch_with_policy(
        scope,
        document,
        crate::browser_env::TouchPhase::Start,
        &[point],
        activate,
        focus,
        &policy,
    )
    .and_then(|_| {
        if input_runs::check_host_input(&mut state.borrow_mut()).is_err() {
            phase = "cancel";
            // Cancel actual host interruption; do not retain a pressed contact.
            let _ = crate::browser_env::host_touch_with_policy(
                scope,
                document,
                crate::browser_env::TouchPhase::Cancel,
                &[point],
                activate,
                focus,
                &policy,
            );
            return Err(crate::browser_env::TouchError::Interrupted);
        }
        point.force = 0.0;
        phase = "end";
        crate::browser_env::host_touch_with_policy(
            scope,
            document,
            crate::browser_env::TouchPhase::End,
            &[point],
            activate,
            focus,
            &policy,
        )
    });
    context.remove_slot::<TouchFocus>();
    result.map(|_| ()).map_err(|error| {
        JsErrorBox::generic(format!(
            "Native touch {phase} interrupted or unsupported: {error:?}"
        ))
    })
}

/// Apply the same native target policy without starting or dispatching input.
pub(crate) fn layer_hit_target_from_candidates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    candidates: v8::Local<'s, v8::Array>,
) -> Result<Option<v8::Local<'s, v8::Object>>, String> {
    let context = document_context(scope, document).map_err(|error| error.to_string())?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let membership = host::top_layer_membership(scope, document, 1024)
        .ok_or("Native top-layer membership is unavailable")?;
    layer_membership_hit_policy(&membership)?;
    let policy = Policy {
        backdrop: Cell::new(false),
        initial_backdrop: Cell::new(None),
    };
    policy
        .choose(scope, document, candidates)
        .map_err(|error| format!("Native trusted read-only hit unavailable: {error:?}"))
}

fn layer_membership_hit_policy(membership: &host::NativeTopLayerMembership) -> Result<(), String> {
    if membership.truncated {
        return Err("Native top-layer membership exceeds its bound".into());
    }
    if !membership.paint_order_available
        && (!membership.popovers.is_empty() || !membership.fullscreen.is_empty())
    {
        return Err(
            "Native popover/fullscreen paint order is unavailable; point target is not certified"
                .into(),
        );
    }
    Ok(())
}
#[cfg(test)]
#[path = "layer_touch_policy_tests.rs"]
mod layer_policy_tests;

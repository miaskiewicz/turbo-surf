//! One host-recognized tap; the producer owns contact and trusted event state.
use super::*;
use turbo_dom_browser_env::host_internals as host;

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
    hit: v8::Local<'s, v8::Object>,
    #[serde] coordinates: Coordinates,
    focus_hook: v8::Local<'s, v8::Function>,
) -> Result<(), JsErrorBox> {
    let state = JsRuntime::op_state_from(scope);
    input_runs::check_host_input(&mut state.borrow_mut())?;
    let context = scope.get_current_context();
    if context.get_slot::<TouchFocus>().is_some() {
        return Err(JsErrorBox::generic("Native touch is busy"));
    }
    let _document = host::enter_document_of(scope, document);
    let target = host::handle_of(scope, hit)
        .ok_or_else(|| JsErrorBox::type_error("Native touch target unavailable"))?;
    let internal = host::with_tree(|tree| {
        let mut node = Some(target);
        while let Some(current) = node {
            if tree.has_attribute(current, "inert") || tree.shadow_root(current).is_some() {
                return None;
            }
            node = tree.parent(current);
        }
        Some(match tree.local_name(target) {
            Some("textarea") => true,
            Some("input") => matches!(
                tree.get_attribute(target, "type").unwrap_or("text"),
                "text" | "search" | "password" | "email" | "url" | "tel" | "number"
            ),
            _ => false,
        })
    })
    .flatten()
    .ok_or_else(|| {
        JsErrorBox::generic("Native touch initial shadow or inert target is unsupported")
    })?;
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
    let result = crate::browser_env::host_touch(
        scope,
        document,
        crate::browser_env::TouchPhase::Start,
        &[point],
        user_activation::activate_host_document,
        focus,
    )
    .and_then(|_| {
        if input_runs::check_host_input(&mut state.borrow_mut()).is_err() {
            // Cancel actual host interruption; do not retain a pressed contact.
            let _ = crate::browser_env::host_touch(
                scope,
                document,
                crate::browser_env::TouchPhase::Cancel,
                &[point],
                user_activation::activate_host_document,
                focus,
            );
            return Err(crate::browser_env::TouchError::Interrupted);
        }
        point.force = 0.0;
        crate::browser_env::host_touch(
            scope,
            document,
            crate::browser_env::TouchPhase::End,
            &[point],
            user_activation::activate_host_document,
            focus,
        )
    });
    context.remove_slot::<TouchFocus>();
    result.map(|_| ()).map_err(|error| {
        JsErrorBox::generic(format!(
            "Native touch interrupted or unsupported: {error:?}"
        ))
    })
}

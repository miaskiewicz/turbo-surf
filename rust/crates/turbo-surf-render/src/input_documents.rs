//! Host document references carry no guest-visible capabilities or rooted V8 handles.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
struct Token(u64);

#[derive(Clone, Debug)]
pub struct DocumentHandle {
    token: u64,
    page: u64,
    generation: u64,
    main: bool,
    parent: Option<u64>,
    request_context: u32,
    url: Option<String>,
    origin: Option<String>,
    host_box: Option<[f64; 4]>,
    embedding_source: Option<String>,
}
impl DocumentHandle {
    pub fn token(&self) -> u64 {
        self.token
    }
    /// The frame document's current URL (the native Location seed), when known.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
    /// The frame's tuple origin from its security token; `None` for an opaque origin.
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }
    /// The frame's host rect in its parent document, `[x, y, width, height]` in CSS
    /// px; `None` for the main frame or a host element with no admitted layout box.
    pub fn host_box(&self) -> Option<[f64; 4]> {
        self.host_box
    }
    /// Native source ID of the actual embedding node in its parent document.
    pub fn embedding_source_id(&self) -> Option<&str> {
        self.embedding_source.as_deref()
    }
    pub fn page_id(&self) -> u64 {
        self.page
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn request_context_id(&self) -> u32 {
        self.request_context
    }
    pub fn parent_token(&self) -> Option<u64> {
        self.parent
    }
    pub fn is_main_frame(&self) -> bool {
        self.main
    }
}

pub(super) fn describe<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    page: u64,
) -> Result<DocumentHandle, String> {
    describe_with_geometry(scope, context, page, true, 0)
}

fn describe_with_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    page: u64,
    include_host_box: bool,
    depth: usize,
) -> Result<DocumentHandle, String> {
    if !include_host_box && depth > 64 {
        return Err("Layer frame ancestry exceeds metadata budget".into());
    }
    let document = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope))
        .ok_or("Document is unavailable")?;
    let generation = native_history::physical_document_identity(scope, context, document)
        .map_err(|error| error.to_string())?;
    let token = match context.get_slot::<Token>() {
        Some(token) => token.0,
        None => {
            let token = NEXT_TOKEN
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    value.checked_add(1)
                })
                .map_err(|_| "Document token space exhausted")?;
            context.set_slot(Rc::new(Token(token)));
            token
        }
    };
    let parent = context
        .get_slot::<FrameParent>()
        .and_then(|parent| parent.0.to_local(scope))
        .map(|parent| {
            describe_with_geometry(scope, parent, page, include_host_box, depth + 1)
                .map(|handle| handle.token)
        })
        .transpose()?;
    // Cross-origin DOM stays unreadable; this is only the frame's own metadata,
    // taken from host-set state (the Location seed, the security token, and the
    // host element's admitted layout box in its parent document).
    let url = window_proxy::location_url(context);
    let origin = match window_origin(scope, context) {
        origin if origin == "null" => None,
        origin => Some(origin),
    };
    let embedding_source = context
        .get_slot::<FrameHost>()
        .and_then(|host| host.0.to_local(scope))
        .map(|host| crate::remote_handles::native_source_id(scope, host))
        .transpose()?;
    let host_box = if include_host_box {
        context
            .get_slot::<FrameHost>()
            .and_then(|host| host.0.to_local(scope))
            .and_then(|host| crate::live_layout_backend::element_border_box(scope, host))
            .map(|bounds| bounds.map(f64::from))
    } else {
        None
    };
    Ok(DocumentHandle {
        token,
        page,
        generation,
        main: context.get_slot::<FrameParent>().is_none(),
        parent,
        request_context: context
            .get_slot::<CspHandle>()
            .map_or(0, |handle| handle.id),
        url,
        origin,
        host_box,
        embedding_source,
    })
}

pub(super) fn resolve(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
) -> Result<v8::Global<v8::Context>, String> {
    resolve_with_geometry(rt, handle, true)
}

/// A physical-owner check that never measures an embedding node.
pub(super) fn resolve_layer(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
) -> Result<v8::Global<v8::Context>, String> {
    resolve_with_geometry(rt, handle, false)
}

fn resolve_with_geometry(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
    include_host_box: bool,
) -> Result<v8::Global<v8::Context>, String> {
    if !include_host_box {
        snapshot_context_count(rt)?;
    }
    deno_core::scope!(scope, rt);
    let owner = auxiliary_pages::context(
        scope,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(handle.page),
    )?;
    let mut contexts = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    contexts.push(v8::Global::new(scope, owner));
    for stored in contexts {
        let context = v8::Local::new(scope, &stored);
        if context
            .get_slot::<Token>()
            .is_none_or(|token| token.0 != handle.token)
        {
            continue;
        }
        // Defensive mismatch: issued tokens never change Page owner.
        // Parents stay fixed; full retirement prunes the frame registry.
        // Outcome proof: docs/coverage/input-document-guards.md.
        if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) != Some(handle.page) {
            break;
        }
        let current = describe_with_geometry(scope, context, handle.page, include_host_box, 0)?;
        // Defensive mismatch: a token's installed Document never changes.
        // First stock install precedes issuance; later installs rotate realms.
        // document.open keeps the Document. See the same outcome proof.
        if current.generation == handle.generation {
            return Ok(stored);
        }
        break;
    }
    Err("Document handle is stale, detached, or belongs to another session".into())
}

pub(super) fn list(rt: &mut JsRuntime, target: u64) -> Result<Vec<DocumentHandle>, String> {
    deno_core::scope!(scope, rt);
    let owner = auxiliary_pages::context(
        scope,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
    )?;
    let mut result = vec![describe(scope, owner, target)?];
    let contexts = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    for stored in contexts {
        let context = v8::Local::new(scope, stored);
        if context.get_slot::<FrameRetired>().is_some() {
            continue;
        }
        if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) == Some(target) {
            result.push(describe(scope, context, target)?);
        }
    }
    Ok(result)
}

/// Snapshot metadata never clones an unbounded frame registry.
pub(super) fn snapshot_capacity(contexts: usize) -> Result<(), String> {
    if contexts >= 1024 {
        return Err("Frame snapshot metadata exceeds its frame budget".into());
    }
    Ok(())
}
pub(super) fn snapshot_context_count(rt: &JsRuntime) -> Result<usize, String> {
    let count = rt
        .op_state()
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .len();
    snapshot_capacity(count)?;
    Ok(count)
}
pub(super) fn snapshot_documents(
    rt: &mut JsRuntime,
    target: u64,
    check: &mut impl FnMut(&mut JsRuntime) -> Result<(), String>,
) -> Result<Vec<DocumentHandle>, String> {
    snapshot_documents_with_geometry(rt, target, check, true)
}

/// Bounded physical frame metadata, without lazy geometry or parent layout.
pub(super) fn snapshot_layer_documents(
    rt: &mut JsRuntime,
    target: u64,
    check: &mut impl FnMut(&mut JsRuntime) -> Result<(), String>,
) -> Result<Vec<DocumentHandle>, String> {
    snapshot_documents_with_geometry(rt, target, check, false)
}

fn snapshot_documents_with_geometry(
    rt: &mut JsRuntime,
    target: u64,
    check: &mut impl FnMut(&mut JsRuntime) -> Result<(), String>,
    include_host_box: bool,
) -> Result<Vec<DocumentHandle>, String> {
    check(rt)?;
    let count = snapshot_context_count(rt)?;
    let root = {
        deno_core::scope!(scope, rt);
        let owner = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        )?;
        describe_with_geometry(scope, owner, target, include_host_box, 0)?
    };
    let mut result = vec![root];
    for index in 0..count {
        check(rt)?;
        let stored = rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .get(index)
            .cloned()
            .ok_or("Frame registry changed during snapshot metadata")?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, stored);
        if context.get_slot::<FrameRetired>().is_none()
            && auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) == Some(target)
        {
            result.push(describe_with_geometry(
                scope,
                context,
                target,
                include_host_box,
                0,
            )?);
        }
    }
    check(rt)?;
    if snapshot_context_count(rt)? != count {
        return Err("Frame registry changed during snapshot metadata".into());
    }
    Ok(result)
}

impl PageSession {
    /// List actual live document owners, without URL matching or copied frame content.
    pub fn documents(&mut self, target: u64) -> Result<Vec<DocumentHandle>, String> {
        let _activation = self.rt.activation_key().enter();
        list(&mut self.rt, target)
    }

    /// Deliver input only to the physical document named by a host-issued reference,
    /// following any navigation it admits to commit (the default driver contract the
    /// Rust engine, MCP and HTML5 drag share).
    pub async fn input_in_document(
        &mut self,
        handle: &DocumentHandle,
        steps: &serde_json::Value,
    ) -> Result<(), String> {
        self.deliver_in_document(handle, steps, true).await
    }

    /// Dispatch-only native input (#576): return once the trusted events are dispatched
    /// and leave any admitted navigation for the background actor loop to drain, instead
    /// of awaiting its commit. This restores Playwright's non-waiting `page.mouse` timing;
    /// wait-for-navigation stays the caller's explicit step.
    pub async fn input_in_document_no_follow(
        &mut self,
        handle: &DocumentHandle,
        steps: &serde_json::Value,
    ) -> Result<(), String> {
        self.deliver_in_document(handle, steps, false).await
    }

    async fn deliver_in_document(
        &mut self,
        handle: &DocumentHandle,
        steps: &serde_json::Value,
        follow_navigation: bool,
    ) -> Result<(), String> {
        let key = self.rt.activation_key();
        key.during(async {
            let selected = resolve(&mut self.rt, handle)?;
            // The follow path pins the owner's pre-dispatch navigation revision so it
            // finishes exactly the signal this action admits. The no-follow path skips
            // that capture and completion; the actor loop drains whatever it admits.
            let baseline = if follow_navigation {
                let snapshot = self
                    .rt
                    .op_state()
                    .borrow()
                    .borrow::<NetworkLog>()
                    .target_network_state(&handle.page.to_string());
                Some(
                    snapshot["navigationRevision"]
                        .as_str()
                        .ok_or("Native navigation baseline is unavailable")?
                        .to_owned(),
                )
            } else {
                None
            };
            self.input_selected(steps, selected).await?;
            if let Some(baseline) = baseline {
                if let auxiliary_navigation::ActionCompletion::NavigationFailed(error) = self
                    .finish_target_action_since(handle.page, &baseline)
                    .await?
                {
                    return Err(error);
                }
            }
            self.publish_auxiliary_state();
            Ok(())
        })
        .await
    }
}

struct PointerDevice(v8::Weak<v8::Object>);

#[op2]
pub(super) fn op_host_pointer_device<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let source = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer document owner is unavailable"))?;
    let owner = auxiliary_pages::top_level_identity(scope, source)
        .ok_or_else(|| JsErrorBox::generic("Pointer Page owner is unavailable"))?;
    let cursor = auxiliary_pages::input_cursor(&JsRuntime::op_state_from(scope).borrow(), owner.0);
    let owner = auxiliary_pages::context(scope, owner).map_err(JsErrorBox::generic)?;
    if let Some(device) = owner
        .get_slot::<PointerDevice>()
        .and_then(|device| device.0.to_local(scope))
    {
        return Ok(device);
    }
    let scope = &mut v8::ContextScope::new(scope, owner);
    let device = v8::Object::new(scope);
    let null = v8::null(scope);
    device.set_prototype(scope, null.into());
    if let Some([x, y]) = cursor {
        let x = v8::Number::new(scope, x);
        let y = v8::Number::new(scope, y);
        let seed = v8::Array::new_with_elements(scope, &[x.into(), y.into()]);
        let key = v8::String::new(scope, "seed").unwrap();
        device.set(scope, key.into(), seed.into());
    }

    let retained = crate::context_ownership::object(scope, device)
        .ok_or_else(|| JsErrorBox::generic("Pointer Page owner is unavailable"))?;
    owner.set_slot(Rc::new(PointerDevice(retained)));
    Ok(device)
}

impl PageSession {
    /// Set the Page's starting cursor without dispatching synthetic motion events.
    pub fn initialize_cursor(&mut self, target: u64, x: f64, y: f64) -> Result<(), String> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return Err("Initial cursor requires finite nonnegative CSS coordinates".into());
        }
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        let context = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        )?;
        let scope = &mut v8::ContextScope::new(scope, context);
        let [width, height] = crate::live_layout_backend::viewport_dimensions(scope, context)?;
        if x >= width || y >= height {
            return Err("Initial cursor is outside the Page viewport".into());
        }
        let driver = context
            .get_slot::<HostInputDriver>()
            .ok_or("Host input driver unavailable")?;
        let callback = crate::context_ownership::local(scope, &driver.initialize_cursor);
        let x = v8::Number::new(scope, x);
        let y = v8::Number::new(scope, y);
        let receiver = v8::undefined(scope);
        callback
            .call(scope, receiver.into(), &[x.into(), y.into()])
            .ok_or("Cursor initialization failed")?;
        Ok(())
    }
}

#[op2(fast)]
pub(super) fn op_host_pointer_position<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
) -> Result<(), JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer document owner is unavailable"))?;
    let owner = auxiliary_pages::top_level_identity(scope, context)
        .ok_or_else(|| JsErrorBox::generic("Pointer Page owner is unavailable"))?;
    auxiliary_pages::set_input_cursor(
        &mut JsRuntime::op_state_from(scope).borrow_mut(),
        owner.0,
        [x, y],
    )
    .map_err(JsErrorBox::generic)
}

#[op2(reentrant)]
#[serde]
pub(super) fn op_host_pointer_coordinates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
    to_top: bool,
) -> Result<Vec<f64>, JsErrorBox> {
    host_pointer_coordinates(scope, document, x, y, to_top)
}

fn host_pointer_coordinates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
    to_top: bool,
) -> Result<Vec<f64>, JsErrorBox> {
    let mut context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer document owner is unavailable"))?;
    let mut transforms = Vec::new();
    while let Some(parent) = context.get_slot::<FrameParent>() {
        if context.get_slot::<FrameRetired>().is_some() {
            return Err(JsErrorBox::generic("Pointer frame is retired"));
        }
        let host = context
            .get_slot::<FrameHost>()
            .and_then(|host| host.0.to_local(scope))
            .ok_or_else(|| JsErrorBox::generic("Pointer frame is detached"))?;
        transforms.push(
            crate::live_layout_backend::frame_viewport_transform(scope, host)
                .map_err(JsErrorBox::generic)?,
        );
        context = parent
            .0
            .to_local(scope)
            .ok_or_else(|| JsErrorBox::generic("Pointer frame parent is unavailable"))?;
    }
    let mut point = [x, y];
    if to_top {
        for matrix in transforms {
            point = [
                matrix[0] * point[0] + matrix[2] * point[1] + matrix[4],
                matrix[1] * point[0] + matrix[3] * point[1] + matrix[5],
            ];
        }
    } else {
        for matrix in transforms.into_iter().rev() {
            let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
            let x = point[0] - matrix[4];
            let y = point[1] - matrix[5];
            point = [
                (matrix[3] * x - matrix[2] * y) / determinant,
                (-matrix[1] * x + matrix[0] * y) / determinant,
            ];
        }
    }
    Ok(point.to_vec())
}

#[op2]
pub(super) fn op_host_page_pointer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Function>, JsErrorBox> {
    let source = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer document owner is unavailable"))?;
    let owner = auxiliary_pages::top_level_identity(scope, source)
        .ok_or_else(|| JsErrorBox::generic("Pointer Page owner is unavailable"))?;
    let owner = auxiliary_pages::context(scope, owner).map_err(JsErrorBox::generic)?;
    let driver = owner
        .get_slot::<HostInputDriver>()
        .ok_or_else(|| JsErrorBox::generic("Pointer driver is unavailable"))?;
    driver
        .pointer
        .to_local(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer driver is retired"))
}

#[op2]
pub(super) fn op_host_child_pointer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    hit: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let owner = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Pointer document owner is unavailable"))?;
    let frames = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    for stored in frames {
        let context = v8::Local::new(scope, stored);
        if context.get_slot::<FrameRetired>().is_some() {
            continue;
        }
        if context
            .get_slot::<FrameParent>()
            .and_then(|parent| parent.0.to_local(scope))
            != Some(owner)
        {
            continue;
        }
        let host = context
            .get_slot::<FrameHost>()
            .and_then(|host| host.0.to_local(scope));
        if host.is_some_and(|host| host.strict_equals(hit)) {
            let callback = context
                .get_slot::<HostInputDriver>()
                .and_then(|driver| driver.pointer.to_local(scope))
                .ok_or_else(|| JsErrorBox::generic("Child pointer driver is unavailable"))?;
            return Ok(callback.into());
        }
    }
    Ok(v8::null(scope).into())
}

pub(super) struct InitialCursor(pub Option<InitialCursorPolicy>);

/// Seed native position before guest scripts without creating hover state.
pub(super) fn initialize_root_cursor(scope: &mut v8::PinScope) -> Result<(), String> {
    // The infrastructure realm is bootstrapped before native Pages are enabled.
    if !JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<auxiliary_pages::Pages>()
        .enabled
    {
        return Ok(());
    }
    let policy = JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<InitialCursor>()
        .0
        .take();
    let Some(policy) = policy else {
        return Ok(());
    };
    let context = scope.get_current_context();
    let owner = auxiliary_pages::top_level_identity(scope, context)
        .ok_or("Initial cursor requires a native Page owner")?;
    let viewport = crate::live_layout_backend::viewport_dimensions(scope, context)?;
    let position = policy.resolve(viewport)?;
    auxiliary_pages::set_input_cursor(
        &mut JsRuntime::op_state_from(scope).borrow_mut(),
        owner.0,
        position,
    )
}

#[cfg(test)]
#[path = "input_documents_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "layer_capture_metadata_tests.rs"]
mod layer_metadata_tests;

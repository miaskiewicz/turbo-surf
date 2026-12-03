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
}
impl DocumentHandle {
    pub fn token(&self) -> u64 {
        self.token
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

fn describe<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    page: u64,
) -> Result<DocumentHandle, String> {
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
        .map(|parent| describe(scope, parent, page).map(|handle| handle.token))
        .transpose()?;
    Ok(DocumentHandle {
        token,
        page,
        generation,
        main: context.get_slot::<FrameParent>().is_none(),
        parent,
        request_context: context
            .get_slot::<CspHandle>()
            .map_or(0, |handle| handle.id),
    })
}

pub(super) fn resolve(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
) -> Result<v8::Global<v8::Context>, String> {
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
        if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) != Some(handle.page) {
            break;
        }
        let current = describe(scope, context, handle.page)?;
        if current.generation == handle.generation {
            return Ok(stored);
        }
        break;
    }
    Err("Document handle is stale, detached, or belongs to another session".into())
}

impl PageSession {
    /// List actual live document owners, without URL matching or copied frame content.
    pub fn documents(&mut self, target: u64) -> Result<Vec<DocumentHandle>, String> {
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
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
            if context == owner || context.get_slot::<FrameRetired>().is_some() {
                continue;
            }
            if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) == Some(target) {
                result.push(describe(scope, context, target)?);
            }
        }
        Ok(result)
    }

    /// Deliver input only to the physical document named by a host-issued reference.
    pub async fn input_in_document(
        &mut self,
        handle: &DocumentHandle,
        steps: &serde_json::Value,
    ) -> Result<(), String> {
        let key = self.rt.activation_key();
        key.during(async {
            let selected = resolve(&mut self.rt, handle)?;
            let snapshot = self
                .rt
                .op_state()
                .borrow()
                .borrow::<NetworkLog>()
                .target_network_state(&handle.page.to_string());
            let baseline = snapshot["navigationRevision"]
                .as_str()
                .ok_or("Native navigation baseline is unavailable")?
                .to_owned();
            self.input_selected(steps, selected).await?;
            if let auxiliary_navigation::ActionCompletion::NavigationFailed(error) = self
                .finish_target_action_since(handle.page, &baseline)
                .await?
            {
                return Err(error);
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

//! Driver navigation retains the actual iframe host, never its URL or child index.
use super::*;
use input_documents::DocumentHandle;

use std::collections::BTreeMap;
use std::rc::Weak;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_NAVIGATION: AtomicU64 = AtomicU64::new(1);
pub(super) struct Pending {
    host: v8::Global<v8::Object>,
    pub(super) completion: Option<v8::Global<v8::Promise>>,
    generation: u64,
    canceled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
#[derive(Default)]
struct Navigations(Rc<RefCell<BTreeMap<u64, Pending>>>);

pub struct DocumentNavigation {
    previous: DocumentHandle,
    owner: DocumentHandle,
    pub(super) key: u64,
    registry: Weak<RefCell<BTreeMap<u64, Pending>>>,
    history: Option<frame_history::Receipt>,
}
impl Drop for DocumentNavigation {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.borrow_mut().remove(&self.key);
        }
    }
}

pub(super) fn retain(
    scope: &mut v8::PinScope,
    registry: &Rc<RefCell<BTreeMap<u64, Pending>>>,
    handle: &DocumentHandle,
    owner: DocumentHandle,
    host: v8::Local<v8::Object>,
    completion: Option<v8::Local<v8::Promise>>,
) -> DocumentNavigation {
    let key = NEXT_NAVIGATION.fetch_add(1, Ordering::Relaxed);
    registry.borrow_mut().insert(
        key,
        Pending {
            generation: handle.generation(),
            canceled: input_runs::command_cancel_flag(&JsRuntime::op_state_from(scope).borrow()),
            host: v8::Global::new(scope, host),
            completion: completion.map(|value| v8::Global::new(scope, value)),
        },
    );
    DocumentNavigation {
        previous: handle.clone(),
        owner,
        key,
        registry: Rc::downgrade(registry),
        history: None,
    }
}

pub(super) fn registry(rt: &JsRuntime) -> Result<Rc<RefCell<BTreeMap<u64, Pending>>>, String> {
    let registry = {
        let shared = rt.op_state();
        let mut state = shared.borrow_mut();
        if !state.has::<Navigations>() {
            state.put(Navigations::default());
        }
        Rc::clone(&state.borrow::<Navigations>().0)
    };
    if registry.borrow().len() >= 32 {
        return Err("At most 32 native frame navigation receipts may be retained".into());
    }
    Ok(registry)
}

impl PageSession {
    /// Admit a GET navigation in a live child document through its captured native owner.
    pub fn begin_document_navigation(
        &mut self,
        handle: &DocumentHandle,
        url: &str,
    ) -> Result<DocumentNavigation, String> {
        self.begin_document_request(handle, url, None, None)
    }

    /// Reload the exact final native request of the committed child document.
    pub fn begin_document_reload(
        &mut self,
        handle: &DocumentHandle,
    ) -> Result<DocumentNavigation, String> {
        let fallback = {
            let _activation = self.rt.activation_key().enter();
            let selected = input_documents::resolve(&mut self.rt, handle)?;
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, selected);
            frame_history::reload_fallback(scope, context)?
        };
        if let Some((url, request)) = fallback {
            return self.begin_document_request(handle, &url, Some(&request), None);
        }
        self.begin_document_history(handle, 0)
    }

    /// Traverse retained responses for the addressed child without replaying HTTP.
    pub fn begin_document_history(
        &mut self,
        handle: &DocumentHandle,
        delta: i32,
    ) -> Result<DocumentNavigation, String> {
        if !(-1..=1).contains(&delta) {
            return Err("Frame history delta must be -1, 0, or 1".into());
        }
        if delta != 0 {
            if let Some(receipt) = self.begin_document_local_history(handle, delta)? {
                return Ok(receipt);
            }
        }
        let navigation = {
            let _activation = self.rt.activation_key().enter();
            let selected = input_documents::resolve(&mut self.rt, handle)?;
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, selected);
            frame_history::navigate(scope, context, delta)?
        };
        let mut receipt = self.begin_document_request(
            handle,
            &navigation.url,
            Some(&navigation.request),
            navigation.response.as_deref(),
        )?;
        receipt.history = Some(navigation.receipt);
        Ok(receipt)
    }

    fn begin_document_request(
        &mut self,
        handle: &DocumentHandle,
        url: &str,
        request: Option<&str>,
        response: Option<&str>,
    ) -> Result<DocumentNavigation, String> {
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let result = (|| {
            let registry = registry(&self.rt)?;
            let owner = self
                .documents(handle.page_id())?
                .into_iter()
                .next()
                .ok_or("Frame owner is unavailable")?;
            let _activation = self.rt.activation_key().enter();
            let selected = input_documents::resolve(&mut self.rt, handle)?;
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, selected);
            let scope = &mut v8::ContextScope::new(scope, context);
            let host = context
                .get_slot::<FrameHost>()
                .and_then(|host| host.0.to_local(scope))
                .ok_or("Frame navigation requires a live child document")?;
            let parent = context
                .get_slot::<FrameParent>()
                .and_then(|parent| parent.0.to_local(scope))
                .ok_or("Frame navigation parent has retired")?;
            let navigator = parent
                .get_slot::<FrameNavigator>()
                .and_then(|callback| callback.0.to_local(scope))
                .ok_or("Native frame navigation is unavailable")?;
            let url = resolve_url(scope, context, url)?;
            if request.is_none() && window_proxy::navigate_hyperlink_fragment(scope, context, &url)
            {
                return Ok(retain(scope, &registry, handle, owner, host, None));
            }
            let arguments =
                navigation_arguments(scope, context, host, url.as_str(), request, response)?;
            let receiver = v8::undefined(scope);
            let scope = &mut v8::ContextScope::new(scope, parent);
            v8::tc_scope!(let scope, scope);
            before_unload::clear_frame_cancellation(context);
            let completion = navigator
                .call(scope, receiver.into(), &arguments)
                .ok_or_else(|| {
                    scope
                        .exception()
                        .map(|error| error.to_rust_string_lossy(scope))
                        .unwrap_or_else(|| "Native frame navigation failed".into())
                })?;
            if before_unload::take_frame_cancellation(context) {
                return Err(before_unload::CANCELED.into());
            }
            let completion = v8::Local::<v8::Promise>::try_from(completion)
                .map_err(|_| "Native frame navigation was not admitted")?;
            Ok(retain(
                scope,
                &registry,
                handle,
                owner,
                host,
                Some(completion),
            ))
        })();
        let exceeded = watchdog.exceeded.clone();
        drop(watchdog);
        if exceeded.load(std::sync::atomic::Ordering::Relaxed) {
            if !Watchdog::any_active(self.rt.v8_isolate()) {
                self.rt.v8_isolate().cancel_terminate_execution();
            }
            return Err("Frame navigation exceeded its execution deadline".into());
        }
        result
    }

    /// Resolve only a replacement document mounted on the exact retained iframe host.
    pub fn document_navigation_result(
        &mut self,
        navigation: &DocumentNavigation,
    ) -> Result<Option<DocumentHandle>, String> {
        let _activation = self.rt.activation_key().enter();
        input_documents::resolve(&mut self.rt, &navigation.owner)?;
        let registry = navigation
            .registry
            .upgrade()
            .ok_or("Frame navigation receipt has retired")?;
        let retained = registry.borrow();
        let pending = retained
            .get(&navigation.key)
            .ok_or("Frame navigation receipt has retired")?;
        deno_core::scope!(scope, self.rt);
        auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(
                navigation.previous.page_id(),
            ),
        )?;
        let host = v8::Local::new(scope, &pending.host);
        validate_host(scope, host, navigation.previous.page_id())?;
        if let Some(completion) = &pending.completion {
            let completion = v8::Local::new(scope, completion);
            if completion.state() == v8::PromiseState::Pending {
                return Ok(None);
            }
            if !completion.result(scope).is_true() {
                return Err(
                    "Native frame navigation was canceled or failed before load completed".into(),
                );
            }
        }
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
            let current = context
                .get_slot::<FrameHost>()
                .and_then(|host| host.0.to_local(scope));
            if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0)
                != Some(navigation.previous.page_id())
            {
                continue;
            }
            if current.is_some_and(|current| current == host) {
                let document =
                    input_documents::describe(scope, context, navigation.previous.page_id())?;
                return Ok(Some(document));
            }
        }
        Ok(None)
    }
}

#[op2(fast)]
pub(super) fn op_driver_navigation_active<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[bigint] key: u64,
) -> bool {
    // The private closure captures the bootstrap Document, never a global proxy.
    // Keep invalid-host-call rejection; only None has a reviewed audit waiver.
    // Proof: docs/coverage/native-document-context.md (DN-CONTEXT-NONE).
    let Some(context) = document.get_creation_context(scope) else {
        return false;
    };
    let Ok(generation) = native_history::physical_document_identity(scope, context, document)
    else {
        return false;
    };
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    let Some(registry) = state.try_borrow::<Navigations>() else {
        return false;
    };
    let active = registry.0.borrow().get(&key).is_some_and(|pending| {
        pending.generation == generation && !pending.canceled.load(Ordering::Acquire)
    });
    active
}

fn navigation_arguments<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    url: &str,
    request: Option<&str>,
    response: Option<&str>,
) -> Result<[v8::Local<'s, v8::Value>; 5], String> {
    let source = context
        .get_slot::<FrameDocumentUrl>()
        .map(|source| source.0.clone())
        .ok_or("Frame navigation has no source URL")?;
    let href = v8::String::new(scope, url).ok_or("Frame navigation URL allocation failed")?;
    let source = v8::String::new(scope, &source).ok_or("Frame source URL allocation failed")?;
    let request =
        v8::String::new(scope, request.unwrap_or("")).ok_or("Frame request allocation failed")?;
    let response =
        v8::String::new(scope, response.unwrap_or("")).ok_or("Frame response allocation failed")?;
    Ok([
        host.into(),
        href.into(),
        source.into(),
        request.into(),
        response.into(),
    ])
}

fn validate_host(
    scope: &mut v8::PinScope,
    host: v8::Local<v8::Object>,
    page: u64,
) -> Result<(), String> {
    use turbo_dom_browser_env::host_internals as native;
    let _document = native::enter_document_of(scope, host);
    let handle = native::handle_of(scope, host).ok_or("Frame navigation host is unavailable")?;
    if !native::with_tree(|tree| native::is_connected(tree, handle)).unwrap_or(false) {
        return Err("Frame detached during navigation".into());
    }
    let context = native::current_document_context(scope)
        .ok_or("Frame navigation host document is unavailable")?;
    if auxiliary_pages::top_level_identity(scope, context).map(|id| id.0) != Some(page) {
        return Err("Frame navigation host moved to another Page".into());
    }
    Ok(())
}

fn resolve_url<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    url: &str,
) -> Result<ModuleSpecifier, String> {
    let base = window_proxy::navigation_base(scope, context)
        .ok_or("Frame navigation has no native base URL")?;
    let url = ModuleSpecifier::parse(&base)
        .and_then(|base| base.join(url))
        .map_err(|error| format!("Invalid frame navigation URL: {error}"))?;
    validate_url(&url)?;
    Ok(url)
}

fn validate_url(url: &ModuleSpecifier) -> Result<(), String> {
    if url.as_str().len() > 16 * 1024 {
        return Err("Frame navigation URL exceeds 16 KiB".into());
    }
    if !matches!(url.scheme(), "http" | "https") && url.as_str() != "about:blank" {
        return Err("Frame navigation supports HTTP(S) or about:blank".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "document_navigation_contract_tests.rs"]
mod contract_tests;

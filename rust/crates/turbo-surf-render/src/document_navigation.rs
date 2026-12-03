//! Driver navigation retains the actual iframe host, never its URL or child index.
use super::*;
use input_documents::DocumentHandle;

use std::collections::BTreeMap;
use std::rc::Weak;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_NAVIGATION: AtomicU64 = AtomicU64::new(1);
struct Pending {
    host: v8::Global<v8::Object>,
    completion: Option<v8::Global<v8::Promise>>,
}
#[derive(Default)]
struct Navigations(Rc<RefCell<BTreeMap<u64, Pending>>>);

pub struct DocumentNavigation {
    previous: DocumentHandle,
    owner: DocumentHandle,
    key: u64,
    registry: Weak<RefCell<BTreeMap<u64, Pending>>>,
}
impl Drop for DocumentNavigation {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.borrow_mut().remove(&self.key);
        }
    }
}

fn retain(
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
            host: v8::Global::new(scope, host),
            completion: completion.map(|value| v8::Global::new(scope, value)),
        },
    );
    DocumentNavigation {
        previous: handle.clone(),
        owner,
        key,
        registry: Rc::downgrade(registry),
    }
}

fn registry(rt: &JsRuntime) -> Result<Rc<RefCell<BTreeMap<u64, Pending>>>, String> {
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
        if window_proxy::navigate_hyperlink_fragment(scope, context, &url) {
            return Ok(retain(scope, &registry, handle, owner, host, None));
        }
        let source = context
            .get_slot::<FrameDocumentUrl>()
            .map(|source| source.0.clone())
            .ok_or("Frame navigation has no source URL")?;
        let href =
            v8::String::new(scope, url.as_str()).ok_or("Frame navigation URL allocation failed")?;
        let source = v8::String::new(scope, &source).ok_or("Frame source URL allocation failed")?;
        let receiver = v8::undefined(scope);
        let scope = &mut v8::ContextScope::new(scope, parent);
        v8::tc_scope!(let scope, scope);
        let completion = navigator
            .call(
                scope,
                receiver.into(),
                &[host.into(), href.into(), source.into()],
            )
            .ok_or_else(|| {
                scope
                    .exception()
                    .map(|error| error.to_rust_string_lossy(scope))
                    .unwrap_or_else(|| "Native frame navigation failed".into())
            })?;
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

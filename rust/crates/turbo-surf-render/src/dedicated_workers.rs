//! Dedicated worker realms share the actor, never a Window or a document.
use super::*;
use std::collections::{HashMap, VecDeque};

struct Worker {
    context: v8::Global<v8::Context>,
    // The callback closures already retain the creator realm for this lifetime.
    owner: v8::Global<v8::Context>,
    callbacks: v8::Global<v8::Object>,
    incoming: VecDeque<crate::crypto_clone::CloneSnapshot>,
    outgoing: VecDeque<crate::crypto_clone::CloneSnapshot>,
    bytes: usize,
    closed: bool,
    module: bool,
    credentials: Credentials,
    policy_id: u32,
    sources: InlineModules,
}
#[derive(Default)]
struct Workers {
    next: u32,
    entries: HashMap<u32, Rc<RefCell<Worker>>>,
}
struct WorkerIdentity(u32);

fn find(scope: &mut v8::PinScope, id: u32) -> Result<Rc<RefCell<Worker>>, JsErrorBox> {
    JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<Workers>()
        .entries
        .get(&id)
        .cloned()
        .ok_or_else(|| JsErrorBox::type_error("Worker is no longer available"))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum WorkerCredentials {
    Omit,
    SameOrigin,
    Include,
}
impl From<WorkerCredentials> for Credentials {
    fn from(value: WorkerCredentials) -> Self {
        match value {
            WorkerCredentials::Omit => Self::Omit,
            WorkerCredentials::SameOrigin => Self::SameOrigin,
            WorkerCredentials::Include => Self::Include,
        }
    }
}

fn reserve_identity(state: &mut OpState) -> Result<u32, JsErrorBox> {
    if !state.has::<Workers>() {
        state.put(Workers::default());
    }
    let workers = state.borrow_mut::<Workers>();
    workers.next = next_identity(workers.entries.len(), workers.next)?;
    Ok(workers.next)
}

fn next_identity(count: usize, previous: u32) -> Result<u32, JsErrorBox> {
    if count >= 256 {
        return Err(JsErrorBox::range_error("Worker count budget exceeded"));
    }
    previous
        .checked_add(1)
        .ok_or_else(|| JsErrorBox::range_error("Worker identity exhausted"))
}

fn admit_message(bytes: usize, count: usize, size: usize) -> Result<(), JsErrorBox> {
    if bytes.saturating_add(size) > 16 * 1024 * 1024 || count >= 4096 {
        return Err(JsErrorBox::range_error(
            "Worker message queue budget exceeded",
        ));
    }
    Ok(())
}

#[op2(reentrant)]
pub(super) fn op_worker_create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callbacks: v8::Local<'s, v8::Object>,
    #[string] url: String,
    #[string] name: String,
    module: bool,
    #[serde] credentials: WorkerCredentials,
) -> Result<u32, JsErrorBox> {
    let owner = callbacks
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Worker owner unavailable"))?;
    let core = owner
        .get_slot::<RuntimeCore>()
        .and_then(|core| core.0.to_local(scope))
        .ok_or_else(|| JsErrorBox::type_error("Worker runtime unavailable"))?;
    // Every initialized creator owns its agent-cluster policy before guest code runs.
    let capability = owner
        .get_slot::<SharedMemoryCapability>()
        .expect("initialized worker creator has an agent-cluster policy");
    let state = JsRuntime::op_state_from(scope);
    if let Some(seed) = diagnostic::from_state(&state.borrow()) {
        return Err(JsErrorBox::generic(
            seed.budget()
                .fail("Diagnostic worker execution is not observed"),
        ));
    }
    let id = reserve_identity(&mut state.borrow_mut())?;
    let context = v8::Context::new(scope, Default::default());
    turbo_dom_browser_env::mark_worker_context(scope, context)
        .map_err(|error| JsErrorBox::generic(error.to_string()))?;
    if !url.starts_with("data:") {
        context.set_security_token(owner.get_security_token(scope));
        blob_urls::inherit_storage_key(scope, owner, context);
    }
    for slot in [
        deno_core::CONTEXT_STATE_SLOT_INDEX,
        deno_core::MODULE_MAP_SLOT_INDEX,
    ] {
        let pointer = owner.get_aligned_pointer_from_embedder_data(slot);
        // SAFETY: the actor outlives every worker and owns both borrowed allocations.
        unsafe {
            context.set_aligned_pointer_in_embedder_data(slot, pointer);
        }
    }
    crate::script_inventory::register_worker(scope, context);
    let secure = secure_context_for(scope, owner);
    context.set_slot(Rc::new(SecureContext(secure)));
    context.set_slot(capability);
    context.set_slot(Rc::new(WorkerIdentity(id)));
    context.set_slot(Rc::new(FrameDocumentUrl(url.clone())));
    let owner_policy = owner
        .get_slot::<CspHandle>()
        .ok_or_else(|| JsErrorBox::generic("Worker owner policy unavailable"))?;
    let mut csp = CspHandle::new(&url, &[], "");
    csp.partition = owner_policy.partition.clone();
    if url.starts_with("blob:") || url.starts_with("data:") {
        csp.policy
            .borrow_mut()
            .active
            .inherit_headers(&owner_policy.policy.borrow().active);
        csp.policy
            .borrow_mut()
            .report_only
            .inherit_headers(&owner_policy.policy.borrow().report_only);
    }
    context.set_slot(Rc::new(csp.clone()));
    let policy_id = csp.id;
    state
        .borrow_mut()
        .borrow_mut::<CspContexts>()
        .0
        .insert(csp.id, csp);
    let sources = InlineModules::default();
    let worker = Rc::new(RefCell::new(Worker {
        context: v8::Global::new(scope, context),
        owner: v8::Global::new(scope, owner),
        callbacks: v8::Global::new(scope, callbacks),
        incoming: VecDeque::new(),
        outgoing: VecDeque::new(),
        bytes: 0,
        closed: false,
        module,
        credentials: credentials.into(),
        policy_id,
        sources: sources.clone(),
    }));
    state
        .borrow_mut()
        .borrow_mut::<Workers>()
        .entries
        .insert(id, worker.clone());
    if let Err(error) = bootstrap(scope, context, core, &worker, id, &url, &name) {
        state
            .borrow_mut()
            .borrow_mut::<Workers>()
            .entries
            .remove(&id);
        retire_context(scope, context, policy_id);
        return Err(error);
    }
    Ok(id)
}

fn bootstrap<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    core: v8::Local<'s, v8::Object>,
    worker: &Rc<RefCell<Worker>>,
    id: u32,
    url: &str,
    name: &str,
) -> Result<(), JsErrorBox> {
    let scope = &mut v8::ContextScope::new(scope, context);
    context.set_slot(Rc::new(RuntimeCore(
        crate::context_ownership::object(scope, core)
            .ok_or_else(|| JsErrorBox::generic("Worker core capture failed"))?,
    )));
    turbo_dom_browser_env::browser_env::install_platform_globals(scope).map_err(|error| {
        JsErrorBox::generic(format!("Worker platform initialization failed: {error}"))
    })?;
    register_modules(scope, url, worker.borrow().sources.clone())?;
    let factory = compile_function(scope, include_str!("dedicated_worker_scope.js"))?;
    let id = v8::Integer::new_from_unsigned(scope, id);
    let url = v8::String::new(scope, url).unwrap();
    let name = v8::String::new(scope, name).unwrap();
    let module = v8::Boolean::new(scope, worker.borrow().module);
    let receiver = v8::undefined(scope);
    factory
        .call(
            scope,
            receiver.into(),
            &[
                core.into(),
                id.into(),
                url.into(),
                name.into(),
                module.into(),
            ],
        )
        .ok_or_else(|| JsErrorBox::generic("Worker global initialization failed"))?;
    let factory = host_capability(scope, context, "workerFunction")
        .ok_or_else(|| JsErrorBox::generic("Worker function factory missing"))?;
    let secure = secure_context_for(scope, context);
    crate::crypto_backend::install_with_factory(scope, core, secure, factory)
        .map_err(JsErrorBox::generic)?;
    Ok(())
}

fn compile_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: &str,
) -> Result<v8::Local<'s, v8::Function>, JsErrorBox> {
    let source = v8::String::new(scope, source).unwrap();
    v8::Script::compile(scope, source, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or_else(|| JsErrorBox::generic("Worker bootstrap compilation failed"))
}

#[op2(reentrant)]
pub(super) fn op_worker_start<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    id: u32,
    #[string] source: String,
    #[string] url: String,
    #[serde] headers: Vec<(String, String)>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let worker = find(scope, id)?;
    if worker.borrow().closed {
        return Ok(v8::undefined(scope).into());
    }
    let context = v8::Local::new(scope, &worker.borrow().context);
    let scope = &mut v8::ContextScope::new(scope, context);
    context.set_slot(Rc::new(FrameDocumentUrl(url.clone())));
    let csp = context.get_slot::<CspHandle>().unwrap();
    if !url.starts_with("blob:") && !url.starts_with("data:") {
        *csp.policy.borrow_mut() = crate::csp::DocumentPolicy::new(&url, &headers, "");
    }
    configure_csp_code_generation(scope, context, &csp.policy.borrow().active);
    let updated_url = v8::String::new(scope, &url).unwrap();
    call_frame_helper(scope, "workerURL", &[updated_url.into()]);
    if worker.borrow().module {
        context
            .get_slot::<ModuleCredentials>()
            .unwrap()
            .0
            .borrow_mut()
            .insert(
                url.clone(),
                ModuleRequest {
                    initiator: None,
                    credentials: worker.borrow().credentials,
                    nonce: String::new(),
                    integrity: String::new(),
                    policy: csp.policy.borrow().active.clone(),
                },
            );
        worker.borrow().sources.0.borrow_mut().insert(
            url.clone(),
            InlineModule {
                owner: csp.id,
                code: source.clone(),
                code_units: source.encode_utf16().collect(),
                base: url.clone(),
                source: url.clone(),
            },
        );
        let url = v8::String::new(scope, &url).unwrap();
        return call_frame_helper(scope, "workerImport", &[url.into()])
            .ok_or_else(|| JsErrorBox::generic("Worker module startup failed"));
    }
    if let Err(error) = run_classic(scope, &source, &url) {
        let error = v8::Local::new(scope, error);
        call_frame_helper(scope, "workerError", &[error]);
    }
    Ok(v8::undefined(scope).into())
}

fn run_classic(
    scope: &mut v8::PinScope,
    source: &str,
    url: &str,
) -> Result<(), v8::Global<v8::Value>> {
    v8::tc_scope!(let scope, scope);
    let source = v8::String::new(scope, source).unwrap();
    let url = v8::String::new(scope, url).unwrap();
    let origin = v8::ScriptOrigin::new(
        scope,
        url.into(),
        0,
        0,
        false,
        0,
        None,
        false,
        false,
        false,
        None,
    );
    let result =
        v8::Script::compile(scope, source, Some(&origin)).and_then(|script| script.run(scope));
    if result.is_some() {
        return Ok(());
    }
    let error = scope
        .exception()
        .unwrap_or_else(|| v8::undefined(scope).into());
    Err(v8::Global::new(scope, error))
}

fn register_modules(
    scope: &mut v8::PinScope,
    url: &str,
    sources: InlineModules,
) -> Result<(), JsErrorBox> {
    let context = scope.get_current_context();
    let csp = context.get_slot::<CspHandle>().unwrap();
    let state = JsRuntime::op_state_from(scope);
    let global = context.global(scope);
    let worker_blob_key = blob_urls::storage_key(scope, &state.borrow(), global)
        .unwrap()
        .0;
    let state = state.borrow();
    let storage = state.borrow::<BrowserStorage>();
    let credentials = ModuleCredentials::default();
    context.set_slot(Rc::new(credentials.clone()));
    let origins = Rc::new(ModuleOrigins::new(window_is_opaque(scope, context), false));
    context.set_slot(origins.clone());
    let loader = NetModuleLoader {
        diagnostic: diagnostic::from_state(&state),
        network: state.borrow::<ModuleNetworkLog>().clone(),
        max_resource_bytes: state.borrow::<ResourceBudget>().0,
        base: url.to_owned(),
        source: request_source(scope, context, url),
        top_level_source: state.borrow::<Base>().0.clone(),
        origins,
        jar: csp
            .partition
            .clone()
            .map_or_else(|| state.borrow::<Jar>().clone(), |p| p.jar.clone()),
        ua: state.borrow::<Ua>().0.clone(),
        client_hints: state.borrow::<ClientHints>().clone(),
        http_cache: storage.http_cache(),
        storage_effects: storage
            .partition_response_effects(csp.partition.as_ref().map_or(0, |p| p.id)),
        emulation: storage.4.clone(),
        inline_sources: sources,
        credentials,
        csp: (*csp).clone(),
        worker_blob_key: Some(worker_blob_key),
        blob_store: state.borrow::<blob_urls::Store>().clone(),
        module_stages: None,
    };
    drop(state);
    if !JsRuntime::register_module_context(scope, Rc::new(loader)) {
        return Err(JsErrorBox::generic("Worker module graph unavailable"));
    }
    context.set_slot(Rc::new(NativePageModuleContext));
    Ok(())
}

pub(super) fn owns_context(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
) -> Option<bool> {
    let identity = context.get_slot::<WorkerIdentity>()?;
    Some(find(scope, identity.0).is_ok_and(|worker| {
        let worker = worker.borrow();
        !worker.closed
            && v8::Local::new(scope, &worker.owner)
                .get_slot::<FrameRetired>()
                .is_none()
    }))
}

#[op2(nofast, reentrant)]
pub(super) fn op_worker_post<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    id: u32,
    value: v8::Local<'s, v8::Value>,
    transfer: v8::Local<'s, v8::Value>,
    outgoing: bool,
) -> Result<bool, JsErrorBox> {
    let worker = find(scope, id)?;
    if worker.borrow().closed {
        return Ok(false);
    }
    let context = if outgoing {
        v8::Local::new(scope, &worker.borrow().context)
    } else {
        v8::Local::new(scope, &worker.borrow().owner)
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let result = enqueue_message(scope, &worker, value, transfer, outgoing);
    // V8 reports execution termination as a caught exception too.
    if scope.has_caught() {
        scope.rethrow();
        return Ok(false);
    }
    result
}

fn enqueue_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    worker: &Rc<RefCell<Worker>>,
    value: v8::Local<'s, v8::Value>,
    transfer: v8::Local<'s, v8::Value>,
    outgoing: bool,
) -> Result<bool, JsErrorBox> {
    let prepared = crate::crypto_clone::prepare_transfer(scope, value, Some(transfer), None, true)?;
    let size = prepared.size_bytes();
    let entry = worker.borrow();
    admit_message(
        entry.bytes,
        entry.incoming.len() + entry.outgoing.len(),
        size,
    )?;
    drop(entry);
    let snapshot = prepared.commit(scope)?;
    let mut entry = worker.borrow_mut();
    entry.bytes += size;
    if outgoing {
        entry.outgoing.push_back(snapshot);
    } else {
        entry.incoming.push_back(snapshot);
    }
    Ok(true)
}

#[op2(nofast, reentrant)]
pub(super) fn op_worker_deliver(
    scope: &mut v8::PinScope,
    id: u32,
    outgoing: bool,
) -> Result<(), JsErrorBox> {
    let worker = find(scope, id)?;
    let snapshot = {
        let mut entry = worker.borrow_mut();
        if entry.closed && !outgoing {
            return Ok(());
        }
        let value = if outgoing {
            entry.outgoing.pop_front()
        } else {
            entry.incoming.pop_front()
        };
        if let Some(value) = &value {
            entry.bytes -= value.size_bytes();
        }
        value
    };
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    let context = if outgoing {
        v8::Local::new(scope, &worker.borrow().owner)
    } else {
        v8::Local::new(scope, &worker.borrow().context)
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let message = crate::crypto_clone::deserialize_message(scope, &snapshot)?;
    let ports = v8::Array::new_with_elements(
        scope,
        &message
            .ports
            .iter()
            .map(|p| (*p).into())
            .collect::<Vec<_>>(),
    );
    let failed = v8::Boolean::new(scope, message.failed);
    if outgoing {
        callback(
            scope,
            &worker,
            "message",
            &[message.value, ports.into(), failed.into()],
        )?;
        release_closed(scope, id, &worker);
    } else {
        call_frame_helper(
            scope,
            "workerMessage",
            &[message.value, ports.into(), failed.into()],
        )
        .ok_or_else(|| JsErrorBox::generic("Worker message delivery failed"))?;
    }
    Ok(())
}

fn callback<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    worker: &Rc<RefCell<Worker>>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let callbacks = v8::Local::new(scope, &worker.borrow().callbacks);
    let name = v8::String::new(scope, name).unwrap();
    let function = callbacks
        .get(scope, name.into())
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or_else(|| JsErrorBox::generic("Worker host callback missing"))?;
    function
        .call(scope, callbacks.into(), args)
        .ok_or_else(|| JsErrorBox::generic("Worker host callback failed"))
}

#[op2(reentrant)]
pub(super) fn op_worker_host<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    id: u32,
    #[string] name: String,
    args: v8::Local<'s, v8::Array>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let worker = find(scope, id)?;
    if worker.borrow().closed {
        return Ok(v8::undefined(scope).into());
    }
    let values = (0..args.length())
        .map(|index| {
            args.get_index(scope, index)
                .unwrap_or_else(|| v8::undefined(scope).into())
        })
        .collect::<Vec<_>>();
    callback(scope, &worker, &name, &values)
}

#[op2(fast)]
pub(super) fn op_worker_close(scope: &mut v8::PinScope, id: u32) {
    if let Ok(worker) = find(scope, id) {
        let mut entry = worker.borrow_mut();
        entry.closed = true;
        entry.incoming.clear();
        entry.bytes = entry
            .outgoing
            .iter()
            .map(|message| message.size_bytes())
            .sum();
        let context = v8::Local::new(scope, &entry.context);
        let policy_id = entry.policy_id;
        drop(entry);
        retire_context(scope, context, policy_id);
        release_closed(scope, id, &worker);
    }
}

fn platform_source(specifier: &str) -> Result<String, JsErrorBox> {
    if specifier == "turbo-surf:worker-platform" {
        return Ok(include_str!("worker_platform.js").into());
    }
    if specifier == "turbo-surf:worker-web-transport" {
        return Ok(format!(
            "(function(core,hostOps){{const adapter = {}; return adapter(core,hostOps,function(__document,__exceptionTypeError,__core,__G,__defineInterface,ops){{\n{}\n}});}})",
            include_str!("worker_web_transport.js"),
            include_str!("web_transport.js")
        ));
    }
    if specifier == "turbo-surf:worker-blob" {
        return Ok(format!("(function(ops){{const adapter = {}; return adapter(ops,function(__blobStates,__G){{\n{}\n}});}})", include_str!("worker_blob.js"), include_str!("blob_text_stream.js")));
    }
    if specifier == "turbo-surf:worker-streams" {
        return Ok(include_str!("worker_streams.js").into());
    }
    if specifier == "turbo-surf:worker-fetch" {
        return Ok(include_str!("worker_fetch.js").into());
    }
    if specifier == "turbo-surf:stream-transfers" {
        return Ok(include_str!("stream_transfers.js").into());
    }
    if let Some(source) = deno_web::embedded_sources::SOURCES
        .iter()
        .find(|source| source.specifier == specifier)
    {
        return Ok(source.code.as_str().to_owned());
    }
    if let Some(source) = deno_webidl::embedded_sources::SOURCES
        .iter()
        .find(|source| source.specifier == specifier)
    {
        return Ok(source.code.as_str().to_owned());
    }
    Err(JsErrorBox::type_error("Worker platform source unavailable"))
}

pub(super) fn clear(rt: &mut JsRuntime) {
    let state = rt.op_state();
    let mut state = state.borrow_mut();
    if state.has::<Workers>() {
        state.borrow_mut::<Workers>().entries.clear();
    }
}

#[op2(nofast, reentrant)]
pub(super) fn op_worker_classic(
    scope: &mut v8::PinScope,
    id: u32,
    #[string] source: String,
    #[string] url: String,
) -> Result<(), JsErrorBox> {
    let worker = find(scope, id)?;
    if worker.borrow().closed {
        return Ok(());
    }
    if worker.borrow().module {
        return Err(JsErrorBox::type_error(
            "Module workers do not support importScripts",
        ));
    }
    let context = v8::Local::new(scope, &worker.borrow().context);
    let scope = &mut v8::ContextScope::new(scope, context);
    if let Err(error) = run_classic(scope, &source, &url) {
        let error = v8::Local::new(scope, error);
        scope.throw_exception(error);
    }
    Ok(())
}

pub(super) fn is_worker(context: v8::Local<v8::Context>) -> bool {
    context.get_slot::<WorkerIdentity>().is_some()
}

pub(super) fn owner_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<v8::Context>,
) -> Option<v8::Local<'s, v8::Context>> {
    let id = context.get_slot::<WorkerIdentity>()?.0;
    let worker = find(scope, id).ok()?;
    if worker.borrow().closed {
        return None;
    }
    let owner = v8::Local::new(scope, &worker.borrow().owner);
    owner.get_slot::<FrameRetired>().is_none().then_some(owner)
}

pub(super) fn retire_owner(scope: &mut v8::PinScope, owner: v8::Local<v8::Context>) {
    let state = JsRuntime::op_state_from(scope);
    let workers = {
        let mut state = state.borrow_mut();
        let Some(registry) = state.try_borrow_mut::<Workers>() else {
            return;
        };
        let ids = registry
            .entries
            .iter()
            .filter_map(|(id, worker)| {
                (v8::Local::new(scope, &worker.borrow().owner) == owner).then_some(*id)
            })
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|id| registry.entries.remove(&id))
            .collect::<Vec<_>>()
    };
    for worker in workers {
        let _ = callback(scope, &worker, "retired", &[]);
        let context = v8::Local::new(scope, &worker.borrow().context);
        worker.borrow_mut().closed = true;
        let policy_id = worker.borrow().policy_id;
        retire_context(scope, context, policy_id);
    }
}

fn retire_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    policy_id: u32,
) {
    context.set_slot(Rc::new(FrameRetired));
    crate::script_inventory::retire_frame(scope, context);
    fetch_streams::retire_context(scope, context);
    network_transports::retire_context(scope, context);
    web_transport_native::retire_context(scope, context);
    blob_urls::retire_worker(&JsRuntime::op_state_from(scope).borrow(), policy_id);
    crate::message_ports::retire_context(scope, context);
    retire_module_context(scope, context);
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<CspContexts>()
        .0
        .remove(&policy_id);
}

fn release_closed(scope: &mut v8::PinScope, id: u32, worker: &Rc<RefCell<Worker>>) {
    if worker.borrow().closed && worker.borrow().outgoing.is_empty() {
        worker.borrow().sources.0.borrow_mut().clear();
        JsRuntime::op_state_from(scope)
            .borrow_mut()
            .borrow_mut::<Workers>()
            .entries
            .remove(&id);
    }
}

#[op2(reentrant)]
pub(super) fn op_worker_platform<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    owner: v8::Local<'s, v8::Object>,
    #[string] specifier: String,
) -> Result<v8::Local<'s, v8::Function>, JsErrorBox> {
    let context = owner
        .get_creation_context(scope)
        .filter(|context| is_worker(*context))
        .ok_or_else(|| JsErrorBox::type_error("Worker platform owner unavailable"))?;
    let source = platform_source(&specifier)?;
    let source =
        format!("(function(__bootstrap){{let result; result =\n{source}\n;return result;}})");
    let scope = &mut v8::ContextScope::new(scope, context);
    compile_function(scope, &source)
}

#[op2(reentrant)]
#[string]
pub(super) fn op_worker_error_details(
    scope: &mut v8::PinScope,
    error: v8::Local<v8::Value>,
) -> String {
    let message = v8::Exception::create_message(scope, error);
    serde_json::json!({
        "exceptionMessage": message.get(scope).to_rust_string_lossy(scope),
        "frames": [{
            "fileName": message.get_script_resource_name(scope).map(|name| name.to_rust_string_lossy(scope)).unwrap_or_default(),
            "lineNumber": message.get_line_number(scope).unwrap_or(0),
            "columnNumber": message.get_start_column().saturating_add(1),
        }],
    }).to_string()
}

fn request_source(scope: &mut v8::PinScope, context: v8::Local<v8::Context>, url: &str) -> String {
    let origin = window_origin(scope, context);
    if url.starts_with("blob:") && origin != "null" {
        return format!("{origin}/");
    }
    url.to_owned()
}

#[op2(reentrant)]
#[string]
pub(super) fn op_worker_request_source(
    scope: &mut v8::PinScope,
    owner: v8::Local<v8::Object>,
) -> Result<String, JsErrorBox> {
    let context = owner
        .get_creation_context(scope)
        .filter(|context| is_worker(*context))
        .ok_or_else(|| JsErrorBox::type_error("Worker request owner unavailable"))?;
    let url = &context.get_slot::<FrameDocumentUrl>().unwrap().0;
    Ok(request_source(scope, context, url))
}

#[op2(reentrant)]
#[string]
pub(super) fn op_worker_foreign_error(
    scope: &mut v8::PinScope,
    owner: v8::Local<v8::Object>,
    error: v8::Local<v8::Value>,
) -> String {
    let Ok(error) = v8::Local::<v8::Object>::try_from(error) else {
        return String::new();
    };
    if error.get_creation_context(scope) == owner.get_creation_context(scope) {
        return String::new();
    }
    error.get_constructor_name().to_rust_string_lossy(scope)
}

#[op2(fast)]
pub(super) fn op_worker_script_type(#[string] content_type: &str) -> bool {
    crate::script_fetch::javascript_mime(content_type)
}

#[op2(reentrant)]
#[string]
pub(super) fn op_worker_facts(
    scope: &mut v8::PinScope,
    owner: v8::Local<v8::Object>,
) -> Result<String, JsErrorBox> {
    let context = owner
        .get_creation_context(scope)
        .filter(|context| is_worker(*context))
        .ok_or_else(|| JsErrorBox::type_error("Worker global unavailable"))?;
    Ok(serde_json::json!({
        "origin": window_origin(scope, context),
        "isSecureContext": secure_context_for(scope, context),
        "crossOriginIsolated": !context.get_slot::<FrameDocumentUrl>().unwrap().0.starts_with("data:")
            && context.get_slot::<SharedMemoryCapability>().is_some_and(|capability| capability.allowed),
    }).to_string())
}

#[cfg(test)]
mod tests {
    use super::{admit_message, next_identity};

    #[test]
    fn identity_admission_bounds_live_workers_without_reusing_ids() {
        assert_eq!(next_identity(0, 0).unwrap(), 1);
        assert_eq!(next_identity(255, 40).unwrap(), 41);
        assert!(next_identity(256, 40).is_err());
        assert!(next_identity(0, u32::MAX).is_err());
    }

    #[test]
    fn queue_admission_enforces_bytes_count_and_overflow_before_transfer_commit() {
        const LIMIT: usize = 16 * 1024 * 1024;
        assert!(admit_message(0, 0, LIMIT).is_ok());
        assert!(admit_message(LIMIT - 1, 4095, 1).is_ok());
        assert!(admit_message(LIMIT, 0, 1).is_err());
        assert!(admit_message(0, 4096, 0).is_err());
        assert!(admit_message(usize::MAX, 0, 1).is_err());
    }
}

#[cfg(test)]
#[path = "dedicated_workers_native_tests.rs"]
mod native_guard_tests;

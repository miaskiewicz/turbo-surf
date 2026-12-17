//! Render runtime (tier 3). Page JS runs on a `deno_core` V8 isolate. The DOM is
//! a real rtdom↔V8 binding ([`crate::browser_env`], the turbo-dom-browser-env crate) so
//! jQuery / React / hand-rolled bundles see a genuine `document`/Element. deno_core
//! supplies the rest: the async event loop, `fetch`/cookies over the tier-1 net
//! stack (`#[op2]` ops below), virtual timers, and the runaway-execution budget.
//!
//! Flow per render: build the runtime → graft the DOM binding onto its context with
//! the fetched page parsed in ([`install_dom`]) → run the page script → drain the
//! event loop + virtual timers → serialize the hydrated tree back to HTML.
//!
//! Each isolate owns its native DOM world and private V8 ownership graph. Scoped
//! activation selects that world only while host operations or Future polls run.
//! Isolate-owned cleanup disposes native handles before V8 invalidation, including
//! cached runtimes and independent sessions; an entry point never resets its peer.

#[path = "document_navigation.rs"]
mod document_navigation;
#[path = "frame_history.rs"]
mod frame_history;
#[path = "frame_history_same_document.rs"]
mod frame_history_same_document;
pub use document_navigation::DocumentNavigation;
#[path = "document_reads.rs"]
mod document_reads;
// ===== scan_affordances (#560) =====
#[path = "affordance_scan.rs"]
mod affordance_scan;
// ===== end scan_affordances (#560) =====
#[path = "hyperlink_download.rs"]
mod hyperlink_download;
#[path = "input_documents.rs"]
mod input_documents;
#[path = "input_runs.rs"]
mod input_runs;
#[path = "module_preloads.rs"]
mod module_preloads;
pub use input_documents::DocumentHandle;
#[path = "blob_clone.rs"]
pub(crate) mod blob_clone;
#[path = "dedicated_workers.rs"]
mod dedicated_workers;
use dedicated_workers::{
    op_worker_classic, op_worker_close, op_worker_create, op_worker_deliver,
    op_worker_error_details, op_worker_facts, op_worker_foreign_error, op_worker_host,
    op_worker_platform, op_worker_post, op_worker_request_source, op_worker_script_type,
    op_worker_start,
};

#[path = "mouse_commands.rs"]
mod mouse_commands;
pub use mouse_commands::{HoverReconcile, MouseButton, MouseCommand, MouseModifier};
#[path = "initial_cursor.rs"]
mod initial_cursor;
#[path = "native_drag.rs"]
mod native_drag;
#[path = "native_hover.rs"]
mod native_hover;
pub use initial_cursor::InitialCursorPolicy;
#[path = "keyboard_modifiers.rs"]
mod keyboard_modifiers;
pub use keyboard_modifiers::ModifierCommand;
#[path = "keyboard_commands.rs"]
mod keyboard_commands;
pub use keyboard_commands::KeyboardCommand;
#[path = "indexeddb_store.rs"]
mod indexeddb_store;
#[path = "native_history.rs"]
mod native_history;
#[path = "session_history.rs"]
mod session_history;
#[path = "window_proxy.rs"]
mod window_proxy;
use native_history::{
    op_history_ack, op_history_clone, op_history_initialize, op_history_notify,
    op_history_precommit, op_history_queue_task, op_history_scroll_restoration, op_history_select,
    op_history_status, op_history_traverse,
};

#[path = "private_boundary.rs"]
pub(crate) mod private_boundary;
use private_boundary::{
    op_infrastructure_active, op_infrastructure_adopt_crypto_key, op_infrastructure_origin,
};

#[cfg(not(turbo_surf_native_proxy))]
#[path = "registered_module_scripts.rs"]
mod registered_module_scripts;

#[path = "async_owner.rs"]
mod async_owner;
#[path = "initial_hydration.rs"]
mod initial_hydration;
pub use initial_hydration::{InitialHydrationGoal, InitialHydrationOutcome};
#[path = "selected_document_tasks.rs"]
mod selected_document_tasks;

#[path = "private_infrastructure.rs"]
mod private_infrastructure;

#[path = "auxiliary_host.rs"]
mod auxiliary_host;
#[path = "auxiliary_navigation.rs"]
mod auxiliary_navigation;
#[path = "auxiliary_policy.rs"]
mod auxiliary_policy;
#[path = "auxiliary_storage.rs"]
mod auxiliary_storage;
pub use auxiliary_policy::AuxiliaryResourcePolicy;
#[path = "auxiliary_pages.rs"]
mod auxiliary_pages;
#[path = "background_work.rs"]
mod background_work;
#[path = "code_generation.rs"]
mod code_generation;
#[path = "dialog_ops.rs"]
mod dialog_ops;
#[path = "driver_sync.rs"]
mod driver_sync;
#[path = "initial_document_images.rs"]
mod initial_document_images;
pub use initial_document_images::InitialDocumentImages;
#[path = "resident_image_assets.rs"]
pub(crate) mod resident_image_assets;
#[path = "target_action_completion.rs"]
mod target_action_completion;
pub use auxiliary_pages::{
    AuxiliaryBootstrap, AuxiliaryCapability, AuxiliaryDriverHistory, AuxiliaryHostServices,
    AuxiliaryPageEvent, AuxiliaryPageEventLog, AuxiliaryPageInfo,
};

#[cfg(turbo_surf_native_proxy)]
#[path = "frame_modules.rs"]
mod frame_modules;

// Per-frame module loading remains a profile capability.
// WindowProxy/Location host services use the producer native ABI in every profile.
#[cfg(not(turbo_surf_native_proxy))]
#[path = "stock_engine.rs"]
mod stock_engine;
#[cfg(not(turbo_surf_native_proxy))]
use stock_engine::frame_modules;

use frame_modules::op_frame_module;

#[path = "context_geolocation.rs"]
mod context_geolocation;

#[path = "microtask_queue.rs"]
mod microtask_queue;
use microtask_queue::op_install_microtask_queue;

#[path = "observable.rs"]
mod observable;
use observable::{op_report_exception, op_value_is_promise};

#[path = "compression_dictionary.rs"]
mod compression_dictionary;
use compression_dictionary::{
    op_dictionary_active, op_dictionary_headers, op_dictionary_links, op_dictionary_prepare,
};

#[path = "resource_lifecycle.rs"]
mod resource_lifecycle;
use resource_lifecycle::{
    op_execute_inline_script, op_install_resource_consumer, op_prepare_resource_script,
    op_retire_resource_document,
};

use deno_core::{
    op2, resolve_import, v8, JsRuntime, ModuleLoadOptions, ModuleLoadReferrer, ModuleLoadResponse,
    ModuleLoader, ModuleResolveResponse, ModuleSource, ModuleSourceCode, ModuleSpecifier,
    ModuleType, OpState, ResolutionKind, RuntimeOptions,
};
use deno_error::JsErrorBox;
use std::cell::RefCell;
use std::rc::Rc;
use turbo_surf_core::cookies::CookieJar;
#[path = "fetch_streams.rs"]
pub(crate) mod fetch_streams;
#[path = "network_transports.rs"]
mod network_transports;
#[path = "web_transport_native.rs"]
mod web_transport_native;
use turbo_surf_core::net::{fetch_html, fetch_typed_bytes, FetchOptions, FetchedBytes};
use turbo_surf_core::request_context::{
    ClientHints, Credentials, Destination, RequestContext, RequestMode,
};
use turbo_surf_core::url::resolve;

// Clear private handles before deno_core begins isolate disposal, including error
// exits and thread-local runtimes. Weak registry callbacks can otherwise outlive
// their Rust records during the isolate's own slot teardown.
#[path = "runtime_activation.rs"]
mod runtime_activation;
use runtime_activation::ActivationKey;

#[path = "blob_urls.rs"]
mod blob_urls;
#[path = "form_navigation.rs"]
mod form_navigation;
#[path = "privacy_sandbox.rs"]
mod privacy_sandbox;
#[path = "storage_state.rs"]
mod storage_state;
#[path = "sync_xhr.rs"]
mod sync_xhr;
use privacy_sandbox::{op_private_token_issuer, op_private_token_query};
#[path = "document_content.rs"]
mod document_content;
#[path = "form_submission.rs"]
mod form_submission;
#[path = "script_navigation.rs"]
mod script_navigation;
use form_submission::{
    op_form_data_entries, op_form_data_event, op_form_data_finish, op_form_navigation_blocked,
};
#[path = "user_activation.rs"]
mod user_activation;
#[path = "window_interfaces.rs"]
mod window_interfaces;
pub use user_activation::NavigationActivationSnapshot;
use user_activation::{
    host_user_activation, op_host_close_request, op_host_input_dispatch, op_host_light_dismiss,
    op_host_modal_backdrop, op_host_user_activation, op_user_activation_install,
    op_user_activation_navigator, op_user_activation_read, op_user_activation_snapshot,
};
use window_interfaces::{op_location_ancestor_origins, op_location_object, op_location_seed};

struct OwnedRuntime(JsRuntime, bool, ActivationKey);

impl OwnedRuntime {
    fn park(&mut self) {
        if !self.1 {
            // Balance rusty_v8's constructor entry before a session can yield.
            unsafe { self.0.v8_isolate().exit() };
            self.1 = true;
        }
    }

    fn activation_key(&self) -> ActivationKey {
        self.2
    }
}

impl std::ops::Deref for OwnedRuntime {
    type Target = JsRuntime;
    fn deref(&self) -> &JsRuntime {
        &self.0
    }
}

impl std::ops::DerefMut for OwnedRuntime {
    fn deref_mut(&mut self) -> &mut JsRuntime {
        &mut self.0
    }
}

impl Drop for OwnedRuntime {
    fn drop(&mut self) {
        if self.1 {
            // OwnedIsolate::drop balances its constructor entry. A parked
            // session restores that entry for cleanup and underlying disposal.
            unsafe { self.0.v8_isolate().enter() };
        }
        let _native = crate::browser_env::activate_isolate(self.0.v8_isolate());
        async_owner::uninstall(&mut self.0);
        crate::storage_gc::uninstall(self.0.v8_isolate());
        {
            deno_core::scope!(scope, self.0);
            crate::browser_env::clear_context_capabilities(scope);
            for context in crate::context_ownership::take_contexts(scope) {
                if let Some(context) = context.to_local(scope) {
                    context.remove_slot::<HostCapabilities>();
                    context.remove_slot::<FrameEnvironment>();
                    context.remove_slot::<FrameNavigator>();
                    context.remove_slot::<DocumentRuntimeStateAccessor>();
                    context.remove_slot::<RuntimeCore>();
                    context.remove_slot::<HostInputDriver>();
                    context.remove_slot::<FrameParent>();
                    context.remove_slot::<FrameHost>();
                    crate::crypto_clone::clear_context(context);
                    crate::message_ports::clear_context(context);
                }
            }
        }
        resident_image_assets::clear_runtime(&self.0.op_state().borrow());
        crate::browser_env::reset_isolate(self.0.v8_isolate());
        crate::browser_env::clear_interface_records(self.0.v8_isolate());
        dedicated_workers::clear(&mut self.0);
        crate::message_ports::clear(&mut self.0);
    }
}

/// Loads ES modules (a `<script type="module">`'s `import` graph) over the host net
/// layer — the same path `op_fetch` uses — so a Next dev / turbopack build (served as
/// ES modules) hydrates. Carries the page base + shared cookie jar so module fetches
/// are same-origin + session-authenticated like page fetches.
struct NetModuleLoader {
    network: ModuleNetworkLog,
    max_resource_bytes: Option<usize>,
    base: String,
    source: String,
    top_level_source: String,
    origins: Rc<ModuleOrigins>,
    jar: Jar,
    ua: String,
    client_hints: ClientHints,
    http_cache: turbo_surf_core::http_cache::HttpCache,
    storage_effects: std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>>,
    emulation: std::sync::Arc<std::sync::RwLock<crate::browser_emulation::BrowserEmulation>>,
    inline_sources: InlineModules,
    credentials: ModuleCredentials,
    csp: CspHandle,
    blob_store: blob_urls::Store,
    worker_blob_key: Option<String>,
    module_stages: Option<ModuleStages>,
}

#[derive(Default)]
struct ModuleOrigins {
    opaque: std::cell::Cell<bool>,
    cookie_site_opaque: std::cell::Cell<bool>,
}
impl ModuleOrigins {
    fn new(opaque: bool, cookie_site_opaque: bool) -> Self {
        Self {
            opaque: std::cell::Cell::new(opaque),
            cookie_site_opaque: std::cell::Cell::new(cookie_site_opaque),
        }
    }
}

#[derive(Clone, Default)]
struct InlineModules(Rc<RefCell<std::collections::HashMap<String, InlineModule>>>);
struct InlineModule {
    owner: u32,
    code: String,
    #[cfg_attr(not(turbo_surf_native_proxy), allow(dead_code))]
    code_units: std::sync::Arc<[u16]>,
    base: String,
    #[cfg_attr(not(turbo_surf_native_proxy), allow(dead_code))]
    source: String,
}

#[derive(Clone)]
struct CspHandle {
    module_preloads: module_preloads::Store,
    id: u32,
    image_assets: resident_image_assets::Assets,
    partition: Option<Rc<CredentiallessPartition>>,
    policy: Rc<RefCell<crate::csp::DocumentPolicy>>,
    response_metadata: Rc<RefCell<crate::DocumentResponseMetadata>>,
    dictionaries: Rc<RefCell<compression_dictionary::Discovery>>,
    /// Keyed by `(element identity hash, directive kind)`; stores the last-reported
    /// handler source for that slot. turbo-dom-browser-env fires `script-src-attr` at
    /// both the attribute set phase and the lazy compile phase (turbo-dom#380) — Chrome
    /// 156 reports once per effective disposition, so a second call with unchanged
    /// text skips emission.
    inline_attr_reported: Rc<RefCell<std::collections::HashMap<(i32, String), String>>>,
}
impl CspHandle {
    fn new(base: &str, headers: &[(String, String)], html: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            module_preloads: Default::default(),
            image_assets: Default::default(),
            partition: None,
            dictionaries: Rc::new(RefCell::new(compression_dictionary::Discovery::new(
                base, headers,
            ))),
            response_metadata: Rc::new(RefCell::new(crate::DocumentResponseMetadata::default())),
            policy: Rc::new(RefCell::new(crate::csp::DocumentPolicy::new(
                base, headers, html,
            ))),
            inline_attr_reported: Rc::new(RefCell::new(std::collections::HashMap::new())),
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct FetchPolicySnapshot {
    active: crate::csp::Policy,
    referrer: turbo_surf_core::referrer_policy::ReferrerPolicy,
    embedder: crate::resource_policy::EmbedderPolicy,
}
pub(crate) fn snapshot_fetch_policy(context: v8::Local<v8::Context>) -> FetchPolicySnapshot {
    context
        .get_slot::<CspHandle>()
        .map_or_else(FetchPolicySnapshot::default, |handle| {
            let policy = handle.policy.borrow();
            FetchPolicySnapshot {
                active: policy.active.clone(),
                referrer: policy.referrer_policy,
                embedder: policy.embedder_policy,
            }
        })
}
struct CredentiallessPartition {
    id: u32,
    jar: Jar,
    storage: BrowserStorage,
}
impl Drop for CredentiallessPartition {
    fn drop(&mut self) {
        let Ok(mut areas) = self.storage.0.lock() else {
            return;
        };
        let ids = areas
            .by_origin
            .iter()
            .filter_map(|(key, id)| (key.partition == self.id).then_some(*id))
            .collect::<Vec<_>>();
        areas.by_origin.retain(|key, _| key.partition != self.id);
        for id in ids {
            areas.values.remove(&id);
        }
    }
}
#[derive(Default)]
struct CredentiallessPartitions(std::collections::BTreeMap<u32, Rc<CredentiallessPartition>>);
fn frame_partition(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    parent: v8::Local<v8::Context>,
    host: v8::Local<v8::Object>,
) -> Option<Rc<CredentiallessPartition>> {
    if let Some(partition) = parent
        .get_slot::<CspHandle>()
        .and_then(|handle| handle.partition.clone())
    {
        return Some(partition);
    }
    crate::browser_env::node_attribute(scope, host, "credentialless")?;
    let id = parent
        .get_slot::<SharedMemoryCapability>()
        .map(|capability| capability.group)
        .or_else(|| parent.get_slot::<CspHandle>().map(|handle| handle.id))?;
    if !state.has::<CredentiallessPartitions>() {
        state.put(CredentiallessPartitions::default());
    }
    if !state.has::<BrowserStorage>() {
        state.put(BrowserStorage::default());
    }
    let storage = state.borrow::<BrowserStorage>().clone();
    Some(
        state
            .borrow_mut::<CredentiallessPartitions>()
            .0
            .entry(id)
            .or_insert_with(|| {
                Rc::new(CredentiallessPartition {
                    id,
                    jar: Rc::new(RefCell::new(CookieJar::new())),
                    storage,
                })
            })
            .clone(),
    )
}
#[op2(fast)]
fn op_frame_request_partition(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
    host: v8::Local<v8::Object>,
) -> u32 {
    document
        .get_creation_context(scope)
        .and_then(|parent| frame_partition(scope, state, parent, host))
        .map_or(0, |partition| partition.id)
}

#[derive(Default)]
struct CspContexts(std::collections::HashMap<u32, CspHandle>);
#[op2(fast)]
fn op_csp_context(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> u32 {
    document
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<CspHandle>())
        .map_or(0, |handle| handle.id)
}
#[op2]
#[serde]
fn op_permissions_policy(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    #[string] name: &str,
    #[string] target: &str,
    action: u32,
) -> serde_json::Value {
    let Some(context) = document.get_creation_context(scope) else {
        return serde_json::Value::Null;
    };
    let origin = window_origin(scope, context);
    let policy = context
        .get_slot::<CspHandle>()
        .map(|handle| handle.policy.borrow().permissions_policy.clone())
        .unwrap_or_default();
    permissions_policy_result(&policy, &origin, name, target, action)
}

/// The iframe's container policy: its `allow` attribute, then the legacy
/// `allowfullscreen` attribute, which grants fullscreen to every origin unless
/// `allow` already declares the feature (the first declaration wins).
fn frame_container_allow(scope: &mut v8::PinScope, host: v8::Local<v8::Object>) -> String {
    let allow = crate::browser_env::node_attribute(scope, host, "allow").unwrap_or_default();
    if crate::browser_env::node_attribute(scope, host, "allowfullscreen").is_some() {
        format!("{allow};fullscreen *")
    } else {
        allow
    }
}

/// `fullscreenEnabled`/`pictureInPictureEnabled`: the feature is enabled in the
/// document's own permissions policy, and the document is the active document of
/// a live browsing context (inert and detached documents report false).
#[op2(fast)]
fn op_document_feature_enabled(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    #[string] feature: &str,
) -> bool {
    document_feature_enabled(scope, document, feature)
}

/// Authenticate the installed native Document without consulting guest properties.
pub(crate) fn active_document_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Context>> {
    use turbo_dom_browser_env::host_internals::{
        current_document_context, enter_document_of, is_browsing_context,
    };
    let _document = enter_document_of(scope, document);
    let context = current_document_context(scope)?;
    if document.get_creation_context(scope) != Some(context) {
        return None;
    }
    let active = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope))
        .is_some_and(|active| active.strict_equals(document.into()));
    (active && is_browsing_context() && context.get_slot::<FrameRetired>().is_none())
        .then_some(context)
}

pub(crate) fn document_feature_enabled(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    feature: &str,
) -> bool {
    let Some(context) = document.get_creation_context(scope) else {
        return false;
    };
    let active = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope))
        .is_some_and(|active| active.strict_equals(document.into()));
    if !active || context.get_slot::<FrameRetired>().is_some() {
        return false;
    }
    let origin = window_origin(scope, context);
    context.get_slot::<CspHandle>().is_some_and(|handle| {
        handle
            .policy
            .borrow()
            .permissions_policy
            .allows_self(feature, &origin)
    })
}

#[op2(fast)]
fn op_document_origin_opaque(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document
        .get_creation_context(scope)
        .is_some_and(|context| window_is_opaque(scope, context))
}

#[op2(fast)]
fn op_origin_agent_cluster(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> bool {
    window
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<AgentClusterKeyed>())
        .is_none_or(|keyed| keyed.0)
}

fn permissions_policy_result(
    policy: &crate::permissions_policy::PermissionsPolicy,
    origin: &str,
    name: &str,
    target: &str,
    action: u32,
) -> serde_json::Value {
    match action {
        0 => serde_json::json!(crate::permissions_policy::PermissionsPolicy::features()),
        1 => serde_json::json!(policy.allowlist(name, origin)),
        2 => serde_json::json!(if target.is_empty() {
            policy.allows_self(name, origin)
        } else {
            policy.allows(name, origin, target)
        }),
        3 => serde_json::json!(crate::permissions_policy::PermissionsPolicy::features()
            .into_iter()
            .filter(|name| policy.allows_self(name, origin))
            .collect::<Vec<_>>()),
        4 => serde_json::json!(
            crate::permissions_policy::PermissionsPolicy::features().contains(&name)
        ),
        _ => serde_json::Value::Null,
    }
}
#[op2]
#[serde]
fn op_iframe_permissions_policy(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    host: v8::Local<v8::Object>,
    #[string] base: &str,
    #[string] name: &str,
    #[string] target: &str,
    action: u32,
) -> serde_json::Value {
    let Some(parent) = document.get_creation_context(scope) else {
        return serde_json::Value::Null;
    };
    let parent_origin = window_origin(scope, parent);
    let src = crate::browser_env::node_attribute(scope, host, "src").unwrap_or_default();
    let inherited = crate::browser_env::node_attribute(scope, host, "srcdoc").is_some()
        || src.is_empty()
        || src == "about:blank";
    let source_origin = if inherited {
        parent_origin.clone()
    } else {
        resolve(base, &src)
            .and_then(|url| url::Url::parse(&url).ok())
            .map_or("null".into(), |url| url.origin().ascii_serialization())
    };
    let parent_policy = parent
        .get_slot::<CspHandle>()
        .map(|handle| handle.policy.borrow().permissions_policy.clone())
        .unwrap_or_default();
    let allow = frame_container_allow(scope, host);
    let mut policy = crate::permissions_policy::PermissionsPolicy::default();
    policy.inherit(
        &parent_policy,
        &parent_origin,
        &source_origin,
        &source_origin,
        &allow,
    );
    permissions_policy_result(&policy, &source_origin, name, target, action)
}

#[op2]
#[string]
fn op_csp_base_url(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    #[string] href: &str,
    #[string] fallback: &str,
    initial: bool,
    enforce: bool,
) -> String {
    if document
        .get_creation_context(scope)
        .is_some_and(|context| context.get_slot::<FrameRetired>().is_some())
    {
        return fallback.to_string();
    }
    let Some(url) = resolve(fallback, href) else {
        return fallback.to_string();
    };
    if url::Url::parse(&url).is_ok_and(|url| matches!(url.scheme(), "data" | "javascript")) {
        return fallback.to_string();
    }
    let allowed = !enforce
        || document
            .get_creation_context(scope)
            .and_then(|context| context.get_slot::<CspHandle>())
            .is_none_or(|handle| {
                let policy = handle.policy.borrow();
                let policy = if initial {
                    &policy.initial_base
                } else {
                    policy.current()
                };
                policy.allows_request("base-uri", &url, "", false)
            });
    if allowed {
        url
    } else {
        fallback.to_string()
    }
}

#[op2(fast)]
fn op_csp_finish_parser(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) {
    let Some(context) = document.get_creation_context(scope) else {
        return;
    };
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return;
    };
    let mut policy = handle.policy.borrow_mut();
    policy.activate(usize::MAX);
    configure_csp_code_generation(scope, context, policy.current());
}

#[op2(fast)]
fn op_csp_meta(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    meta: v8::Local<v8::Object>,
) {
    let Some(context) = document.get_creation_context(scope) else {
        return;
    };
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return;
    };
    if !crate::browser_env::node_attribute(scope, meta, "http-equiv")
        .is_some_and(|value| value.eq_ignore_ascii_case("content-security-policy"))
    {
        return;
    }
    let Some(content) = crate::browser_env::node_attribute(scope, meta, "content") else {
        return;
    };
    let mut policy = handle.policy.borrow_mut();
    policy.active.add(&content);
    configure_csp_code_generation(scope, context, policy.current());
}

#[op2(fast)]
fn op_referrer_meta(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    meta: v8::Local<v8::Object>,
) {
    if !crate::browser_env::node_attribute(scope, meta, "name")
        .is_some_and(|name| name.eq_ignore_ascii_case("referrer"))
    {
        return;
    }
    let Some(policy) = crate::browser_env::node_attribute(scope, meta, "content")
        .as_deref()
        .and_then(crate::referrer_meta::policy)
    else {
        return;
    };
    if let Some(handle) = document
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<CspHandle>())
    {
        handle.policy.borrow_mut().referrer_policy = policy;
    }
}

#[derive(Default)]
struct CspBootstrapTasks(std::cell::Cell<usize>);

fn csp_bootstrap_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Private>> {
    let name = v8::String::new(scope, "turbo-surf.csp-bootstrap-tasks")?;
    Some(v8::Private::for_api(scope, Some(name)))
}

fn enqueue_csp_bootstrap<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    target: v8::Local<'s, v8::Object>,
    metadata: v8::Local<'s, v8::Value>,
    bytes: usize,
    parser_offset: Option<usize>,
) -> bool {
    let Some(key) = csp_bootstrap_key(scope) else {
        return false;
    };
    let global = context.global(scope);
    let tasks = global
        .get_private(scope, key)
        .and_then(|value| v8::Local::<v8::Array>::try_from(value).ok())
        .unwrap_or_else(|| v8::Array::new(scope, 0));
    let quota = context.get_slot::<CspBootstrapTasks>().unwrap_or_else(|| {
        let quota = Rc::new(CspBootstrapTasks::default());
        context.set_slot(quota.clone());
        quota
    });
    if tasks.length() >= 4096 || bytes > (64 * 1024 * 1024_usize).saturating_sub(quota.0.get()) {
        return false;
    }
    let offset = v8::Number::new(
        scope,
        parser_offset.map_or(f64::INFINITY, |value| value as f64),
    );
    let entry = v8::Array::new_with_elements(scope, &[target.into(), metadata, offset.into()]);
    if tasks.set_index(scope, tasks.length(), entry.into()) != Some(true)
        || global.set_private(scope, key, tasks.into()) != Some(true)
    {
        return false;
    }
    quota.0.set(quota.0.get() + bytes);
    true
}

fn flush_csp_bootstrap<'s>(scope: &mut v8::PinScope<'s, '_>, context: v8::Local<'s, v8::Context>) {
    let Some(key) = csp_bootstrap_key(scope) else {
        return;
    };
    let global = context.global(scope);
    let tasks = global
        .get_private(scope, key)
        .and_then(|value| v8::Local::<v8::Array>::try_from(value).ok());
    global.delete_private(scope, key);
    if let Some(quota) = context.get_slot::<CspBootstrapTasks>() {
        quota.0.set(0);
    }
    let Some(tasks) = tasks else {
        return;
    };
    let mut ordered = Vec::with_capacity(tasks.length() as usize);
    for index in 0..tasks.length() {
        let Some(entry) = tasks
            .get_index(scope, index)
            .and_then(|value| v8::Local::<v8::Array>::try_from(value).ok())
        else {
            continue;
        };
        let offset = entry
            .get_index(scope, 2)
            .and_then(|value| value.number_value(scope))
            .unwrap_or(f64::INFINITY);
        ordered.push((offset, entry));
    }
    ordered.sort_by(|left, right| left.0.total_cmp(&right.0));
    for (_, entry) in ordered {
        let Some(target) = entry.get_index(scope, 0) else {
            continue;
        };
        let Some(metadata) = entry.get_index(scope, 1) else {
            continue;
        };
        if call_frame_helper(scope, "queueCspViolation", &[target, metadata])
            .is_some_and(|value| value.is_false())
        {
            scope.terminate_execution();
            return;
        }
    }
}

#[derive(Clone, Copy)]
struct CspParserLocation {
    owner_window: bool,
    position: Option<turbo_dom_parser::rtdom::SourcePosition>,
}
struct CspViolationReport<'a> {
    kind: &'a str,
    blocked: &'a str,
    disposition: &'a str,
    records: Vec<crate::csp::ReportRecord>,
    parser: Option<CspParserLocation>,
    sample: Option<&'a [u16]>,
}
fn csp_sample_units(scope: &v8::PinScope, text: v8::Local<v8::String>) -> Vec<u16> {
    let whitespace = |unit: u16| matches!(unit, 9 | 10 | 11 | 12 | 13 | 32);
    let mut buffer = [0; 128];
    let length = text.length();
    let mut start = 0;
    while start < length {
        if scope.is_execution_terminating() {
            return Vec::new();
        }
        let count = (length - start).min(buffer.len());
        text.write_v2(
            scope,
            start as u32,
            &mut buffer[..count],
            v8::WriteFlags::empty(),
        );
        if let Some(index) = buffer[..count].iter().position(|&unit| !whitespace(unit)) {
            start += index;
            break;
        }
        start += count;
    }
    let mut end = length;
    while end > start {
        if scope.is_execution_terminating() {
            return Vec::new();
        }
        let count = (end - start).min(buffer.len());
        text.write_v2(
            scope,
            (end - count) as u32,
            &mut buffer[..count],
            v8::WriteFlags::empty(),
        );
        if let Some(index) = buffer[..count].iter().rposition(|&unit| !whitespace(unit)) {
            end = end - count + index + 1;
            break;
        }
        end -= count;
    }
    let mut units = vec![0; (end - start).min(40)];
    text.write_v2(scope, start as u32, &mut units, v8::WriteFlags::empty());
    units
}
fn queue_csp_report<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    element: v8::Local<'s, v8::Object>,
    report: CspViolationReport<'_>,
) {
    let CspViolationReport {
        kind,
        blocked,
        disposition,
        records,
        parser,
        sample,
    } = report;

    if records.is_empty() || scope.is_execution_terminating() {
        return;
    }
    let url = csp_document_url(scope, context);
    let (source, line, column) = {
        let scope = &mut v8::ContextScope::new(scope, context);
        csp_callsite(scope, parser, kind, &url)
    };
    let response_metadata = csp_response_metadata(context);
    let ctx = CspEmitContext {
        kind,
        blocked,
        disposition,
        source: &source,
        line,
        column,
        url: &url,
        response_metadata: &response_metadata,
        sample,
        parser,
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    for record in records {
        if !emit_csp_record(scope, context, element, &ctx, &record) {
            return;
        }
    }
}

struct CspEmitContext<'a> {
    kind: &'a str,
    blocked: &'a str,
    disposition: &'a str,
    source: &'a str,
    line: usize,
    column: usize,
    url: &'a str,
    response_metadata: &'a crate::DocumentResponseMetadata,
    sample: Option<&'a [u16]>,
    parser: Option<CspParserLocation>,
}

fn csp_document_url(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) -> String {
    context.get_slot::<FrameDocumentLocation>().map_or_else(
        || {
            JsRuntime::op_state_from(scope)
                .borrow()
                .borrow::<Base>()
                .0
                .clone()
        },
        |value| value.0.clone(),
    )
}

fn csp_response_metadata(context: v8::Local<v8::Context>) -> crate::DocumentResponseMetadata {
    context
        .get_slot::<CspHandle>()
        .map_or_else(crate::DocumentResponseMetadata::default, |handle| {
            handle.response_metadata.borrow().clone()
        })
}

fn csp_callsite(
    scope: &mut v8::PinScope,
    parser: Option<CspParserLocation>,
    kind: &str,
    url: &str,
) -> (String, usize, usize) {
    let (mut source, mut line, mut column) = if parser.is_none() {
        stack_trace_callsite(scope).unwrap_or_default()
    } else {
        (String::new(), 0, 0)
    };
    if let Some(position) = parser.and_then(|metadata| metadata.position) {
        line = position.line;
        column = position.column;
    }
    if source.is_empty() {
        source = url::Url::parse(url)
            .map(|mut url| {
                url.set_query(None);
                url.set_fragment(None);
                url.to_string()
            })
            .unwrap_or_else(|_| url.to_string());
    }
    if parser.is_some_and(|metadata| !metadata.owner_window) || kind == "img-src" {
        source.clear();
        line = 0;
        column = 0;
    }
    (source, line, column)
}

fn stack_trace_callsite(scope: &mut v8::PinScope) -> Option<(String, usize, usize)> {
    let trace = v8::StackTrace::current_stack_trace(scope, 32)?;
    for index in 0..trace.get_frame_count() {
        let Some(frame) = trace.get_frame(scope, index) else {
            continue;
        };
        let Some(name) = frame.get_script_name_or_source_url(scope) else {
            continue;
        };
        let name = name.to_rust_string_lossy(scope);
        if name.starts_with("<") || name.is_empty() {
            continue;
        }
        return Some((name, frame.get_line_number(), frame.get_column()));
    }
    None
}

fn emit_csp_record<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    element: v8::Local<'s, v8::Object>,
    ctx: &CspEmitContext<'_>,
    record: &crate::csp::ReportRecord,
) -> bool {
    let sample_units: &[u16] = if record.sample {
        ctx.sample.unwrap_or_default()
    } else {
        &[]
    };
    let metadata_value = serde_json::json!({"documentURI":crate::document_response::report_url(ctx.url),"referrer":ctx.response_metadata.referrer,"blockedURI":ctx.blocked,"violatedDirective":ctx.kind,"effectiveDirective":ctx.kind,"originalPolicy":record.original,"disposition":ctx.disposition,"sourceFile":ctx.source,"statusCode":ctx.response_metadata.status,"lineNumber":ctx.line,"columnNumber":ctx.column,"sample":""});
    let report_payload = metadata_value.clone();
    let bytes = metadata_value
        .to_string()
        .len()
        .saturating_mul(2)
        .saturating_add(sample_units.len().saturating_mul(2))
        .saturating_add(104);
    let Some(metadata) = build_csp_metadata_value(scope, &metadata_value, sample_units) else {
        return false;
    };
    let accepted = call_frame_helper(scope, "queueCspViolation", &[element.into(), metadata])
        .map_or_else(
            || {
                enqueue_csp_bootstrap(
                    scope,
                    context,
                    element,
                    metadata,
                    bytes,
                    ctx.parser.and_then(|m| m.position).map(|p| p.utf16_offset),
                )
            },
            |value| !value.is_false(),
        );
    if !accepted {
        scope.terminate_execution();
        return false;
    }
    send_csp_report(
        scope,
        context,
        ctx.url,
        &record.destination,
        &report_payload,
        sample_units,
    );
    true
}

fn build_csp_metadata_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    metadata: &serde_json::Value,
    sample_units: &[u16],
) -> Option<v8::Local<'s, v8::Value>> {
    let json = v8::String::new(scope, &metadata.to_string())?;
    let parsed = v8::json::parse(scope, json)?;
    let sample = v8::String::new_from_two_byte(scope, sample_units, v8::NewStringType::Normal)?;
    let key = v8::String::new(scope, "sample").unwrap();
    let obj = v8::Local::<v8::Object>::try_from(parsed).unwrap();
    obj.set(scope, key.into(), sample.into());
    Some(obj.into())
}

fn send_csp_report<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    source: &str,
    destination: &crate::csp::ReportDestination,
    metadata: &serde_json::Value,
    sample: &[u16],
) {
    use turbo_surf_core::request_context::{Credentials, Destination, RequestContext, RequestMode};
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return;
    };
    let endpoints = match destination {
        crate::csp::ReportDestination::None => Vec::new(),
        crate::csp::ReportDestination::Legacy(values) => values
            .iter()
            .take(4096)
            .filter_map(|value| url::Url::parse(source).ok()?.join(value).ok())
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .map(|url| crate::csp_reporting::Endpoint {
                url: url.into(),
                modern: false,
                credentials: true,
            })
            .collect(),
        crate::csp::ReportDestination::Group(group) => handle
            .policy
            .borrow()
            .reporting_endpoints
            .get(group)
            .cloned()
            .into_iter()
            .collect(),
    };
    if endpoints.is_empty() {
        return;
    }
    let mut request = RequestContext::resource(source, Destination::Report, RequestMode::NoCors);
    request.credentials = Credentials::SameOrigin;
    request.opaque_origin = window_is_opaque(scope, context);
    request.cookie_site_is_opaque = frame_cookie_site_is_opaque(scope, context);
    request.referrer_policy = handle.policy.borrow().referrer_policy;
    let state_rc = JsRuntime::op_state_from(scope);
    let mut state = state_rc.borrow_mut();
    if !state.has::<BrowserStorage>() {
        state.put(BrowserStorage::default());
    }
    if !state.has::<ReportCookieTargets>() {
        state.put(ReportCookieTargets::default());
    }
    apply_report_cookies(&mut state);
    request.top_level_source = Some(state.borrow::<Base>().0.clone());
    let jar = handle.partition.as_ref().map_or_else(
        || state.borrow::<Jar>().clone(),
        |partition| partition.jar.clone(),
    );
    let target = handle
        .partition
        .as_ref()
        .map_or(0, |partition| u64::from(partition.id));
    state
        .borrow_mut::<ReportCookieTargets>()
        .0
        .insert(target, Rc::downgrade(&jar));
    let reporter = state.borrow::<BrowserStorage>().3.clone();
    for endpoint in endpoints {
        let cookies = jar.borrow().fork_for_request();
        let body = crate::csp_reporting::body(metadata, sample, endpoint.modern);
        reporter.send(crate::csp_reporting::ReportJob {
            endpoint,
            context: request.clone(),
            jar: cookies,
            target,
            client_hints: state.borrow::<ClientHints>().clone(),
            body,
            response_effects: Some(
                state
                    .borrow::<BrowserStorage>()
                    .partition_response_effects(target as u32),
            ),
        });
    }
}

fn queue_csp_violations<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    element: v8::Local<'s, v8::Object>,
    kind: &str,
    blocked: &str,
    disposition: &str,
    records: Vec<crate::csp::ReportRecord>,
) {
    queue_csp_report(
        scope,
        context,
        element,
        CspViolationReport {
            kind,
            blocked,
            disposition,
            records,
            parser: None,
            sample: None,
        },
    );
}

#[op2(fast, reentrant)]
fn op_csp_script<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    element: v8::Local<'s, v8::Object>,
    index: u32,
    #[string] url: &str,
    text: v8::Local<'s, v8::String>,
) -> bool {
    let Some(context) = document.get_creation_context(scope) else {
        return false;
    };
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return true;
    };
    let sample = csp_sample_units(scope, text);
    let text_source = text;
    let text = text.to_rust_string_lossy(scope);
    let nonce = crate::browser_env::node_nonce(scope, element).unwrap_or_default();
    let mut document_policy = handle.policy.borrow_mut();
    document_policy.activate(index as usize);
    configure_csp_code_generation(scope, context, document_policy.current());
    if document_policy.current().has_policy() {
        crate::browser_env::hide_node_nonce(scope, element);
    }
    let insertion = if crate::browser_env::script_state(scope, element)
        .is_some_and(|state| state.parser_inserted)
    {
        crate::csp::ScriptInsertion::Parser
    } else {
        crate::csp::ScriptInsertion::Script
    };
    let trusted_types_required = url.is_empty()
        && insertion == crate::csp::ScriptInsertion::Script
        && (document_policy.current().requires_trusted_types()
            || document_policy.report_only.requires_trusted_types());
    let script = crate::csp::Script {
        url,
        text: &text,
        nonce: &nonce,
        insertion,
    };
    if url.is_empty() {
        let policy = document_policy.current().clone();
        let report_only = document_policy.report_only.clone();
        drop(document_policy);
        let mut allowed = policy.allows_script(&script);
        if allowed && trusted_types_required {
            // Under `require-trusted-types-for 'script'` an inline, non-parser-inserted
            // script's child text content is a TrustedScript sink (sink
            // "HTMLScriptElement text"). The IDL setters (`script.text`, `.textContent`,
            // `.innerText`) are already enforced by the binding, but a `Node.append` /
            // `appendChild` of a plain text node composes the body outside the setter
            // and must still be gated at script preparation (Chrome 156; turbo-surf#122).
            v8::tc_scope!(let tc, scope);
            if crate::browser_env::trusted_type_string(
                tc,
                document,
                text_source.into(),
                "TrustedScript",
                "HTMLScriptElement text",
                "",
            )
            .is_none()
            {
                tc.reset();
                allowed = false;
            }
        }
        queue_csp_report(
            scope,
            context,
            element,
            CspViolationReport {
                kind: "script-src-elem",
                blocked: "inline",
                disposition: "enforce",
                records: policy.script_violations(&script),
                parser: None,
                sample: Some(&sample),
            },
        );
        queue_csp_report(
            scope,
            context,
            element,
            CspViolationReport {
                kind: "script-src-elem",
                blocked: "inline",
                disposition: "report",
                records: report_only.script_violations(&script),
                parser: None,
                sample: Some(&sample),
            },
        );
        allowed
    } else {
        let policy = document_policy.current().clone();
        document_policy.note_element_script(url, insertion);
        drop(document_policy);
        let allowed = policy.allows_script(&script);
        if !allowed {
            let blocked = csp_blocked_url(scope, context, url);
            queue_csp_violations(
                scope,
                context,
                document,
                "script-src-elem",
                &blocked,
                "enforce",
                policy.script_violations(&script),
            );
        }
        allowed
    }
}
fn csp_blocked_url(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    target: &str,
) -> String {
    if let Some(blocked) = crate::csp::network_blocked_uri(target) {
        return blocked;
    }
    if let Ok(mut url) = url::Url::parse(target) {
        url.set_fragment(None);
        if window_origin(scope, context) == url.origin().ascii_serialization() {
            url.to_string()
        } else {
            url.origin().ascii_serialization()
        }
    } else {
        target.to_string()
    }
}
#[op2(fast, reentrant)]
fn op_csp_request<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[string] target: &str,
    #[string] kind: &str,
    #[string] nonce: &str,
) -> bool {
    csp_request(scope, document, target, kind, nonce)
}

fn csp_request<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    target: &str,
    kind: &str,
    nonce: &str,
) -> bool {
    let Some(context) = document.get_creation_context(scope) else {
        return false;
    };
    csp_request_for_context(scope, context, document, target, kind, nonce)
}

fn csp_request_for_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    document: v8::Local<'s, v8::Object>,
    target: &str,
    kind: &str,
    nonce: &str,
) -> bool {
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return true;
    };
    let policy = handle.policy.borrow().active.clone();
    let allowed = policy.allows_request(kind, target, nonce, false);
    let blocked = csp_blocked_url(scope, context, target);
    queue_csp_violations(
        scope,
        context,
        document,
        kind,
        &blocked,
        "enforce",
        policy.request_violations(kind, target, nonce),
    );
    let (report_only, insertion) = {
        let mut document_policy = handle.policy.borrow_mut();
        let insertion = document_policy.take_element_script(kind, target);
        (document_policy.report_only.clone(), insertion)
    };
    queue_csp_violations(
        scope,
        context,
        document,
        kind,
        &blocked,
        "report",
        report_only.request_violations_for(kind, target, nonce, insertion),
    );
    if allowed && kind == "connect-src" {
        // Chrome dispatches pre/post-request report-only events for a fetch, but uploads
        // the identical violation once. Duplicate URI tokens still upload separately.
        let records = report_only
            .request_violations(kind, target, nonce)
            .into_iter()
            .map(|mut record| {
                record.destination = crate::csp::ReportDestination::None;
                record
            })
            .collect();
        queue_csp_violations(scope, context, document, kind, &blocked, "report", records);
    }
    allowed
}

fn authorize_css(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut result: v8::ReturnValue,
) {
    let Some(document) = args.get(0).to_object(scope) else {
        result.set_bool(false);
        return;
    };
    let Some(context) = document.get_creation_context(scope) else {
        result.set_bool(false);
        return;
    };
    let Some(handle) = context.get_slot::<CspHandle>() else {
        result.set_bool(true);
        return;
    };
    let Some(element) = args.get(1).to_object(scope) else {
        result.set_bool(false);
        return;
    };
    let kind = args.get(2).to_rust_string_lossy(scope);
    if kind == "script-src-attr"
        && context
            .get_slot::<FrameSandbox>()
            .is_some_and(|policy| policy.scripts_blocked)
    {
        result.set_bool(false);
        return;
    }
    let sample = v8::Local::<v8::String>::try_from(args.get(3))
        .ok()
        .map(|text| csp_sample_units(scope, text))
        .unwrap_or_default();
    let text = args.get(3).to_rust_string_lossy(scope);
    let initial = args.get(4);
    let mut policy = if initial.is_array() {
        handle.policy.borrow().header.clone()
    } else {
        handle.policy.borrow().current().clone()
    };
    if let Ok(metas) = v8::Local::<v8::Array>::try_from(initial) {
        for index in 0..metas.length() {
            if let Some(value) = metas.get_index(scope, index) {
                policy.add(&value.to_rust_string_lossy(scope));
            }
        }
    }
    let parser = initial.is_array().then(|| CspParserLocation {
        owner_window: crate::browser_env::node_has_window_owner(scope, element),
        position: crate::browser_env::node_parser_position(
            scope,
            element,
            (kind == "style-src-attr").then_some("style"),
        ),
    });
    let nonce = crate::browser_env::node_nonce(scope, element).unwrap_or_default();
    let allowed = policy.allows_inline(&kind, &text, &nonce);
    if policy.has_policy() {
        crate::browser_env::hide_node_nonce(scope, element);
    }
    let target = if parser.is_some_and(|metadata| !metadata.owner_window) {
        document
    } else {
        element
    };
    // turbo-dom-browser-env fires `script-src-attr` twice per content-attribute write
    // (set phase then lazy compile; turbo-dom#380); Chrome 156 emits the violation once
    // per effective disposition, so skip the second emission when the handler text is
    // unchanged for this element/kind pair.
    let dedup_key =
        (kind == "script-src-attr").then(|| (i32::from(element.get_identity_hash()), kind.clone()));
    let suppressed = dedup_key.as_ref().is_some_and(|key| {
        handle
            .inline_attr_reported
            .borrow()
            .get(key)
            .is_some_and(|previous| previous == &text)
    });
    if let Some(key) = dedup_key {
        handle
            .inline_attr_reported
            .borrow_mut()
            .insert(key, text.clone());
    }
    if !suppressed {
        queue_csp_report(
            scope,
            context,
            target,
            CspViolationReport {
                kind: &kind,
                blocked: "inline",
                disposition: "enforce",
                records: policy.inline_violations(&kind, &text, &nonce),
                parser,
                sample: Some(&sample),
            },
        );
        let report_only = handle.policy.borrow().report_only.clone();
        queue_csp_report(
            scope,
            context,
            target,
            CspViolationReport {
                kind: &kind,
                blocked: "inline",
                disposition: "report",
                records: report_only.inline_violations(&kind, &text, &nonce),
                parser,
                sample: Some(&sample),
            },
        );
    }
    result.set_bool(allowed);
}

fn configure_csp_code_generation(
    _scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    policy: &crate::csp::Policy,
) {
    if context
        .get_slot::<private_boundary::Infrastructure>()
        .is_some()
    {
        context.set_allow_generation_from_strings(true);
        return;
    }
    let allowed = policy.allows_eval() && !code_generation::installed(context);
    context.set_allow_generation_from_strings(allowed);
}

fn authorize_trusted_types(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut result: v8::ReturnValue,
) {
    let context = scope.get_current_context();
    let Some(handle) = context.get_slot::<CspHandle>() else {
        result.set_bool(true);
        return;
    };
    let policy = handle.policy.borrow().current().clone();
    let report_only = handle.policy.borrow().report_only.clone();
    let action = args.get(0).to_rust_string_lossy(scope);
    if action == "required" {
        result.set_bool(policy.requires_trusted_types() || report_only.requires_trusted_types());
        return;
    }
    let key = v8::String::new(scope, "turbo-dom.ownership.window-document").unwrap();
    let key = v8::Private::for_api(scope, Some(key));
    let document = context
        .global(scope)
        .get_private(scope, key)
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok());
    let Some(document) = document else {
        result.set_bool(false);
        return;
    };
    let (kind, blocked, sample, name) = if action == "policy" {
        let value = args.get(1).to_rust_string_lossy(scope);
        let duplicate = args.get(2).is_true();
        // invariant: the private turbo-dom factory passes the already-converted DOMString name.
        let value_string = v8::Local::<v8::String>::try_from(args.get(1)).unwrap();
        let sample = crate::browser_env::string_code_units(scope, value_string)
            .into_iter()
            .take(40)
            .collect::<Vec<_>>();
        (
            "trusted-types",
            "trusted-types-policy",
            sample,
            Some((value, duplicate)),
        )
    } else {
        let sink = args.get(2).to_rust_string_lossy(scope);
        // invariant: the private turbo-dom sink check passes the already-converted string.
        let text = v8::Local::<v8::String>::try_from(args.get(3)).unwrap();
        let mut content = crate::browser_env::string_code_units(scope, text);
        if sink == "Function" {
            let source = text.to_rust_string_lossy(scope);
            for prefix in [
                "(function anonymous",
                "(async function anonymous",
                "(function* anonymous",
                "(async function* anonymous",
            ] {
                if source.starts_with(prefix) {
                    content.drain(..prefix.len());
                    break;
                }
            }
        }
        let sample = format!("{sink}|")
            .encode_utf16()
            .chain(content.into_iter().take(40))
            .collect::<Vec<_>>();
        (
            "require-trusted-types-for",
            "trusted-types-sink",
            sample,
            None,
        )
    };
    let name = name
        .as_ref()
        .map(|(name, duplicate)| (name.as_str(), *duplicate));
    let enforced = policy.trusted_type_violations(name);
    let allowed = enforced.is_empty();
    for (disposition, records) in [
        ("enforce", enforced),
        ("report", report_only.trusted_type_violations(name)),
    ] {
        queue_csp_report(
            scope,
            context,
            document,
            CspViolationReport {
                kind,
                blocked,
                disposition,
                records,
                parser: None,
                sample: Some(&sample),
            },
        );
    }
    result.set_bool(allowed);
}

#[op2(reentrant)]
fn op_trusted_type_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    input: v8::Local<'s, v8::Value>,
    #[string] kind: &str,
    #[string] sink: &str,
    #[string] prefix: &str,
) -> v8::Local<'s, v8::Value> {
    crate::browser_env::trusted_type_string(scope, document, input, kind, sink, prefix)
        .map_or_else(|| v8::undefined(scope).into(), Into::into)
}

/// Chrome's code-generation path hands a 40-unit prefix of the source to the CSP
/// report builder, which then strips ASCII whitespace from both ends.
fn csp_eval_sample(units: &[u16]) -> &[u16] {
    let prefix = &units[..units.len().min(40)];
    let whitespace = |unit: &u16| matches!(unit, 9 | 10 | 11 | 12 | 13 | 32);
    let start = prefix
        .iter()
        .position(|unit| !whitespace(unit))
        .unwrap_or(prefix.len());
    let end = prefix
        .iter()
        .rposition(|unit| !whitespace(unit))
        .map_or(start, |index| index + 1);
    &prefix[start..end]
}

fn timer_document_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Context>> {
    let context = document.get_creation_context(scope)?;
    if context.get_slot::<FrameRetired>().is_some()
        || context
            .get_slot::<private_boundary::Infrastructure>()
            .is_some()
    {
        return None;
    }
    context
        .get_slot::<ActiveDocument>()?
        .0
        .to_local(scope)
        .is_some_and(|active| active.strict_equals(document.into()))
        .then_some(context)
}

#[op2(fast, reentrant)]
fn op_timer_code_allowed<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    source: v8::Local<'s, v8::String>,
) -> bool {
    let Some(context) = timer_document_context(scope, document) else {
        return false;
    };
    let Some(handle) = context.get_slot::<CspHandle>() else {
        return false;
    };
    let policy = handle.policy.borrow().current().clone();
    let report_only = handle.policy.borrow().report_only.clone();
    let scope = &mut v8::ContextScope::new(scope, context);
    let units = crate::browser_env::string_code_units(scope, source);
    let sample = csp_eval_sample(&units);
    for (disposition, records) in [
        ("enforce", policy.eval_violations()),
        ("report", report_only.eval_violations()),
    ] {
        queue_csp_report(
            scope,
            context,
            document,
            CspViolationReport {
                kind: "script-src",
                blocked: "eval",
                disposition,
                records,
                parser: None,
                sample: Some(sample),
            },
        );
    }
    policy.allows_eval()
}
/// Bracket a timer-fire callback with turbo-dom's engine-task scope so
/// V8-native dispatches (e.g. `AbortSignal.timeout(0)`) inside the timer
/// get the per-listener microtask checkpoint Chrome runs there. See
/// turbo-dom#484 and surf oracle `abort_signal_any_and_timeout_match_chrome156`.
#[op2(reentrant)]
fn op_engine_task_scope<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: v8::Local<v8::Function>,
) -> v8::Local<'s, v8::Value> {
    turbo_dom_browser_env::engine_task_scope(scope, callback)
        .unwrap_or_else(|| v8::undefined(scope).into())
}

#[op2(reentrant)]
fn op_run_timer_code<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    source: v8::Local<'s, v8::String>,
) -> v8::Local<'s, v8::Value> {
    let Some(context) = timer_document_context(scope, document) else {
        return v8::undefined(scope).into();
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let url = context.get_slot::<FrameDocumentLocation>().map_or_else(
        || {
            JsRuntime::op_state_from(scope)
                .borrow()
                .borrow::<Base>()
                .0
                .clone()
        },
        |value| value.0.clone(),
    );
    let name = v8::String::new(scope, &url).unwrap();
    let origin = v8::ScriptOrigin::new(
        scope,
        name.into(),
        0,
        0,
        false,
        -1,
        None,
        false,
        false,
        false,
        None,
    );
    v8::Script::compile(scope, source, Some(&origin))
        .and_then(|script| script.run(scope))
        .unwrap_or_else(|| v8::undefined(scope).into())
}

fn install_css_authorization(scope: &mut v8::PinScope) -> Result<(), JsErrorBox> {
    let forms_blocked = scope
        .get_current_context()
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.forms_blocked);
    crate::browser_env::set_form_submission_blocked(scope, forms_blocked);
    form_submission::install(scope)?;
    let callback = v8::Function::new(scope, authorize_css)
        .ok_or_else(|| JsErrorBox::generic("native CSS callback initialization interrupted"))?;
    crate::browser_env::install_css_policy(scope, callback);
    let trusted = v8::Function::new(scope, authorize_trusted_types).ok_or_else(|| {
        JsErrorBox::generic("native Trusted Types callback initialization interrupted")
    })?;
    if !crate::browser_env::install_trusted_types_policy(scope, trusted) {
        return Err(JsErrorBox::generic(
            "native Trusted Types authorization initialization interrupted",
        ));
    }
    let context = scope.get_current_context();
    let base = context.get_slot::<CspHandle>().map_or_else(
        || "about:blank".to_string(),
        |handle| {
            let policy = handle.policy.borrow();
            configure_csp_code_generation(scope, context, policy.current());
            policy.header.origin().to_string()
        },
    );
    crate::browser_env::install_inline_event_handlers(scope, callback, &base);
    Ok(())
}

#[op2(fast, reentrant)]
fn op_frame_script_allowed(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
    index: u32,
) -> bool {
    let Some(context) = window.get_creation_context(scope) else {
        return false;
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let index = v8::Integer::new_from_unsigned(scope, index);
    call_frame_helper(scope, "cspFrameScript", &[index.into()])
        .is_some_and(|value| value.boolean_value(scope))
}

#[op2(fast, reentrant)]
fn op_frame_script_event(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
    index: u32,
    success: bool,
) {
    let Some(context) = window.get_creation_context(scope) else {
        return;
    };
    if context.get_slot::<FrameRetired>().is_some()
        || context.get_slot::<FrameContextMarker>().is_none()
    {
        return;
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let index = v8::Integer::new_from_unsigned(scope, index);
    let kind = v8::String::new(scope, if success { "load" } else { "error" }).unwrap();
    call_frame_helper(scope, "fireFrameScript", &[index.into(), kind.into()]);
}
#[op2]
#[string]
fn op_csp_nonce(scope: &mut v8::PinScope, element: v8::Local<v8::Object>) -> String {
    crate::browser_env::node_nonce(scope, element).unwrap_or_default()
}

#[derive(Clone, Default)]
struct ModuleCredentials(Rc<RefCell<std::collections::HashMap<String, ModuleRequest>>>);
#[derive(Clone)]
struct ModuleRequest {
    initiator: Option<v8::Weak<v8::Context>>,
    credentials: Credentials,
    nonce: String,
    integrity: String,
    policy: crate::csp::Policy,
}

fn module_document_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    owner: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    use turbo_dom_browser_env::host_internals as host;
    host::handle_of(scope, owner)
        .ok_or_else(|| JsErrorBox::generic("Native module document required"))?;
    let _document = host::enter_document_of(scope, owner);
    if !host::is_browsing_context() {
        return Err(JsErrorBox::generic("Module document is not active"));
    }
    let context = host::current_document_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Native module document context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("Module document has been retired"));
    }
    Ok(context)
}

#[op2(fast)]
fn op_module_credentials<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    element: v8::Local<'s, v8::Object>,
    #[string] specifier: String,
) -> Result<(), JsErrorBox> {
    let context = module_document_context(scope, element)?;
    let options = context
        .get_slot::<ModuleCredentials>()
        .ok_or_else(|| JsErrorBox::generic("Module context unavailable"))?;
    let request = module_request(scope, element)?;
    options.0.borrow_mut().entry(specifier).or_insert(request);
    Ok(())
}

fn module_request<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    element: v8::Local<'s, v8::Object>,
) -> Result<ModuleRequest, JsErrorBox> {
    let value =
        crate::browser_env::node_attribute(scope, element, "crossorigin").unwrap_or_default();
    let credentials = if value.eq_ignore_ascii_case("use-credentials") {
        Credentials::Include
    } else {
        Credentials::SameOrigin
    };
    let nonce = crate::browser_env::node_nonce(scope, element).unwrap_or_default();
    let integrity =
        crate::browser_env::node_attribute(scope, element, "integrity").unwrap_or_default();
    let context = module_document_context(scope, element)?;
    let policy = context
        .get_slot::<CspHandle>()
        .ok_or_else(|| JsErrorBox::generic("Native module document policy unavailable"))?
        .policy
        .borrow()
        .active
        .clone();
    Ok(ModuleRequest {
        initiator: async_owner::task_initiator(scope),
        credentials,
        nonce,
        integrity,
        policy,
    })
}

#[derive(Clone, Default)]
struct ModuleStages(Rc<RefCell<std::collections::VecDeque<ModuleStage>>>);
struct ModuleStage {
    initiator: Option<v8::Weak<v8::Context>>,
    owner: Option<u64>,
    context: v8::Global<v8::Context>,
    specifier: String,
    ready: bool,
    exception: Option<(v8::Global<v8::Value>, String, u32, u32)>,
}
#[op2(fast)]
fn op_module_staging_enabled() -> bool {
    true
}

#[op2]
#[string]
fn op_inline_module<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    element: v8::Local<'s, v8::Object>,
    code: v8::Local<'s, v8::String>,
    #[string] base: &str,
    #[string] source: String,
) -> Result<String, JsErrorBox> {
    let owner = module_document_context(scope, element)?
        .get_slot::<CspHandle>()
        .ok_or_else(|| JsErrorBox::generic("Native module document owner unavailable"))?
        .id;
    let code_units = crate::browser_env::string_code_units(scope, code);
    let code = String::from_utf16_lossy(&code_units);
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let specifier = format!(
        "{}#ts-inline-module-{}",
        base.split('#').next().unwrap_or(base),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    state.borrow::<InlineModules>().0.borrow_mut().insert(
        specifier.clone(),
        InlineModule {
            owner,
            code,
            code_units: code_units.into(),
            base: base.to_string(),
            source,
        },
    );
    Ok(specifier)
}

impl NetModuleLoader {
    fn inline_module_source(&self, url: &ModuleSpecifier) -> Option<ModuleLoadResponse> {
        let sources = self.inline_sources.0.borrow();
        let source = sources.get(url.as_str())?;
        let result = if source.owner == self.csp.id {
            Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(source.code.clone().into()),
                url,
                None,
            ))
        } else {
            Err(JsErrorBox::type_error(
                "Inline module belongs to another document",
            ))
        };
        Some(ModuleLoadResponse::Sync(result))
    }
}

impl ModuleLoader for NetModuleLoader {
    fn module_source_url(&self, specifier: &str) -> String {
        self.inline_sources
            .0
            .borrow()
            .get(specifier)
            .filter(|source| source.owner == self.csp.id)
            .map(|source| source.source.clone())
            .unwrap_or_else(|| specifier.to_string())
    }

    fn module_source_code_units(&self, specifier: &str) -> Option<std::sync::Arc<[u16]>> {
        self.inline_sources
            .0
            .borrow()
            .get(specifier)
            .filter(|source| source.owner == self.csp.id)
            .map(|source| source.code_units.clone())
    }

    fn module_graph_ready(
        &self,
        scope: &mut v8::PinScope,
        specifier: &str,
        ready: bool,
        exception: Option<v8::Local<v8::Value>>,
    ) {
        let Some(module_stages) = &self.module_stages else {
            return;
        };
        if scope
            .get_current_context()
            .get_slot::<FrameRetired>()
            .is_some()
        {
            return;
        }
        let exception = exception.map(|error| {
            let message = v8::Exception::create_message(scope, error);
            let source = message
                .get_script_resource_name(scope)
                .map(|value| value.to_rust_string_lossy(scope))
                .unwrap_or_default();
            let line = message.get_line_number(scope).unwrap_or(0) as u32;
            let column = u32::try_from(message.get_start_column()).map_or(0, |column| column + 1);
            (v8::Global::new(scope, error), source, line, column)
        });
        let context = scope.get_current_context();
        let owner = auxiliary_pages::top_level_identity(scope, context).map(|id| id.0);
        let context = v8::Global::new(scope, context);
        let initiator = self
            .credentials
            .0
            .borrow()
            .get(specifier)
            .and_then(|request| request.initiator.clone());
        module_stages.0.borrow_mut().push_back(ModuleStage {
            initiator,
            owner,
            context,
            specifier: specifier.to_string(),
            ready,
            exception,
        });
    }

    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        _kind: ResolutionKind,
    ) -> ModuleResolveResponse {
        // Resolve against the referrer; fall back to the page base for the entry module.
        let referrer = if referrer.is_empty() || referrer == "." {
            &self.base
        } else {
            referrer
        };
        let sources = self.inline_sources.0.borrow();
        let referrer = sources
            .get(referrer)
            .filter(|source| source.owner == self.csp.id)
            .map(|source| source.base.as_str())
            .unwrap_or(referrer);
        let resolved =
            resolve_import(specifier, referrer).map_err(|e| JsErrorBox::generic(e.to_string()))?;
        if matches!(resolved.scheme(), "http" | "https") {
            turbo_surf_core::network_policy::check(resolved.as_str())
                .map_err(JsErrorBox::generic)?;
        }
        Ok(resolved)
    }

    fn load(
        &self,
        module_specifier: &ModuleSpecifier,
        maybe_referrer: Option<&ModuleLoadReferrer>,
        _options: ModuleLoadOptions,
    ) -> ModuleLoadResponse {
        let url = module_specifier.clone();
        if let Some(inline) = self.inline_module_source(&url) {
            return inline;
        }
        let credentials = {
            let mut options = self.credentials.0.borrow_mut();
            let mut inherited = maybe_referrer
                .and_then(|referrer| options.get(referrer.specifier.as_str()).cloned())
                .unwrap_or_else(|| ModuleRequest {
                    initiator: None,
                    credentials: Credentials::SameOrigin,
                    nonce: String::new(),
                    integrity: String::new(),
                    policy: self.csp.policy.borrow().active.clone(),
                });
            // A script element's integrity covers its entry response, not the
            // bytes of every module imported by that entry.
            inherited.integrity.clear();
            options.entry(url.to_string()).or_insert(inherited).clone()
        };
        let download = self
            .csp
            .module_preloads
            .take(url.as_str(), &credentials)
            .unwrap_or_else(|| self.fetch_module(url, credentials.clone()));
        let options = self.credentials.clone();
        ModuleLoadResponse::Async(Box::pin(async move {
            let mut source = download.await?;
            if let Some(final_url) = source.cheap_copy_module_url_found() {
                options
                    .0
                    .borrow_mut()
                    .entry(final_url.to_string())
                    .or_insert(credentials);
            }
            Ok(source)
        }))
    }
}

impl NetModuleLoader {
    fn fetch_module(
        &self,
        url: ModuleSpecifier,
        credentials: ModuleRequest,
    ) -> module_preloads::Download {
        let max_resource_bytes = self.max_resource_bytes;
        let jar = self.jar.clone();
        let ua = self.ua.clone();
        let base = self.source.clone();
        let top_level_source = self.top_level_source.clone();
        let cookie_site_is_opaque = self.origins.cookie_site_opaque.get();
        let opaque_origin = self.origins.opaque.get();
        let client_hints = self.client_hints.clone();
        let http_cache = self.http_cache.clone();
        let storage_effects = self.storage_effects.clone();
        let auth_credentials = self
            .emulation
            .read()
            .ok()
            .and_then(|options| options.http_credentials.clone());
        let context_headers = self
            .emulation
            .read()
            .map(|options| options.request_headers(Default::default()))
            .unwrap_or_default();
        let cache_partition = http_cache_partition(
            &self.top_level_source,
            &self.source,
            self.csp
                .partition
                .as_ref()
                .map_or(0, |partition| partition.id),
            if opaque_origin { self.csp.id } else { 0 },
        );
        let blob_store = self.blob_store.clone();
        let blob_key = self.worker_blob_key.clone().unwrap_or_else(|| {
            blob_urls::module_key(
                &self.source,
                &self.top_level_source,
                opaque_origin,
                &self.csp,
            )
        });
        let activity = self.network.0.borrow().begin_context_request(self.csp.id);
        Box::pin(async move {
            let _activity = activity;
            let mut local = jar.borrow().fork_for_request();
            let mut headers = context_headers;
            if !ua.is_empty() {
                headers.insert("user-agent".to_string(), ua);
            }
            let mut context =
                RequestContext::resource(&base, Destination::Script, RequestMode::Cors);
            context.opaque_origin = opaque_origin;
            context.top_level_source = Some(top_level_source);
            context.cookie_site_is_opaque = cookie_site_is_opaque;
            context.credentials = credentials.credentials;
            let allowed = |target: &str, redirected: bool| {
                credentials.policy.allows_request(
                    "script-src-elem",
                    target,
                    &credentials.nonce,
                    redirected,
                )
            };
            let response = crate::script_fetch::fetch(
                url.as_str(),
                context,
                headers,
                &client_hints,
                &mut local,
                crate::script_fetch::ScriptPolicies {
                    http_credentials: auth_credentials.as_ref(),
                    max_bytes: max_resource_bytes,
                    http_cache: Some(&http_cache),
                    response_side_effects: Some(storage_effects.as_ref()),
                    cache_partition: &cache_partition,
                    request: Some(&allowed),
                    blob: Some(&|url| blob_store.lookup(url, &blob_key)),
                    ..Default::default()
                },
                &credentials.integrity,
            )
            .await;
            jar.borrow_mut().merge_request_changes(local);
            let r = response
                .map_err(|error| JsErrorBox::type_error(format!("module fetch {url}: {error}")))?
                .response;
            if !(200..300).contains(&r.status) {
                return Err(JsErrorBox::type_error(format!(
                    "module fetch {url}: HTTP {}",
                    r.status
                )));
            }
            let mime = r
                .content_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !matches!(
                mime.as_str(),
                "application/javascript"
                    | "text/javascript"
                    | "application/ecmascript"
                    | "text/ecmascript"
                    | "application/x-javascript"
                    | "application/x-ecmascript"
                    | "text/jscript"
                    | "text/livescript"
                    | "text/javascript1.0"
                    | "text/javascript1.1"
                    | "text/javascript1.2"
                    | "text/javascript1.3"
                    | "text/javascript1.4"
                    | "text/javascript1.5"
                    | "text/x-javascript"
                    | "text/x-ecmascript"
            ) {
                return Err(JsErrorBox::type_error(format!(
                    "module fetch {url}: unsupported JavaScript MIME type {mime}"
                )));
            }
            let final_url = ModuleSpecifier::parse(&r.final_url)
                .map_err(|error| JsErrorBox::generic(error.to_string()))?;
            Ok(ModuleSource::new_with_redirect(
                ModuleType::JavaScript,
                ModuleSourceCode::String(r.html.into()),
                &url,
                &final_url,
                None,
            ))
        })
    }
}

/// Page base URL (the `location.href`): the base for relative `fetch` and the
/// scope for the `document.cookie` bridge. Stored in op state.
struct Base(String);
#[derive(Default)]
struct ResponseHeaders(Vec<(String, String)>);

/// Shared cookie jar backing `document.cookie` (and page `fetch`). Stored in op
/// state behind `Rc<RefCell<…>>` since ops borrow it across the isolate.
type Jar = Rc<RefCell<CookieJar>>;

/// Custom User-Agent for this page: drives `navigator.userAgent` and the page-fetch
/// `User-Agent` header. Empty = the engine default. Stored in op state.
struct Ua(String);

/// `fetch` result marshaled back to JS as a `Response`-like object.
#[derive(Default, serde::Serialize)]
struct FetchOut {
    #[serde(skip_serializing)]
    raw_headers: Vec<(String, String)>,
    status_text: String,
    stream_id: u32,
    aborted: bool,
    nosniff: bool,
    integrity_blocked: bool,
    script_errors_muted: bool,
    response_received: bool,
    policy_blocked: bool,
    host_policy_blocked: bool,
    cross_origin: bool,
    body_bytes: Vec<u8>,
    headers: Vec<(String, String)>,
    redirected: bool,
    status: u16,
    ok: bool,
    body: String,
    content_type: String,
    frame_document: u32,
    frame_script: u32,
    final_url: String,
}

type NetworkLog = crate::NetworkEventLog;
#[derive(Clone)]
struct ModuleNetworkLog(Rc<RefCell<NetworkLog>>);

#[op2(reentrant)]
fn op_page_diagnostic(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    owner: v8::Local<v8::Object>,
    #[serde] mut entry: serde_json::Value,
) {
    let Some(context) = owner.get_creation_context(scope) else {
        return;
    };
    if context.get_slot::<FrameRetired>().is_some() {
        return;
    }
    entry["context"] = serde_json::json!({"frame":request_frame_metadata(scope, context, None)});
    state.borrow::<NetworkLog>().push(entry);
}

#[op2(reentrant)]
fn op_console_message(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    owner: v8::Local<v8::Object>,
    #[serde] mut entry: serde_json::Value,
) {
    let Some(context) = owner.get_creation_context(scope) else {
        return;
    };
    if context.get_slot::<FrameRetired>().is_some() {
        return;
    }
    entry["context"] = serde_json::json!({"frame":request_frame_metadata(scope, context, None)});
    let log = state.borrow::<NetworkLog>().clone();
    log.push(entry);
    for id in log.take_disposals() {
        crate::remote_handles::dispose(scope, id);
    }
}

#[op2(fast, reentrant)]
fn op_page_lifecycle(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    #[string] phase: &str,
) {
    if let Some(context) = document.get_creation_context(scope) {
        auxiliary_pages::lifecycle(scope, context, phase);
    }
}

// Classic scripts are scheduled onto the host pump. Executing inside a JS eval
// or a synchronous op retains the dispatcher's frames in page Error stacks.
struct ClassicScriptJob {
    resolver: v8::Global<v8::PromiseResolver>,
    source: String,
    code: Vec<u16>,
    context: v8::Global<v8::Context>,
    waiter_context: v8::Global<v8::Context>,
    document: v8::Global<v8::Object>,
    muted_errors: bool,
    element: Option<v8::Global<v8::Object>>,
}

#[derive(Default)]
struct ClassicScripts {
    html: String,
    used_inline_offsets: std::collections::BTreeSet<usize>,
    jobs: std::collections::VecDeque<ClassicScriptJob>,
}

#[op2(reentrant)]
fn op_queue_classic_script<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    window: v8::Local<'s, v8::Object>,
    code: v8::Local<'s, v8::String>,
    #[string] source: String,
    inline: bool,
    muted_errors: bool,
    element: v8::Local<'s, v8::Object>,
    in_shadow_tree: bool,
) -> Result<v8::Local<'s, v8::Promise>, JsErrorBox> {
    let code_units = crate::browser_env::string_code_units(scope, code);
    let code = String::from_utf16_lossy(&code_units);
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("script context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("iframe document has been replaced"));
    }
    if context
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.scripts_blocked)
    {
        return Err(JsErrorBox::generic(
            "script execution is blocked by the iframe sandbox",
        ));
    }
    let caller = scope.get_entered_or_microtask_context();
    if !caller
        .get_security_token(scope)
        .strict_equals(context.get_security_token(scope))
    {
        return Err(JsErrorBox::generic("script context is not same-origin"));
    }
    let caller = v8::Global::new(scope, caller);
    let caller_context = v8::Local::new(scope, &caller);
    let scope = &mut v8::ContextScope::new(scope, caller_context);
    let resolver = v8::PromiseResolver::new(scope)
        .ok_or_else(|| JsErrorBox::generic("script completion allocation failed"))?;
    let promise = resolver.get_promise(scope);
    let element = (!in_shadow_tree).then(|| v8::Global::new(scope, element));
    let context = v8::Global::new(scope, context);
    let queue = state.borrow_mut::<ClassicScripts>();
    let located = if inline && !code.is_empty() {
        if let Some((start, _)) = queue
            .html
            .match_indices(&code)
            .find(|(offset, _)| !queue.used_inline_offsets.contains(offset))
        {
            queue.used_inline_offsets.insert(start);
            let prefix = &queue.html[..start];
            let lines = prefix.bytes().filter(|b| *b == b'\n').count();
            let column = prefix
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .encode_utf16()
                .count();
            let mut located = vec![10; lines];
            located.extend(std::iter::repeat_n(32, column));
            located.extend(code_units);
            located
        } else {
            code_units
        }
    } else {
        code_units
    };
    queue.jobs.push_back(ClassicScriptJob {
        resolver: v8::Global::new(scope, resolver),
        source,
        code: located,
        context,
        waiter_context: caller,
        document: v8::Global::new(scope, window),
        muted_errors,
        element,
    });
    Ok(promise)
}

pub(crate) fn cookie_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

// `document.cookie` getter: cookies applicable to the page's base URL.
#[op2]
#[string]
fn op_cookie_get(state: &mut OpState) -> String {
    apply_report_cookies(state);
    let base = state.borrow::<Base>().0.clone();
    state
        .borrow::<Jar>()
        .borrow()
        .document_cookie(&base, cookie_now())
}

// The custom User-Agent (empty if none) — `navigator.userAgent` reads this.
#[op2]
#[string]
fn op_user_agent(state: &mut OpState) -> String {
    state.borrow::<Ua>().0.clone()
}

// Process-global fingerprint overrides (a JSON object). Read by ENV_BOOTSTRAP to
// override the default Chrome navigator fields at runtime. Empty `{}` = all
// defaults. Process-global (like the napi shared client) — one render process is
// effectively one session; set it before rendering.
static FINGERPRINT_OVERRIDES: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Override the render-tier navigator fields at runtime with a JSON object, e.g.
/// `{"platform":"Win32","hardwareConcurrency":16,"languages":["en-GB","en"],
/// "screen":{"width":2560,"height":1440},"userAgent":"…"}`. Unset keys keep their
/// current configured Chrome release defaults. Pass `"{}"` (or `""`) to reset to defaults.
pub fn set_fingerprint(overrides_json: &str) {
    if let Ok(mut g) = FINGERPRINT_OVERRIDES.write() {
        *g = overrides_json.to_string();
    }
}

// The fingerprint-override JSON (or "{}" when unset) — ENV_BOOTSTRAP merges it.
#[op2]
#[string]
fn op_fingerprint(state: &mut OpState) -> String {
    let profile = turbo_surf_core::fingerprint::default_profile();
    let mut defaults = serde_json::json!({
        "fullVersion": profile.full_version,
        "defaultMajor": profile.chrome_major,
        "defaultUserAgent": profile.user_agent,
        "architecture": profile.architecture(),
        "platformVersion": profile.platform_version(),
    });
    if let Some(serde_json::Value::Object(overrides)) = FINGERPRINT_OVERRIDES
        .read()
        .ok()
        .and_then(|g| serde_json::from_str::<serde_json::Value>(&g).ok())
    {
        defaults.as_object_mut().unwrap().extend(overrides);
    }
    if let Some(locale) = state.borrow::<BrowserStorage>().emulation().locale {
        defaults["languages"] = serde_json::json!([locale]);
        defaults["locale"] = serde_json::json!(locale);
    }
    defaults.to_string()
}

#[op2]
#[string]
fn op_browser_brands(major: u32, #[string] version: &str, full: bool) -> String {
    let major = u16::try_from(major).unwrap_or(turbo_surf_core::browser::DEFAULT_MAJOR);
    serde_json::to_string(&turbo_surf_core::fingerprint::brand_versions(
        major, version, full,
    ))
    .unwrap_or_else(|_| "[]".into())
}

#[op2(fast)]
fn op_browser_device_memory(major: u32) -> u32 {
    let major = u16::try_from(major).unwrap_or(turbo_surf_core::browser::DEFAULT_MAJOR);
    u32::from(turbo_surf_core::browser::release(major).default_device_memory)
}

// Process-global text-measurement hook. The render crate has no font/layout stack, so the host
// (napi/mcp, which own turbo-dom-raster) injects a real advance-width measurer. ENV_BOOTSTRAP's
// offsetWidth/offsetHeight read it so a font-detection probe sees per-family metric differences a
// no-layout DOM otherwise can't produce. Same host-injection pattern as `set_fingerprint`.
type MeasureFn = Box<dyn Fn(&str, &str, f64) -> (f64, f64) + Send + Sync>;
static MEASURE_TEXT: std::sync::RwLock<Option<MeasureFn>> = std::sync::RwLock::new(None);

/// Install the host's text measurer: `(text, css_font_family, font_size_px) -> (width_px, height_px)`.
/// Injected once at startup by the crate that owns the font/layout engine (raster). Until set,
/// `offsetWidth`/`offsetHeight` report 0 (a standalone render isolate has no fonts).
pub fn set_measure_fn(f: MeasureFn) {
    if let Ok(mut g) = MEASURE_TEXT.write() {
        *g = Some(f);
    }
}

// Measure text advance for offsetWidth/offsetHeight. Returns JSON `[width,height]`, or `null` when
// no host measurer is installed. Never throws across the boundary.
#[op2]
#[string]
fn op_measure_text(#[string] text: &str, #[string] family: &str, size: f64) -> String {
    match MEASURE_TEXT
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|f| f(text, family, size)))
    {
        Some((w, h)) => format!("[{w},{h}]"),
        None => "null".to_string(),
    }
}

// Real monotonic high-resolution clock (sub-millisecond), for `performance.now()`. deno_core
// gives no wall-independent monotonic time to the isolate, so the JS clock fell back to
// `Date.now()` (1ms grid) + a synthetic creep — which flatlines under a tight read loop (a timing
// tell: a real browser's performance.now advances on a ~sub-µs hardware clock). This returns ms
// since a process-fixed `Instant`, so consecutive reads show real sub-ms deltas like Chrome.
#[op2(fast)]
fn op_now_perf() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

// The performance origin needs the actual fractional wall epoch, independently
// of Date's integer-millisecond representation and the virtual timer clock.
#[op2(fast)]
fn op_now_epoch() -> Result<f64, JsErrorBox> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64() * 1000.0)
        .map_err(|error| JsErrorBox::generic(error.to_string()))
}

#[op2(fast)]
fn op_raster_rgba_available() -> bool {
    RASTER_RGBA.read().is_ok_and(|raster| raster.is_some())
}

// Host canvas rasterizer: replay a 2D draw list into real PNG bytes. Same injection
// pattern as `set_measure_fn` — the crate that owns the raster/paint engine installs it,
// so the render crate keeps no tiny-skia/font dep (matters for the PyO3 wheel build). Until
// set, `toDataURL` keeps the binding's synthetic behavior.
type RasterFn = Box<dyn Fn(u32, u32, &str) -> Option<Vec<u8>> + Send + Sync>;
static RASTER_PNG: std::sync::RwLock<Option<RasterFn>> = std::sync::RwLock::new(None);

/// Install the host's canvas rasterizer: `(width, height, ops_json) -> PNG bytes`.
/// `ops_json` is the recorded 2D display list (the binding's `ctx._ops`). Injected once at
/// startup by the crate that owns the raster engine (raster). Until set, `toDataURL` returns
/// the binding's synthetic blob.
pub fn set_raster_fn(f: RasterFn) {
    if let Ok(mut g) = RASTER_PNG.write() {
        *g = Some(f);
    }
}

// Rasterize a canvas draw list to a base64 PNG (no `data:` prefix), or "" when no host
// rasterizer is installed (the JS override then falls back to the binding's blob). Never
// throws across the boundary.
#[op2]
#[string]
fn op_raster_png(width: u32, height: u32, #[string] ops_json: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    match RASTER_PNG
        .read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|f| f(width, height, ops_json)))
    {
        Some(bytes) => STANDARD.encode(bytes),
        None => String::new(),
    }
}

// Same rasterizer, RAW straight-alpha RGBA output (not PNG) — for getImageData, which returns
// pixels with no encoder in the loop. So `fillRect(red); getImageData(...)` reads back the actual
// rendered red (the binding's synthetic getImageData returned unrelated bytes — a broken-canvas
// tell). Raw pixels also mean solids/shapes match a real browser exactly (no PNG-encoder variance).
static RASTER_RGBA: std::sync::RwLock<Option<RasterFn>> = std::sync::RwLock::new(None);

/// Install the host's raw-RGBA canvas rasterizer: `(width, height, ops_json) -> RGBA8 bytes`
/// (straight alpha, top-left origin, tightly packed). Until set, getImageData keeps the binding's
/// behavior.
pub fn set_raster_rgba_fn(f: RasterFn) {
    if let Ok(mut g) = RASTER_RGBA.write() {
        *g = Some(f);
    }
}

#[op2]
#[string]
fn op_raster_rgba(width: u32, height: u32, #[string] ops_json: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    match RASTER_RGBA
        .read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|f| f(width, height, ops_json)))
    {
        Some(bytes) => STANDARD.encode(bytes),
        None => String::new(),
    }
}

// Host WebGL executor: run a recorded WebGL call batch on the real GPU and return the
// framebuffer RGBA. Same injection pattern as the rasterizer; installed by the crate that owns
// the wgpu backend (raster, `gpu-metal`). Until set, WebGL readback keeps the synthetic stub.
type WebglFn = Box<dyn Fn(u32, u32, &str) -> Option<Vec<u8>> + Send + Sync>;
static WEBGL_EXEC: std::sync::RwLock<Option<WebglFn>> = std::sync::RwLock::new(None);

/// Install the host's WebGL→GPU executor: `(width, height, calls_json) -> RGBA8 bytes`.
/// `calls_json` is the batch the render tier records live off a page's `gl.*` calls (with real
/// buffer bytes + shader source). Until set, the isolate's WebGL `readPixels` stays synthetic.
pub fn set_webgl_fn(f: WebglFn) {
    if let Ok(mut g) = WEBGL_EXEC.write() {
        *g = Some(f);
    }
}

type WebglMetadataFn = Box<dyn Fn() -> Option<String> + Send + Sync>;
static WEBGL_METADATA: std::sync::RwLock<Option<WebglMetadataFn>> = std::sync::RwLock::new(None);

/// Install metadata from the same adapter that executes WebGL batches.
/// The callback is lazy, so a process without a render request need not open a GPU.
pub fn set_webgl_metadata_fn(f: WebglMetadataFn) {
    if let Ok(mut metadata) = WEBGL_METADATA.write() {
        *metadata = Some(f);
    }
}

#[op2]
#[string]
fn op_webgl_metadata() -> String {
    WEBGL_METADATA
        .read()
        .ok()
        .and_then(|m| m.as_ref().and_then(|f| f()))
        .unwrap_or_else(|| "{}".to_string())
}

// Execute a recorded WebGL batch → base64 RGBA8 (full framebuffer, top-left origin), or "" when
// no host executor is installed (the JS override then keeps its synthetic readback). The JS side
// slices the caller's requested rect out of the returned framebuffer. Never throws.
#[op2]
#[string]
fn op_webgl_readback(width: u32, height: u32, #[string] calls_json: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    match WEBGL_EXEC
        .read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|f| f(width, height, calls_json)))
    {
        Some(bytes) => STANDARD.encode(bytes),
        None => String::new(),
    }
}

// Whether a host WebGL executor is installed. The op itself is always registered, so the JS
// recorder can't infer presence from `typeof op`; it checks this so it only overrides the WebGL
// context when a GPU backend exists (else the binding's synthetic context is left untouched).
#[op2(fast)]
fn op_webgl_available() -> bool {
    WEBGL_EXEC.read().map(|g| g.is_some()).unwrap_or(false)
}

// URL parsing and component mutation use the native WHATWG URL implementation.
#[op2]
#[serde]
fn op_surf_url_parse(
    #[string] input: &str,
    #[string] base: &str,
) -> Result<serde_json::Value, JsErrorBox> {
    let url = if base.is_empty() {
        ModuleSpecifier::parse(input)
    } else {
        ModuleSpecifier::parse(base).and_then(|base| base.join(input))
    }
    .map_err(|_| JsErrorBox::type_error("Invalid URL"))?;
    Ok(serde_json::json!({
        "href":url.as_str(), "origin":url.origin().ascii_serialization(),
        "protocol":format!("{}:",url.scheme()), "username":url.username(),
        "password":url.password().unwrap_or(""), "hostname":url.host_str().unwrap_or(""),
        "port":url.port().map(|p|p.to_string()).unwrap_or_default(),
        "pathname":url.path(), "search":url::quirks::search(&url),
        "hash":url::quirks::hash(&url),
        "host":url[url::Position::BeforeHost..url::Position::AfterPort].to_string(),
    }))
}
#[op2]
#[string]
fn op_url_update(
    #[string] input: &str,
    #[string] key: &str,
    #[string] value: &str,
) -> Result<String, JsErrorBox> {
    let mut url =
        ModuleSpecifier::parse(input).map_err(|_| JsErrorBox::type_error("Invalid URL"))?;
    // Web-IDL setters silently ignore invalid component values.
    match key {
        "protocol" => {
            let _ = url::quirks::set_protocol(&mut url, value);
        }
        "username" => {
            let _ = url::quirks::set_username(&mut url, value);
        }
        "password" => {
            let _ = url::quirks::set_password(&mut url, value);
        }
        "hostname" => {
            let _ = url::quirks::set_hostname(&mut url, value);
        }
        "host" => {
            let _ = url::quirks::set_host(&mut url, value);
        }
        "port" => {
            let _ = url::quirks::set_port(&mut url, value);
        }
        "pathname" => url::quirks::set_pathname(&mut url, value),
        "search" => url::quirks::set_search(&mut url, value),
        "hash" => url::quirks::set_hash(&mut url, value),
        _ => {}
    }
    Ok(url.into())
}

#[op2]
#[serde]
fn op_url_params_parse(#[string] input: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(input.as_bytes())
        .into_owned()
        .collect()
}
#[op2]
#[string]
fn op_url_params_serialize(#[string] input: &str) -> Result<String, JsErrorBox> {
    let pairs: Vec<(String, String)> = serde_json::from_str(input)
        .map_err(|_| JsErrorBox::type_error("Invalid search parameters"))?;
    Ok(url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish())
}

#[op2]
#[serde]
fn op_heap_statistics(scope: &mut v8::PinScope) -> serde_json::Value {
    let heap = scope.get_heap_statistics();
    serde_json::json!({"jsHeapSizeLimit": heap.heap_size_limit(), "totalJSHeapSize":heap.total_heap_size(), "usedJSHeapSize":heap.used_heap_size()})
}

struct TextDecoderSlot {
    encoding: &'static encoding_rs::Encoding,
    decoder: Option<encoding_rs::Decoder>,
    fatal: bool,
    ignore_bom: bool,
}
#[derive(Default)]
struct TextDecoders {
    next: u32,
    slots: std::collections::HashMap<u32, TextDecoderSlot>,
}
#[op2]
#[serde]
fn op_text_decoder_new(
    state: &mut OpState,
    #[string] label: &str,
    fatal: bool,
    ignore_bom: bool,
) -> Result<serde_json::Value, JsErrorBox> {
    let encoding = encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())
        .ok_or_else(|| JsErrorBox::range_error("Unsupported encoding"))?;
    if !state.has::<TextDecoders>() {
        state.put(TextDecoders::default());
    }
    let collection = state.borrow_mut::<TextDecoders>();
    collection.next = collection
        .next
        .checked_add(1)
        .ok_or_else(|| JsErrorBox::range_error("Too many decoders"))?;
    let id = collection.next;
    collection.slots.insert(
        id,
        TextDecoderSlot {
            encoding,
            decoder: None,
            fatal,
            ignore_bom,
        },
    );
    Ok(serde_json::json!({"id":id,"encoding":encoding.name().to_ascii_lowercase()}))
}
#[op2]
#[string]
fn op_text_decode(
    state: &mut OpState,
    id: u32,
    #[buffer] input: &[u8],
    stream: bool,
) -> Result<String, JsErrorBox> {
    let slot = state
        .borrow_mut::<TextDecoders>()
        .slots
        .get_mut(&id)
        .ok_or_else(|| JsErrorBox::type_error("Invalid decoder"))?;
    let mut decoder = slot.decoder.take().unwrap_or_else(|| {
        if slot.ignore_bom {
            slot.encoding.new_decoder_without_bom_handling()
        } else {
            slot.encoding.new_decoder_with_bom_removal()
        }
    });
    let capacity = input
        .len()
        .checked_mul(4)
        .and_then(|size| size.checked_add(32))
        .ok_or_else(|| JsErrorBox::range_error("Input too large"))?;
    let mut output = String::with_capacity(capacity);
    if slot.fatal {
        let (result, read) =
            decoder.decode_to_string_without_replacement(input, &mut output, !stream);
        if matches!(result, encoding_rs::DecoderResult::Malformed(_, _)) {
            return Err(JsErrorBox::type_error("Encoded data is not valid"));
        }
        if read != input.len() || matches!(result, encoding_rs::DecoderResult::OutputFull) {
            return Err(JsErrorBox::range_error("Decoder output exceeded capacity"));
        }
    } else {
        let (result, read, _) = decoder.decode_to_string(input, &mut output, !stream);
        if read != input.len() || matches!(result, encoding_rs::CoderResult::OutputFull) {
            return Err(JsErrorBox::range_error("Decoder output exceeded capacity"));
        }
    }
    if stream {
        slot.decoder = Some(decoder);
    }
    Ok(output)
}
#[op2(fast)]
fn op_text_decoder_drop(state: &mut OpState, id: u32) {
    if state.has::<TextDecoders>() {
        state.borrow_mut::<TextDecoders>().slots.remove(&id);
    }
}
#[op2]
#[buffer]
fn op_text_encode(#[string] input: &str) -> Vec<u8> {
    input.as_bytes().to_vec()
}

#[op2(fast)]
fn op_random_fill(#[buffer] output: &mut [u8]) -> Result<(), JsErrorBox> {
    getrandom::fill(output).map_err(|error| JsErrorBox::generic(error.to_string()))
}

// `document.cookie` setter: ingest a `name=value; attrs` line against the base.
#[op2(fast)]
fn op_cookie_set(state: &mut OpState, #[string] line: &str) {
    apply_report_cookies(state);
    let base = state.borrow::<Base>().0.clone();
    state
        .borrow::<Jar>()
        .borrow_mut()
        .set_from_document(&base, line, cookie_now());
}

// `fetch(url)` over the tier-1 net stack. Relative URLs resolve against the
// page base. Transport/parse failures return a native failure record; the
// captured fetch wrapper rejects with TypeError before exposing a Response.
#[op2]
#[serde]
async fn op_fetch(
    state: Rc<RefCell<OpState>>,
    #[string] url: String,
    #[string] init_json: String,
) -> FetchOut {
    page_fetch(state, url, init_json).await
}
// The fetch itself, shared with synchronous XMLHttpRequest (sync_xhr.rs).
/// Inputs for [`try_scheme_fetch`].
struct TryScheme<'a> {
    state: &'a Rc<RefCell<OpState>>,
    target: &'a str,
    source: &'a str,
    init: &'a serde_json::Value,
    method: Option<&'a str>,
    headers: &'a std::collections::BTreeMap<String, String>,
    destination: Destination,
    partition: &'a Option<Rc<CredentiallessPartition>>,
    referrer_policy: turbo_surf_core::referrer_policy::ReferrerPolicy,
    iframe: bool,
    scheme_fetch: bool,
}

/// Handle a blob: / data: URL before any real network traffic. Returns `None`
/// when the target is an ordinary http(s) URL and the caller should proceed.
fn try_scheme_fetch(args: TryScheme<'_>) -> Option<FetchOut> {
    let TryScheme {
        state,
        target,
        source,
        init,
        method,
        headers,
        destination,
        partition,
        referrer_policy,
        iframe,
        scheme_fetch,
    } = args;
    let frame = iframe.then(|| blob_urls::frame(partition.clone(), source, referrer_policy));
    let blob = blob_urls::Load {
        target,
        init,
        method,
        headers,
        destination,
    };
    if let Some(out) = blob_urls::scheme_load(state, blob, frame) {
        return Some(out);
    }
    if target.starts_with("data:") && scheme_fetch {
        return Some(blob_urls::fetch_data(target));
    }
    if target.starts_with("data:") && iframe {
        return Some(handle_data_iframe_fetch(
            state,
            target,
            source,
            referrer_policy,
            partition,
        ));
    }
    None
}

/// True when the initiating document's CSP or active mixed-content policy
/// refuses to send this request before it ever reaches the network.
fn fetch_request_blocked_by_policy(
    policy: &crate::csp::Policy,
    directive: &str,
    target: &str,
    nonce: &str,
    source: &str,
) -> bool {
    !policy.allows_request(directive, target, nonce, false)
        || !crate::resource_policy::active_mixed_content_allowed(source, target)
}

/// True when `mode: "same-origin"` refuses this hop — either the initiator is
/// an opaque origin or the target lives on another origin.
fn same_origin_mode_blocks(
    mode: RequestMode,
    context: &RequestContext,
    source: &str,
    target: &str,
) -> bool {
    mode == RequestMode::SameOrigin
        && (context.opaque_origin || !turbo_surf_core::request_context::same_origin(source, target))
}

/// True when the fetch init bag asks for a streaming body (no destination, no
/// SRI, `stream: true`).
fn is_streaming_fetch(destination: Destination, integrity: &str, init: &serde_json::Value) -> bool {
    destination == Destination::Empty
        && integrity.is_empty()
        && init.get("stream").and_then(|value| value.as_bool()) == Some(true)
}

/// Evaluate the response-policy for one hop: record where the response came
/// from and its referrer, update the shared crossed-origin flag, and refuse
/// the response when the embedder or CORS policy rejects it.
#[allow(clippy::too_many_arguments)]
fn evaluate_response_policy(
    context: &RequestContext,
    target: &str,
    headers: &[(String, String)],
    embedder_policy: crate::resource_policy::EmbedderPolicy,
    response_received: &std::sync::atomic::AtomicBool,
    response_referrer: &std::sync::Mutex<String>,
    response_location: &std::sync::Mutex<String>,
    crossed_origin: &std::sync::atomic::AtomicBool,
) -> bool {
    response_received.store(true, std::sync::atomic::Ordering::Relaxed);
    *response_location.lock().unwrap() = target.to_string();
    *response_referrer.lock().unwrap() = context
        .source
        .as_deref()
        .and_then(|source| {
            context
                .referrer_policy
                .referrer(context.referrer.as_deref().unwrap_or(source), target)
        })
        .unwrap_or_default();
    let cross = context.opaque_origin
        || context.origin_tainted
        || !context
            .source
            .as_deref()
            .is_some_and(|source| turbo_surf_core::request_context::same_origin(source, target));
    crossed_origin.fetch_or(cross, std::sync::atomic::Ordering::Relaxed);
    crate::resource_policy::embedder_allowed(embedder_policy, context, target, headers)
        && (context.mode != RequestMode::Cors
            || !cross
            || crate::fetch_cors::allowed(context, headers))
}

/// Parsed body / headers fields the fetch init bag passes alongside the URL.
struct ParsedFetchBody {
    method: Option<String>,
    body: Option<String>,
    body_bytes: Option<Vec<u8>>,
    author_header_order: Option<Vec<String>>,
    headers: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RequestFrameMetadata {
    context_id: u32,
    path: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_id: Option<String>,
}

pub(super) fn request_frame_metadata<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    host: Option<v8::Local<'s, v8::Object>>,
) -> RequestFrameMetadata {
    let mut path = request_context_path(scope, context);
    if let Some(host) = host {
        path = path.and_then(|mut path| {
            path.push(request_frame_index(scope, host)?);
            Some(path)
        });
    }
    RequestFrameMetadata {
        page_id: auxiliary_pages::top_level_identity(scope, context).map(|id| id.0.to_string()),
        context_id: context
            .get_slot::<CspHandle>()
            .map_or(0, |handle| handle.id),
        path,
    }
}

fn request_context_path<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    mut context: v8::Local<'s, v8::Context>,
) -> Option<Vec<u32>> {
    let mut path = Vec::new();
    for _ in 0..64 {
        let Some(parent) = context.get_slot::<FrameParent>() else {
            path.reverse();
            return Some(path);
        };
        let parent = parent.0.to_local(scope)?;
        let host = context.get_slot::<FrameHost>()?.0.to_local(scope)?;
        path.push(request_frame_index(scope, host)?);
        context = parent;
    }
    None
}

fn request_frame_index<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    host: v8::Local<'s, v8::Object>,
) -> Option<u32> {
    use turbo_dom_browser_env::host_internals::{enter_document_of, handle_of, with_tree};
    let _document = enter_document_of(scope, host);
    let handle = handle_of(scope, host)?;
    with_tree(|tree| {
        tree.query_selector_all("iframe")
            .iter()
            .position(|candidate| *candidate == handle)
    })?
    .and_then(|index| u32::try_from(index).ok())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchEventContext {
    frame: RequestFrameMetadata,
    navigation: bool,
    resource_type: String,
    // Net-forensics beacon/keepalive markers (#584). `keepalive` mirrors the
    // request's `keepalive` flag; `beacon` is true only for a `navigator.send
    // Beacon` POST (it tags its own fetch init). `kind` is the coarse
    // classification (`beacon` > `keepalive`), absent for an ordinary request.
    keepalive: bool,
    beacon: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
}

impl FetchEventContext {
    fn capture(
        job: Option<&std::sync::Arc<fetch_streams::Job>>,
        init: &serde_json::Value,
        destination: Destination,
    ) -> Self {
        let frame = job
            .map(|job| job.frame.clone())
            .unwrap_or_else(|| RequestFrameMetadata {
                context_id: init
                    .get("csp")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default() as u32,
                path: None,
                page_id: None,
            });
        let keepalive = init
            .get("keepalive")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let beacon = init
            .get("beacon")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let kind = if beacon {
            Some("beacon")
        } else if keepalive {
            Some("keepalive")
        } else {
            None
        };
        Self {
            frame,
            navigation: destination == Destination::Iframe,
            keepalive,
            beacon,
            kind,
            resource_type: match destination {
                Destination::Empty
                    if init.get("initiator").and_then(serde_json::Value::as_str)
                        == Some("xmlhttprequest") =>
                {
                    "xhr"
                }
                Destination::Empty => "fetch",
                Destination::Iframe => "document",
                _ => destination.as_str(),
            }
            .to_owned(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchRequestMetadata {
    headers: std::collections::BTreeMap<String, String>,
    body_bytes: Option<Vec<u8>>,
}

impl FetchRequestMetadata {
    fn from_options(options: &FetchOptions<'_>) -> Self {
        Self {
            headers: options.headers.clone(),
            body_bytes: options
                .body_bytes
                .clone()
                .or_else(|| options.body.as_ref().map(|body| body.as_bytes().to_vec())),
        }
    }
}

#[cfg(test)]
mod fetch_request_metadata_tests {
    use super::{FetchOptions, FetchRequestMetadata};

    #[test]
    fn fetch_parser_keeps_explicit_header_provenance_only_when_valid() {
        let parsed = super::parse_fetch_body(&serde_json::json!({
            "headers": {"X-Z": "z", "X-A": "a", "Sec-Fetch-Mode":"bad"},
            "author_header_order": ["X-Z", "X-A"]
        }));
        assert_eq!(
            parsed.author_header_order,
            Some(vec!["X-Z".into(), "X-A".into()])
        );
        assert_eq!(parsed.headers.len(), 2);
        assert_eq!(parsed.headers["X-A"], "a");
        assert!(super::parse_fetch_body(&serde_json::json!({}))
            .author_header_order
            .is_none());
        assert!(
            super::parse_fetch_body(&serde_json::json!({"author_header_order":3}))
                .author_header_order
                .is_none()
        );
    }

    #[test]
    fn captured_request_metadata_keeps_headers_and_binary_body_precedence() {
        let options = FetchOptions {
            headers: [("x-probe".to_owned(), "request".to_owned())].into(),
            body: Some("text fallback".to_owned()),
            body_bytes: Some(vec![0, 255, 128, 10]),
            ..Default::default()
        };
        let metadata = FetchRequestMetadata::from_options(&options);
        assert_eq!(metadata.headers["x-probe"], "request");
        assert_eq!(metadata.body_bytes, Some(vec![0, 255, 128, 10]));
        assert!(FetchRequestMetadata::from_options(&FetchOptions::default())
            .body_bytes
            .is_none());
    }
}

#[derive(Default)]
struct FetchResponseTrace {
    last: std::sync::Mutex<Option<(u64, u16)>>,
    suppressed: bool,
}

impl FetchResponseTrace {
    fn observe(
        &self,
        log: &NetworkLog,
        context: &FetchEventContext,
        hop: turbo_surf_core::net::ResponseObservation,
    ) {
        self.observe_download(log, context, hop, None);
    }

    fn observe_download(
        &self,
        log: &NetworkLog,
        context: &FetchEventContext,
        hop: turbo_surf_core::net::ResponseObservation,
        download: Option<&str>,
    ) {
        if self.suppressed {
            return;
        }
        let mut hops = self.last.lock().unwrap();
        let id = log.next_id();
        let prior = hops
            .as_ref()
            .filter(|(_, status)| (300..400).contains(status))
            .map(|(id, _)| *id);
        let mut entry = serde_json::json!({"event":"response", "id":id,"redirectFrom":prior,
            "url":hop.url,"method":hop.method,"status":hop.status,"ok":(200..300).contains(&hop.status),
            "statusText":hop.status_text,"headers":hop.headers,"context":context,
            "request":{"headers":hop.request_headers,"bodyBytes":hop.request_body},"bodyPending":true,"bodyIncomplete":true,"body":"","bodyBytes":[]});
        if let Some(name) = download {
            entry["downloadName"] = name.into();
        }
        log.push(entry);
        if let Some((previous, _)) = hops.as_ref() {
            log.push(
                serde_json::json!({"event":"responsebody","id":previous,"bodyUnavailable":true,"bodyIncomplete":false}),
            );
        }
        *hops = Some((id, hop.status));
    }
    fn last_id(&self) -> Option<u64> {
        self.last.lock().unwrap().as_ref().map(|(id, _)| *id)
    }
}
// Dropping an in-flight op also drops its transport future. Its observed headers
// still need a terminal record even though the async cancellation branch cannot run.
struct FetchResponseCancellation<'a> {
    log: &'a NetworkLog,
    trace: Option<&'a FetchResponseTrace>,
}
impl FetchResponseCancellation<'_> {
    fn complete(&mut self) {
        self.trace = None;
    }
}
impl Drop for FetchResponseCancellation<'_> {
    fn drop(&mut self) {
        if let Some(trace) = self.trace {
            append_cancelled_response_trace(self.log, trace);
        }
    }
}

fn append_response_trace(
    log: &mut NetworkLog,
    mut entry: serde_json::Value,
    trace: &FetchResponseTrace,
) {
    if trace.suppressed {
        return;
    }
    if let Some(id) = trace.last_id() {
        if entry["streamed"] == true && entry["status"] != 0 {
            return;
        }
        entry["bodyIncomplete"] = false.into();
        entry["event"] = "responsebody".into();
        entry["id"] = id.into();
        if entry["status"] == 0 {
            entry["error"] = entry["error"]
                .as_str()
                .unwrap_or("Response body failed")
                .into();
        }
    }
    log.push(entry);
}

fn append_cancelled_response_trace(log: &NetworkLog, trace: &FetchResponseTrace) {
    if trace.suppressed {
        return;
    }
    if let Some(id) = trace.last_id() {
        log.push(serde_json::json!({"event":"responsebody", "id":id,
            "bodyIncomplete":true,"error":"Fetch cancelled"}));
    }
}

#[cfg(test)]
mod cancelled_response_trace_tests {
    use super::{append_cancelled_response_trace, FetchResponseTrace, NetworkLog};
    use std::sync::Mutex;

    #[test]
    fn cancellation_terminates_only_an_already_observed_response_without_inventing_body() {
        let log = NetworkLog::default();
        log.push(serde_json::json!({"event":"response", "id":7, "status":200}));
        let trace = FetchResponseTrace {
            last: Mutex::new(Some((7, 200))),
            suppressed: false,
        };
        append_cancelled_response_trace(&log, &trace);
        let events: serde_json::Value = serde_json::from_str(&log.drain()).unwrap();
        assert_eq!(events[0]["status"], 200);
        assert_eq!(events[1]["event"], "responsebody");
        assert_eq!(events[1]["id"], 7);
        assert_eq!(events[1]["bodyIncomplete"], true);
        assert_eq!(events[1]["error"], "Fetch cancelled");
        assert!(events[1].get("bodyBytes").is_none());
        assert!(events[1].get("body").is_none());
        assert_eq!(events.as_array().unwrap().len(), 2);
    }

    #[test]
    fn unobserved_or_suppressed_fetches_never_fabricate_a_terminal_response() {
        for trace in [
            FetchResponseTrace::default(),
            FetchResponseTrace {
                last: Mutex::new(Some((7, 200))),
                suppressed: true,
            },
        ] {
            let log = NetworkLog::default();
            append_cancelled_response_trace(&log, &trace);
            assert_eq!(log.drain(), "[]");
        }
    }
}

/// Parse the method / body / headers trio from the fetch init bag, stripping
/// the browser-controlled headers the guest never gets to override (sec-*,
/// cookie / origin / referer / host / user-agent / upgrade-insecure-requests).
fn parse_fetch_body(init: &serde_json::Value) -> ParsedFetchBody {
    let method = init
        .get("method")
        .and_then(|m| m.as_str())
        .map(|m| m.to_ascii_uppercase());
    let body = init
        .get("body")
        .and_then(|b| b.as_str())
        .map(|b| b.to_string());
    let body_bytes = init
        .get("body_bytes")
        .and_then(|value| serde_json::from_value::<Vec<u8>>(value.clone()).ok());
    let mut headers: std::collections::BTreeMap<String, String> = init
        .get("headers")
        .and_then(|h| deno_core::serde_json::from_value(h.clone()).ok())
        .unwrap_or_default();
    headers.retain(|name, _| {
        let name = name.to_ascii_lowercase();
        !name.starts_with("sec-")
            && !matches!(
                name.as_str(),
                "cookie"
                    | "origin"
                    | "referer"
                    | "host"
                    | "user-agent"
                    | "upgrade-insecure-requests"
            )
    });
    ParsedFetchBody {
        method,
        body,
        body_bytes,
        author_header_order: init
            .get("author_header_order")
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        headers,
    }
}

/// Build the per-fetch cache environment: materialise the `BrowserStorage`
/// slot, pick a cache mode, derive the cache partition (accounting for an
/// opaque-origin cache nonce), and snapshot the storage-side effects observer.
fn build_fetch_cache_env(
    state: &Rc<RefCell<OpState>>,
    init: &serde_json::Value,
    base: &str,
    source: &str,
    partition: &Option<Rc<CredentiallessPartition>>,
    opaque_origin: bool,
    opaque_cache_nonce: u32,
) -> (
    turbo_surf_core::http_cache::HttpCache,
    turbo_surf_core::http_cache::CacheMode,
    String,
    std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>>,
) {
    let http_cache = {
        let mut state = state.borrow_mut();
        if !state.has::<BrowserStorage>() {
            state.put(BrowserStorage::default());
        }
        state.borrow::<BrowserStorage>().http_cache()
    };
    let cache_mode = init
        .get("cache")
        .and_then(|value| value.as_str())
        .and_then(turbo_surf_core::http_cache::CacheMode::parse)
        .unwrap_or_default();
    let partition_id = partition.as_ref().map_or(0, |partition| partition.id);
    let cache_partition = http_cache_partition(
        base,
        source,
        partition_id,
        if opaque_origin { opaque_cache_nonce } else { 0 },
    );
    let storage_effects = state
        .borrow()
        .borrow::<BrowserStorage>()
        .partition_response_effects(partition_id);
    (http_cache, cache_mode, cache_partition, storage_effects)
}

/// Snapshot the fetch's initiating policy / referrer / embedder state. An
/// upload-conversion cancel job carries the authoritative snapshot already
/// (its document / realm may have gone away); otherwise take it from the
/// request's CSP handle.
fn build_fetch_policy_snapshot(
    cancel_job: Option<&std::sync::Arc<fetch_streams::Job>>,
    csp: Option<&CspHandle>,
) -> FetchPolicySnapshot {
    if let Some(job) = cancel_job {
        let mut snapshot = job.policy.clone();
        if let Some(handle) = csp {
            snapshot
                .active
                .include_form_actions(&handle.policy.borrow().active);
        }
        return snapshot;
    }
    let Some(handle) = csp else {
        return FetchPolicySnapshot::default();
    };
    let policy = handle.policy.borrow();
    FetchPolicySnapshot {
        active: policy.active.clone(),
        referrer: policy.referrer_policy,
        embedder: policy.embedder_policy,
    }
}

/// Handle the streaming fetch path (for `destination: ""` with `stream: true`
/// and no SRI): drive `fetch_stream`, convert its result to a [`FetchOut`],
/// merge the jar / release the cancel job, and append a streamed log entry.
#[allow(clippy::too_many_arguments)]
async fn run_stream_fetch_branch(
    target: &str,
    source: &str,
    context: &RequestContext,
    method: Option<&str>,
    cancel_id: u32,
    cancel_job: Option<&std::sync::Arc<fetch_streams::Job>>,
    mut opts: FetchOptions<'_>,
    local: &mut CookieJar,
    jar_rc: &Jar,
    state: &Rc<RefCell<OpState>>,
    response_received: &std::sync::atomic::AtomicBool,
    policy_blocked: &std::sync::atomic::AtomicBool,
    crossed_origin: &std::sync::atomic::AtomicBool,
    event_context: &FetchEventContext,
    response_trace: &FetchResponseTrace,
) -> FetchOut {
    let request_metadata = FetchRequestMetadata::from_options(&opts);
    let response = {
        opts.jar = Some(local);
        let request = turbo_surf_core::net::fetch_stream(target, opts);
        if let Some(job) = cancel_job {
            fetch_streams::until_cancelled(job, request).await
        } else {
            Some(request.await)
        }
    };
    let failure_error = response
        .as_ref()
        .and_then(|result| result.as_ref().err())
        .map(ToString::to_string);
    if let (Some(job), Some(id)) = (cancel_job, response_trace.last_id()) {
        fetch_streams::attach_log(job, state.borrow().borrow::<NetworkLog>().clone(), id);
    }
    let out = stream_response_to_out(
        response,
        target,
        source,
        context,
        cancel_id,
        cancel_job,
        response_received,
        policy_blocked,
        crossed_origin,
    )
    .await;
    // Snapshot the local jar's request-scoped cookie changes back into the shared
    // jar (same handling as the blocking path below).
    //
    // The borrow is dropped before the state borrow below.
    let local_snapshot = std::mem::take(local);
    jar_rc.borrow_mut().merge_request_changes(local_snapshot);
    if out.stream_id == 0 {
        fetch_streams::release(&mut state.borrow_mut(), cancel_id);
    }
    let entry = serde_json::json!({
        "url": target,
        "status": out.status,
        "ok": out.ok,
        "method": method.unwrap_or("GET"),
        "request": request_metadata,
        "context": event_context,
        "contentType": out.content_type,
        "headers": out.raw_headers,
        "statusText": out.status_text,
        "streamed": true,
        "streamId": cancel_id,
        "body": "",
        "bodyIncomplete": true,
        "error": failure_error,
    });
    let mut state = state.borrow_mut();
    let log = state.borrow_mut::<NetworkLog>();
    append_response_trace(log, entry, response_trace);
    out
}

/// `fetch_html` wrapper that re-checks Subresource Integrity against the
/// response body with the right opaque-redirect gating (a `redirect: manual`
/// 3xx bypasses the check, otherwise same-origin / allow-cors traffic enforces
/// it).
async fn fetch_html_with_integrity(
    target: &str,
    opts: FetchOptions<'_>,
    integrity: &str,
    source: &str,
    mode: RequestMode,
    init: &serde_json::Value,
    crossed_origin: &std::sync::atomic::AtomicBool,
) -> Result<turbo_surf_core::net::FetchResult, String> {
    let response = fetch_html(target, opts)
        .await
        .map_err(|error| error.to_string())?;
    let cross = crossed_origin.load(std::sync::atomic::Ordering::Relaxed)
        || !turbo_surf_core::request_context::same_origin(source, &response.final_url);
    let opaque_redirect = init.get("redirect").and_then(|value| value.as_str()) == Some("manual")
        && matches!(response.status, 301 | 302 | 303 | 307 | 308);
    if crate::integrity::matches(
        &response.body_bytes,
        integrity,
        !opaque_redirect && (mode != RequestMode::NoCors || !cross),
    ) {
        Ok(response)
    } else {
        Err("Response failed integrity validation".into())
    }
}

/// Convert the result of a streaming `fetch_stream` into the wire-level
/// [`FetchOut`], installing the body on the cancel job when one is active.
#[allow(clippy::too_many_arguments)]
async fn stream_response_to_out(
    response: Option<
        Result<turbo_surf_core::net::StreamingResult, turbo_surf_core::net::HttpError>,
    >,
    target: &str,
    source: &str,
    context: &RequestContext,
    cancel_id: u32,
    cancel_job: Option<&std::sync::Arc<fetch_streams::Job>>,
    response_received: &std::sync::atomic::AtomicBool,
    policy_blocked: &std::sync::atomic::AtomicBool,
    crossed_origin: &std::sync::atomic::AtomicBool,
) -> FetchOut {
    match response {
        None => FetchOut {
            aborted: true,
            final_url: target.to_string(),
            ..Default::default()
        },
        Some(Err(error)) => FetchOut {
            response_received: response_received.load(std::sync::atomic::Ordering::Relaxed),
            policy_blocked: policy_blocked.load(std::sync::atomic::Ordering::Relaxed)
                || turbo_surf_core::network_policy::is_denial(&error.to_string()),
            host_policy_blocked: turbo_surf_core::network_policy::is_denial(&error.to_string()),
            cross_origin: crossed_origin.load(std::sync::atomic::Ordering::Relaxed),
            final_url: target.to_string(),
            body: error.to_string(),
            ..Default::default()
        },
        Some(Ok(response)) => {
            install_stream_fetch_out(
                response,
                target,
                source,
                context,
                cancel_id,
                cancel_job,
                crossed_origin,
            )
            .await
        }
    }
}

/// Successful-response branch of [`stream_response_to_out`]: build the
/// [`FetchOut`] and, if a cancel job owns the body, install it or report an
/// aborted outcome.
async fn install_stream_fetch_out(
    response: turbo_surf_core::net::StreamingResult,
    target: &str,
    source: &str,
    context: &RequestContext,
    cancel_id: u32,
    cancel_job: Option<&std::sync::Arc<fetch_streams::Job>>,
    crossed_origin: &std::sync::atomic::AtomicBool,
) -> FetchOut {
    let cross = crossed_origin.load(std::sync::atomic::Ordering::Relaxed)
        || !turbo_surf_core::request_context::same_origin(source, &response.final_url);
    let out = FetchOut {
        raw_headers: response.headers.clone(),
        status_text: response.status_text,
        stream_id: cancel_id,
        response_received: true,
        cross_origin: cross,
        nosniff: response.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("x-content-type-options")
                && value.trim().eq_ignore_ascii_case("nosniff")
        }),
        headers: crate::fetch_cors::exposed_headers(context, response.headers, cross),
        redirected: response.redirected,
        status: response.status,
        ok: (200..300).contains(&response.status),
        content_type: response.content_type,
        final_url: response.final_url,
        ..Default::default()
    };
    let Some(job) = cancel_job else {
        return FetchOut {
            final_url: target.to_string(),
            ..Default::default()
        };
    };
    if fetch_streams::install(job, response.body).await {
        out
    } else {
        FetchOut {
            aborted: true,
            final_url: target.to_string(),
            ..Default::default()
        }
    }
}

/// Build the native `RequestContext` for this fetch from the init bag — the
/// referrer / referrer-policy / credentials / opaque-origin flags that let the
/// policy / CORS code see what the guest fetch asked for.
fn build_fetch_request_context(
    init: &serde_json::Value,
    source: &str,
    destination: Destination,
    mode: RequestMode,
    referrer_policy: turbo_surf_core::referrer_policy::ReferrerPolicy,
    embedder_policy: crate::resource_policy::EmbedderPolicy,
) -> RequestContext {
    let mut context = RequestContext::resource(source, destination, mode);
    context.referrer = init
        .get("referrer_source")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    context.referrer_policy = referrer_policy;
    context.credentialless =
        embedder_policy == crate::resource_policy::EmbedderPolicy::Credentialless;
    if let Some(referrer) = init.get("referrer").and_then(|value| value.as_str()) {
        if referrer != "about:client" {
            context.referrer = Some(referrer.to_string());
        }
    }
    context.viewport = init
        .get("viewport")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    context.top_level_source = init
        .get("top_level_source")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    context.cookie_site_is_opaque = init
        .get("cookie_site_is_opaque")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    context.opaque_origin = init
        .get("opaque_origin")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if let Some(credentials) = parse_fetch_credentials(init) {
        context.credentials = credentials;
    }
    context
}

/// Resolve the fetch destination from the init bag's `destination` string.
fn parse_fetch_destination(init: &serde_json::Value) -> Destination {
    match init.get("destination").and_then(|s| s.as_str()) {
        Some("script") => Destination::Script,
        Some("worker") => Destination::Worker,
        Some("iframe") => Destination::Iframe,
        Some("style") => Destination::Style,
        Some("image") => Destination::Image,
        Some("font") => Destination::Font,
        _ => Destination::Empty,
    }
}

/// Resolve the request mode from the init bag's `mode` string, defaulting per
/// destination (iframe → navigate, script → no-cors, else cors).
fn parse_fetch_request_mode(init: &serde_json::Value, destination: Destination) -> RequestMode {
    match init.get("mode").and_then(|s| s.as_str()) {
        Some("no-cors") => RequestMode::NoCors,
        Some("cors") => RequestMode::Cors,
        Some("same-origin") => RequestMode::SameOrigin,
        Some("navigate") => RequestMode::Navigate,
        _ if destination == Destination::Iframe => RequestMode::Navigate,
        _ if destination == Destination::Script => RequestMode::NoCors,
        _ => RequestMode::Cors,
    }
}

/// Resolve the request credentials from the init bag's `credentials` string.
/// Returns `None` when the init bag is silent (caller keeps the default).
fn parse_fetch_credentials(init: &serde_json::Value) -> Option<Credentials> {
    let value = init.get("credentials").and_then(|s| s.as_str())?;
    Some(match value {
        "omit" => Credentials::Omit,
        "include" => Credentials::Include,
        _ => Credentials::SameOrigin,
    })
}

/// Resolve the redirect mode from the init bag's `redirect` string.
fn parse_fetch_redirect_mode(init: &serde_json::Value) -> turbo_surf_core::net::RedirectMode {
    match init.get("redirect").and_then(|value| value.as_str()) {
        Some("manual") => turbo_surf_core::net::RedirectMode::Manual,
        Some("error") => turbo_surf_core::net::RedirectMode::Error,
        _ => turbo_surf_core::net::RedirectMode::Follow,
    }
}

/// The CSP fetch-directive matching a request destination.
fn fetch_csp_directive(destination: Destination) -> &'static str {
    match destination {
        Destination::Script => "script-src-elem",
        Destination::Worker => "worker-src",
        Destination::Style => "style-src-elem",
        Destination::Image => "img-src",
        Destination::Font => "font-src",
        Destination::Iframe => "frame-src",
        _ => "connect-src",
    }
}

/// A `data:` URL loaded as an iframe document: decode, register as a frame
/// response so install/configure can pick it up, and synthesize the FetchOut.
fn handle_data_iframe_fetch(
    state: &Rc<RefCell<OpState>>,
    target: &str,
    source: &str,
    referrer_policy: turbo_surf_core::referrer_policy::ReferrerPolicy,
    partition: &Option<Rc<CredentiallessPartition>>,
) -> FetchOut {
    let decoded = decode_data_document(target);
    let ok = decoded.is_some();
    let (body, content_type) = decoded.unwrap_or_default();
    let mut state = state.borrow_mut();
    let frames = state.borrow_mut::<FrameContexts>();
    frames.next_document += 1;
    let id = frames.next_document;
    frames.documents.insert(
        id,
        FrameDocument {
            history_state: None,
            local: None,
            history_action: None,
            request: None,
            response_metadata: crate::DocumentResponseMetadata {
                status: 200,
                referrer: crate::document_response::local_navigation_referrer(
                    source,
                    referrer_policy,
                ),
            },
            partition: partition.clone(),
            url: target.to_string(),
            html: body.clone(),
            headers: Vec::new(),
        },
    );
    FetchOut {
        status: if ok { 200 } else { 0 },
        ok,
        body_bytes: body.as_bytes().to_vec(),
        body,
        content_type,
        frame_document: id,
        final_url: target.to_string(),
        ..Default::default()
    }
}

/// Locals threaded into [`fetch_response_to_out`].
struct FetchResponseOut<'a> {
    state: &'a Rc<RefCell<OpState>>,
    response: turbo_surf_core::net::FetchResult,
    destination: Destination,
    source: &'a str,
    target: &'a str,
    context: &'a RequestContext,
    init: &'a serde_json::Value,
    partition: &'a Option<Rc<CredentiallessPartition>>,
    response_referrer: &'a std::sync::Mutex<String>,
    response_location: &'a std::sync::Mutex<String>,
    crossed_origin: &'a std::sync::atomic::AtomicBool,
    script_errors_muted: bool,
    frame_request: Option<frame_history::Request>,
}

/// Convert a successful [`fetch_html::Response`] into the [`FetchOut`] wire
/// shape, stashing any iframe / frame-script side records.
fn fetch_response_to_out(args: FetchResponseOut<'_>) -> FetchOut {
    let FetchResponseOut {
        state,
        response: r,
        destination,
        source,
        target,
        context,
        init,
        partition,
        response_referrer,
        response_location,
        crossed_origin,
        script_errors_muted,
        frame_request,
    } = args;
    let frame_document = if destination == Destination::Iframe {
        let mut state = state.borrow_mut();
        let frames = state.borrow_mut::<FrameContexts>();
        frames.next_document += 1;
        let id = frames.next_document;
        frames.documents.insert(
            id,
            FrameDocument {
                history_state: None,
                local: None,
                history_action: init
                    .get("frame_history_action")
                    .and_then(serde_json::Value::as_u64),
                request: frame_request,
                response_metadata: crate::DocumentResponseMetadata {
                    status: r.status,
                    referrer: response_referrer.lock().unwrap().clone(),
                },
                partition: partition.clone(),
                url: response_location.lock().unwrap().clone(),
                html: r.html.clone(),
                headers: r.headers.clone(),
            },
        );
        id
    } else {
        0
    };
    let frame_script = if destination == Destination::Script
        && init.get("frame_script").and_then(|v| v.as_bool()) == Some(true)
    {
        let mut state = state.borrow_mut();
        let frames = state.borrow_mut::<FrameContexts>();
        frames.next_script += 1;
        let id = frames.next_script;
        frames.scripts.insert(
            id,
            FrameScriptResponse {
                request_url: target.to_string(),
                url: r.final_url.clone(),
                code: r.html.clone(),
                muted_errors: script_errors_muted,
            },
        );
        id
    } else {
        0
    };
    let cross = crossed_origin.load(std::sync::atomic::Ordering::Relaxed)
        || !turbo_surf_core::request_context::same_origin(source, &r.final_url);
    FetchOut {
        raw_headers: r.headers.clone(),
        status_text: r.status_text,
        stream_id: 0,
        aborted: false,
        integrity_blocked: false,
        script_errors_muted,
        nosniff: r.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("x-content-type-options")
                && value.trim().eq_ignore_ascii_case("nosniff")
        }),
        response_received: true,
        policy_blocked: false,
        host_policy_blocked: false,
        cross_origin: cross,
        body_bytes: r.body_bytes,
        headers: crate::fetch_cors::exposed_headers(context, r.headers, cross),
        redirected: r.redirected,
        status: r.status,
        ok: (200..300).contains(&r.status),
        body: r.html,
        content_type: r.content_type,
        frame_document,
        frame_script,
        final_url: r.final_url,
    }
}

/// Locals threaded into [`fetch_error_to_out`].
struct FetchErrorOut<'a> {
    error: String,
    target: &'a str,
    response_received: &'a std::sync::atomic::AtomicBool,
    policy_blocked: &'a std::sync::atomic::AtomicBool,
    crossed_origin: &'a std::sync::atomic::AtomicBool,
}

/// Convert a [`page_fetch`] error into the [`FetchOut`] shape the renderer
/// expects back on the JS side (preserving policy / cross-origin / integrity
/// flags observed before the error surfaced).
fn fetch_error_to_out(args: FetchErrorOut<'_>) -> FetchOut {
    let FetchErrorOut {
        error,
        target,
        response_received,
        policy_blocked,
        crossed_origin,
    } = args;
    if error.contains("BodyTooLarge") {
        eprintln!("resource fetch {target}: {error}");
    }
    FetchOut {
        raw_headers: Vec::new(),
        status_text: String::new(),
        stream_id: 0,
        aborted: false,
        script_errors_muted: false,
        nosniff: false,
        integrity_blocked: error == "Response failed integrity validation"
            || error == "Script response failed integrity validation",
        response_received: response_received.load(std::sync::atomic::Ordering::Relaxed),
        policy_blocked: policy_blocked.load(std::sync::atomic::Ordering::Relaxed)
            || turbo_surf_core::network_policy::is_denial(&error),
        host_policy_blocked: turbo_surf_core::network_policy::is_denial(&error),
        cross_origin: crossed_origin.load(std::sync::atomic::Ordering::Relaxed),
        body_bytes: Vec::new(),
        headers: Vec::new(),
        redirected: false,
        status: 0,
        ok: false,
        body: String::new(),
        content_type: String::new(),
        frame_document: 0,
        frame_script: 0,
        final_url: target.to_string(),
    }
}

async fn page_fetch(state: Rc<RefCell<OpState>>, url: String, init_json: String) -> FetchOut {
    apply_report_cookies(&mut state.borrow_mut());
    let (base, jar_rc, ua, client_hints) = {
        let s = state.borrow();
        (
            s.borrow::<Base>().0.clone(),
            s.borrow::<Jar>().clone(),
            s.borrow::<Ua>().0.clone(),
            s.borrow::<ClientHints>().clone(),
        )
    };
    let target = resolve(&base, &url).unwrap_or(url);
    // Honor the `fetch(url, init)` request: method, headers, body. Without this every
    // page fetch was a GET with no body — a login POST (PropelAuth) 404'd.
    let init: deno_core::serde_json::Value =
        deno_core::serde_json::from_str(&init_json).unwrap_or(deno_core::serde_json::Value::Null);
    let cancel_id = init
        .get("cancel_id")
        .and_then(|value| value.as_u64())
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0);
    let cancel_job = fetch_streams::job(&state.borrow(), cancel_id);
    if cancel_id != 0 && cancel_job.is_none() {
        return FetchOut {
            aborted: true,
            final_url: target,
            ..Default::default()
        };
    }
    let ParsedFetchBody {
        method,
        body,
        body_bytes,
        author_header_order,
        mut headers,
    } = parse_fetch_body(&init);
    headers = state
        .borrow()
        .borrow::<BrowserStorage>()
        .request_headers(headers);
    // Host identity fields added below are not authored Fetch headers.
    let author_header_order =
        Some(author_header_order.unwrap_or_else(|| headers.keys().cloned().collect()));
    let source = init.get("source").and_then(|s| s.as_str()).unwrap_or(&base);
    let destination = parse_fetch_destination(&init);
    let event_context = FetchEventContext::capture(cancel_job.as_ref(), &init, destination);
    let csp = init.get("csp").and_then(|id| id.as_u64()).and_then(|id| {
        state
            .borrow()
            .borrow::<CspContexts>()
            .0
            .get(&(id as u32))
            .cloned()
    });
    let partition = init
        .get("partition")
        .and_then(|value| value.as_u64())
        .and_then(|id| {
            state
                .borrow()
                .try_borrow::<CredentiallessPartitions>()
                .and_then(|partitions| partitions.0.get(&(id as u32)))
                .cloned()
        })
        .or_else(|| csp.as_ref().and_then(|handle| handle.partition.clone()));
    let jar_rc = partition
        .as_ref()
        .map_or(jar_rc, |partition| partition.jar.clone());
    let snapshot = build_fetch_policy_snapshot(cancel_job.as_ref(), csp.as_ref());
    let referrer_policy = init
        .get("referrerPolicy")
        .and_then(|value| value.as_str())
        .and_then(turbo_surf_core::referrer_policy::ReferrerPolicy::parse)
        .unwrap_or(snapshot.referrer);
    let embedder_policy = snapshot.embedder;
    let policy = snapshot.active;
    let opaque_cache_nonce = csp.as_ref().map_or(0, |handle| handle.id);
    let directive = fetch_csp_directive(destination);
    let nonce = init
        .get("nonce")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let integrity = init
        .get("integrity")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    if fetch_request_blocked_by_policy(&policy, directive, &target, nonce, source) {
        return FetchOut {
            policy_blocked: true,
            final_url: target,
            ..Default::default()
        };
    }
    let iframe = init.get("destination").and_then(|value| value.as_str()) == Some("iframe");
    // fetch()/XHR destinations; scripts, styles and images keep their own data: paths.
    let scheme_fetch = destination == Destination::Empty && !iframe;
    let blob_key = init
        .get("blob_key")
        .and_then(|key| key.as_str())
        .unwrap_or("");
    if let Some(out) = try_scheme_fetch(TryScheme {
        state: &state,
        target: &target,
        source,
        init: &init,
        method: method.as_deref(),
        headers: &headers,
        destination,
        partition: &partition,
        referrer_policy,
        iframe,
        scheme_fetch,
    }) {
        return out;
    }
    let mode = parse_fetch_request_mode(&init, destination);
    let context = build_fetch_request_context(
        &init,
        source,
        destination,
        mode,
        referrer_policy,
        embedder_policy,
    );
    if same_origin_mode_blocks(mode, &context, source, &target) {
        return FetchOut {
            final_url: target,
            ..Default::default()
        };
    }
    let streaming_upload = init.get("upload").and_then(|value| value.as_bool()) == Some(true);
    // Only the native dictionary snapshot emits this field. The public fetch
    // wrapper serializes an explicit whitelist, so author Priority still preflights.
    let dictionary_prefetch = init
        .get("dictionary_prefetch")
        .and_then(|value| value.as_bool())
        == Some(true);
    let preflight_owner = fetch_streams::preflight_owner(&mut state.borrow_mut(), cancel_id);
    let before_request = |context,
                          target,
                          method,
                          mut headers: std::collections::BTreeMap<String, String>|
     -> turbo_surf_core::net::BeforeRequestFuture {
        if dictionary_prefetch {
            headers.retain(|name, _| !name.eq_ignore_ascii_case("priority"));
        }
        Box::pin(crate::fetch_cors::authorize_streaming_request(
            context,
            target,
            method,
            headers,
            client_hints.clone(),
            streaming_upload,
            preflight_owner.clone(),
        ))
    };
    // Custom User-Agent (if set) overrides the net default for page fetches.
    if !ua.is_empty() {
        headers.insert("user-agent".to_string(), ua);
    }
    // Carry the page's cookies on same-origin fetches and ingest Set-Cookie back, so
    // session-authenticated hydration works (e.g. an auth SDK fetching the current user
    // with the session cookie). Snapshot the shared jar into a local one for the call —
    // a RefCell borrow can't be held across the await.
    let mut local = jar_rc.borrow().fork_for_request();
    let policy_blocked = std::sync::atomic::AtomicBool::new(false);
    let response_received = std::sync::atomic::AtomicBool::new(false);
    let request_policy = |target: &str, redirected: bool| {
        let allowed = policy.allows_request(directive, target, nonce, redirected)
            && crate::resource_policy::active_mixed_content_allowed(source, target);
        policy_blocked.fetch_or(!allowed, std::sync::atomic::Ordering::Relaxed);
        allowed
    };
    let crossed_origin = std::sync::atomic::AtomicBool::new(
        context.opaque_origin || !turbo_surf_core::request_context::same_origin(source, &target),
    );
    let response_referrer = std::sync::Mutex::new(String::new());
    let response_location = std::sync::Mutex::new(target.clone());
    let response_policy = |context: &RequestContext, target: &str, headers: &[(String, String)]| {
        evaluate_response_policy(
            context,
            target,
            headers,
            embedder_policy,
            &response_received,
            &response_referrer,
            &response_location,
            &crossed_origin,
        )
    };
    let (http_cache, cache_mode, cache_partition, storage_effects) = build_fetch_cache_env(
        &state,
        &init,
        &base,
        source,
        &partition,
        context.opaque_origin,
        opaque_cache_nonce,
    );
    let auth_credentials = state.borrow().borrow::<BrowserStorage>().http_credentials();
    let response_trace = FetchResponseTrace {
        suppressed: init["host_route_fetch"] == true,
        ..Default::default()
    };
    let event_log = state.borrow().borrow::<NetworkLog>().clone();
    let mut response_cancellation = FetchResponseCancellation {
        log: &event_log,
        trace: Some(&response_trace),
    };
    let frame_request = std::sync::Mutex::new(None);
    let observer = |hop| {
        if destination == Destination::Iframe {
            *frame_request.lock().unwrap() = Some(frame_history::Request::from_response(&hop));
        }
        response_trace.observe(&event_log, &event_context, hop);
    };
    let mut opts = FetchOptions {
        response_observer: Some(&observer),
        http_credentials: auth_credentials.as_ref(),
        max_bytes: state.borrow().borrow::<ResourceBudget>().0,
        response_side_effects: Some(storage_effects.as_ref()),
        http_cache: Some(&http_cache),
        cache_mode,
        cache_partition: cache_partition.clone(),
        redirect: Some(parse_fetch_redirect_mode(&init)),
        response_policy: Some(&response_policy),
        request_policy: Some(&request_policy),
        before_request: Some(&before_request),
        method: method.clone(),
        body,
        body_bytes,
        upload_body: cancel_job
            .as_ref()
            .and_then(|job| fetch_streams::take_upload(job)),
        author_header_order,
        headers,
        context: Some(context.clone()),
        client_hints: Some(&client_hints),
        allow_non_html: true, // fetch pulls JSON/text too
        // Follow redirects MANUALLY so `Set-Cookie` on an intermediate 3xx hop is
        // ingested (the browser-equivalent per-hop cookie round-trip). Auto-follow
        // only ingests the final response's cookies — a login/consent endpoint that
        // mints its session cookie on a 302 (Google's `/save` → `NID`) would be lost.
        max_redirects: Some(20),
        jar: None,
        ..Default::default()
    };
    if is_streaming_fetch(destination, integrity, &init) {
        let out = run_stream_fetch_branch(
            &target,
            source,
            &context,
            method.as_deref(),
            cancel_id,
            cancel_job.as_ref(),
            opts,
            &mut local,
            &jar_rc,
            &state,
            &response_received,
            &policy_blocked,
            &crossed_origin,
            &event_context,
            &response_trace,
        )
        .await;
        response_cancellation.complete();
        return out;
    }
    let mut script_errors_muted = false;
    let request_metadata = FetchRequestMetadata::from_options(&opts);
    let response = {
        let request = async {
            if matches!(destination, Destination::Script | Destination::Worker) {
                crate::script_fetch::fetch(
                    &target,
                    context.clone(),
                    opts.headers.clone(),
                    &client_hints,
                    &mut local,
                    crate::script_fetch::ScriptPolicies {
                        http_credentials: auth_credentials.as_ref(),
                        max_bytes: opts.max_bytes,
                        http_cache: Some(&http_cache),
                        response_side_effects: Some(storage_effects.as_ref()),
                        response_observer: Some(&observer),
                        cache_partition: &cache_partition,
                        request: Some(&|target, redirected| {
                            policy.allows_request(directive, target, nonce, redirected)
                        }),
                        embedder: embedder_policy,
                        blob: Some(&|url| blob_urls::lookup(&state.borrow(), url, blob_key)),
                    },
                    integrity,
                )
                .await
                .map(|result| {
                    script_errors_muted = result.muted_errors;
                    result.response
                })
            } else {
                opts.jar = Some(&mut local);
                fetch_html_with_integrity(
                    &target,
                    opts,
                    integrity,
                    source,
                    mode,
                    &init,
                    &crossed_origin,
                )
                .await
            }
        };
        if let Some(job) = &cancel_job {
            fetch_streams::until_cancelled(job, request).await
        } else {
            Some(request.await)
        }
    };
    let Some(response) = response else {
        jar_rc.borrow_mut().merge_request_changes(local);
        fetch_streams::release(&mut state.borrow_mut(), cancel_id);
        append_cancelled_response_trace(&event_log, &response_trace);
        response_cancellation.complete();
        return FetchOut {
            aborted: true,
            final_url: target,
            ..Default::default()
        };
    };
    let failure_error = response.as_ref().err().cloned();
    let out = match response {
        Ok(r) => fetch_response_to_out(FetchResponseOut {
            state: &state,
            response: r,
            destination,
            source,
            target: &target,
            context: &context,
            init: &init,
            partition: &partition,
            response_referrer: &response_referrer,
            response_location: &response_location,
            crossed_origin: &crossed_origin,
            script_errors_muted,
            frame_request: frame_request.lock().unwrap().take(),
        }),
        Err(error) => fetch_error_to_out(FetchErrorOut {
            error,
            target: &target,
            response_received: &response_received,
            policy_blocked: &policy_blocked,
            crossed_origin: &crossed_origin,
        }),
    };
    jar_rc.borrow_mut().merge_request_changes(local);
    fetch_streams::release(&mut state.borrow_mut(), cancel_id);
    let entry = serde_json::json!({"url":target,"status":out.status,"ok":out.ok,"method":method.as_deref().unwrap_or("GET"),"request":request_metadata,"context":event_context,"contentType":out.content_type,"body":out.body,"bodyBytes":out.body_bytes,"headers":out.raw_headers,"statusText":out.status_text,"error":failure_error});
    let mut state = state.borrow_mut();
    let log = state.borrow_mut::<NetworkLog>();
    append_response_trace(log, entry, &response_trace);
    response_cancellation.complete();
    out
}

fn http_cache_partition(top_level: &str, source: &str, anonymous: u32, opaque: u32) -> String {
    format!(
        "{}\n{}\n{}\n{}",
        turbo_surf_core::request_context::schemeful_site(top_level).unwrap_or_default(),
        turbo_surf_core::request_context::schemeful_site(source)
            .or_else(|| turbo_surf_core::request_context::schemeful_site(top_level))
            .unwrap_or_default(),
        anonymous,
        opaque
    )
}

#[derive(Default, serde::Serialize)]
struct ImageOut {
    url: String,
    status: u16,
    width: u32,
    height: u32,
    /// A viewBox-only SVG's natural aspect ratio (turbo-surf#161), else none.
    ratio: Option<f32>,
    ok: bool,
}

#[op2]
#[serde]
async fn op_load_image(
    state: Rc<RefCell<OpState>>,
    #[string] url: String,
    #[string] source: String,
    csp: u32,
    #[string] context_json: String,
    asset_token: u32,
) -> ImageOut {
    let _activity = state
        .borrow()
        .borrow::<NetworkLog>()
        .begin_context_request(csp);
    let (base, jar, ua, hints) = {
        let state = state.borrow();
        (
            state.borrow::<Base>().0.clone(),
            state.borrow::<Jar>().clone(),
            state.borrow::<Ua>().0.clone(),
            state.borrow::<ClientHints>().clone(),
        )
    };
    let jar = state
        .borrow()
        .borrow::<CspContexts>()
        .0
        .get(&csp)
        .and_then(|handle| handle.partition.as_ref())
        .map_or(jar.clone(), |partition| partition.jar.clone());
    let source = if source.is_empty() {
        base.clone()
    } else {
        source
    };
    let target = resolve(&source, &url).unwrap_or(url);
    let mut asset = resident_image_assets::Request::new(&state.borrow(), csp, asset_token, &target);
    let (policy, embedder_policy) = state
        .borrow()
        .borrow::<CspContexts>()
        .0
        .get(&csp)
        .map(|handle| {
            let policy = handle.policy.borrow();
            (policy.active.clone(), policy.embedder_policy)
        })
        .unwrap_or_default();
    if !policy.allows_request("img-src", &target, "", false) {
        return ImageOut {
            url: target,
            ..Default::default()
        };
    }
    let mut local = jar.borrow().fork_for_request();
    let mut headers = state
        .borrow()
        .borrow::<BrowserStorage>()
        .request_headers(Default::default());
    if !ua.is_empty() {
        headers.insert("user-agent".to_string(), ua);
    }
    let request_policy =
        |target: &str, redirected: bool| policy.allows_request("img-src", target, "", redirected);
    let metadata: serde_json::Value = serde_json::from_str(&context_json).unwrap_or_default();
    let mut context = RequestContext::resource(&source, Destination::Image, RequestMode::NoCors);
    context.credentialless =
        embedder_policy == crate::resource_policy::EmbedderPolicy::Credentialless;
    context.viewport = metadata
        .get("viewport")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    context.top_level_source = metadata
        .get("top_level_source")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    context.cookie_site_is_opaque = metadata
        .get("cookie_site_is_opaque")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    context.opaque_origin = metadata
        .get("opaque_origin")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let http_cache = state.borrow().borrow::<BrowserStorage>().http_cache();
    let anonymous = state
        .borrow()
        .borrow::<CspContexts>()
        .0
        .get(&csp)
        .and_then(|handle| handle.partition.as_ref())
        .map_or(0, |partition| partition.id);
    let cache_partition = http_cache_partition(
        &base,
        &source,
        anonymous,
        if context.opaque_origin { csp } else { 0 },
    );
    let storage_effects = state
        .borrow()
        .borrow::<BrowserStorage>()
        .partition_response_effects(anonymous);
    let auth_credentials = state.borrow().borrow::<BrowserStorage>().http_credentials();
    let promoted_image = state
        .borrow()
        .try_borrow::<initial_document_images::PromotionImages>()
        .and_then(|images| {
            images.get(
                csp,
                &source,
                &target,
                &context,
                state.borrow().borrow::<ResourceBudget>().0,
            )
        });
    let opts = FetchOptions {
        http_credentials: auth_credentials.as_ref(),
        max_bytes: state.borrow().borrow::<ResourceBudget>().0,
        response_side_effects: Some(storage_effects.as_ref()),
        http_cache: Some(&http_cache),
        cache_partition,
        request_policy: Some(&request_policy),
        response_policy: Some(&|context, target, headers| {
            crate::resource_policy::embedder_allowed(embedder_policy, context, target, headers)
        }),
        headers,
        context: Some(context),
        client_hints: Some(&hints),
        jar: Some(&mut local),
        ..Default::default()
    };
    // data: URLs go through the Fetch data: URL processor (base64, percent-encoded and
    // raw payloads) and keep their MIME type, like a network response's Content-Type.
    let response = if let Some(image) = promoted_image {
        Some(image)
    } else if target
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
    {
        turbo_dom_layout::image::decode_data_url(&target).map(|data| FetchedBytes {
            final_url: target.clone(),
            bytes: data.bytes,
            status: 200,
            content_type: data.mime,
        })
    } else if target.starts_with("blob:") {
        blob_urls::image(&state.borrow(), &target, &metadata)
    } else {
        fetch_typed_bytes(&target, opts).await.ok()
    };
    jar.borrow_mut().merge_request_changes(local);
    let Some(response) = response else {
        return ImageOut::default();
    };
    match natural_image_size(&response.bytes, &response.content_type) {
        Some((width, height, ratio)) => {
            asset.finish(response.final_url.clone(), response.bytes);
            ImageOut {
                url: response.final_url,
                status: response.status,
                width,
                height,
                ratio,
                ok: true,
            }
        }
        None => ImageOut {
            url: response.final_url,
            status: response.status,
            ..Default::default()
        },
    }
}

/// A `data:` image source decoded synchronously (turbo-surf#38): Chrome loads a data:
/// image the moment its source is set, so its state is final before any script reads it.
#[op2]
#[serde]
fn op_decode_data_image(#[string] url: String) -> ImageOut {
    let size = turbo_dom_layout::image::decode_data_url(&url)
        .and_then(|data| natural_image_size(&data.bytes, &data.mime));
    match size {
        Some((width, height, ratio)) => ImageOut {
            url,
            status: 200,
            width,
            height,
            ratio,
            ok: true,
        },
        None => ImageOut {
            url,
            ..Default::default()
        },
    }
}

/// Whether an `<img>` response decodes, and its `naturalWidth`/`naturalHeight`, as Chrome
/// 156 decides them (turbo-surf#30, `tests/fixtures/image_formats_chrome156.json`): the
/// shared turbo-dom-layout probe sizes every raster format Chrome shows (PNG, JPEG, GIF,
/// WebP, BMP, ICO/CUR, AVIF; EXIF orientation applied) from its bytes whatever the
/// declared type or HTTP status, while SVG is decoded only when served as
/// `image/svg+xml` and an `image/svg+xml` response is never sniffed as a raster.
fn natural_image_size(bytes: &[u8], content_type: &str) -> Option<(u32, u32, Option<f32>)> {
    use turbo_dom_layout::{image, svg};
    let essence = content_type.split(';').next().unwrap_or("").trim();
    let natural = if essence.eq_ignore_ascii_case("image/svg+xml") {
        svg::is_svg(bytes)
            .then(|| image::probe_natural(bytes))
            .flatten()
    } else {
        // The raster sniff alone: probe_natural would try SVG markup first.
        image::sniff(bytes)
            .and_then(|_| image::probe(bytes))
            .map(|intrinsic| intrinsic.displayed(true))
    }?;
    Some((natural.width, natural.height, natural.natural_ratio))
}

// Each frame owns its native tree and JS browser APIs in its own V8 context.
// The host retains contexts only until page reset/runtime destruction.
#[derive(Default)]
struct FrameContextMarker;
struct NativePageModuleContext;

fn retire_module_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) {
    JsRuntime::detach_module_context(scope, context);
    context.remove_slot::<NativePageModuleContext>();
    let state = JsRuntime::op_state_from(scope);
    state
        .borrow()
        .borrow::<ModuleStages>()
        .0
        .borrow_mut()
        .retain(|stage| v8::Local::new(scope, &stage.context) != context);
    if let Some(owner) = context.get_slot::<CspHandle>() {
        let state = JsRuntime::op_state_from(scope);
        state
            .borrow()
            .borrow::<InlineModules>()
            .0
            .borrow_mut()
            .retain(|_, source| source.owner != owner.id);
    }
}

struct FrameDocumentUrl(String);
struct AuxiliaryFallbackBase(String);
struct FrameDocumentLocation(String);
struct FrameDocumentSourceUrl(String);
struct FrameDepth(u32);
/// The frame nesting depth the realm's bootstrap reads (turbo-surf#83: a private
/// slot, not a page-writable `__depth` global).
struct BootstrapDepth(u32);
struct FrameParent(v8::Weak<v8::Context>);
struct FrameHost(v8::Weak<v8::Object>);
#[cfg_attr(not(turbo_surf_native_proxy), allow(dead_code))]
struct FrameNavigator(v8::Weak<v8::Function>);
struct FrameConfigured;
#[derive(Clone, Copy, Default)]
struct FrameSandbox {
    opaque: bool,
    scripts_blocked: bool,
    origin_restricted: bool,
    storage_access_blocked: bool,
    top_navigation_without_activation_blocked: bool,
    forms_blocked: bool,
    popups_blocked: bool,
    modals_blocked: bool,
    /// The sandboxed pointer lock browsing context flag (no `allow-pointer-lock`).
    pointer_lock_blocked: bool,
    top_navigation_without_activation_permitted: bool,
    /// The sandboxed document.domain browsing context flag: every sandbox sets it,
    /// whatever its allow tokens.
    document_domain_blocked: bool,
}
impl FrameSandbox {
    fn apply_csp(&mut self, policy: &crate::csp::Policy) {
        if let Some((scripts, origin)) = policy.sandbox_restrictions() {
            self.scripts_blocked |= scripts;
            self.document_domain_blocked = true;
            self.opaque |= origin;
            self.origin_restricted |= origin;
            self.storage_access_blocked |= policy.blocks_storage_access();
            self.forms_blocked |= policy.blocks_form_submission();
            self.popups_blocked |= policy.blocks_auxiliary_open();
            self.modals_blocked |= policy.blocks_modal_dialogs();
            self.pointer_lock_blocked |= policy.blocks_pointer_lock();
            self.top_navigation_without_activation_blocked |=
                policy.blocks_top_navigation_without_activation();
            self.top_navigation_without_activation_permitted |=
                !policy.blocks_top_navigation_without_activation();
        }
    }
    fn from_host(
        scope: &mut v8::PinScope,
        parent: v8::Local<v8::Context>,
        host: v8::Local<v8::Object>,
    ) -> Self {
        let inherited = parent
            .get_slot::<FrameSandbox>()
            .map_or(Self::default(), |flags| *flags);
        let mut flags = Self {
            opaque: inherited.origin_restricted,
            origin_restricted: inherited.origin_restricted,
            scripts_blocked: inherited.scripts_blocked,
            storage_access_blocked: inherited.storage_access_blocked,
            forms_blocked: inherited.forms_blocked,
            popups_blocked: inherited.popups_blocked,
            modals_blocked: inherited.modals_blocked,
            pointer_lock_blocked: inherited.pointer_lock_blocked,
            top_navigation_without_activation_blocked: inherited
                .top_navigation_without_activation_blocked,
            top_navigation_without_activation_permitted: inherited
                .top_navigation_without_activation_permitted,
            document_domain_blocked: inherited.document_domain_blocked,
        };
        if let Some(attribute) = crate::browser_env::node_attribute(scope, host, "sandbox") {
            flags.document_domain_blocked = true;
            let tokens = attribute.to_ascii_lowercase();
            let tokens = tokens.split_ascii_whitespace().collect::<Vec<_>>();
            flags.popups_blocked |= !tokens.contains(&"allow-popups");
            flags.modals_blocked |= !tokens.contains(&"allow-modals");
            flags.opaque |= !tokens.contains(&"allow-same-origin");
            flags.origin_restricted |= !tokens.contains(&"allow-same-origin");
            flags.scripts_blocked |= !tokens.contains(&"allow-scripts");
            flags.forms_blocked |= !tokens.contains(&"allow-forms");
            flags.pointer_lock_blocked |= !tokens.contains(&"allow-pointer-lock");
            flags.top_navigation_without_activation_blocked |=
                !tokens.contains(&"allow-top-navigation");
            flags.top_navigation_without_activation_permitted |=
                tokens.contains(&"allow-top-navigation");
            flags.storage_access_blocked |=
                !tokens.contains(&"allow-storage-access-by-user-activation");
        }
        flags
    }
}
struct FrameEnvironment(v8::Weak<v8::Object>);
/// Whether this realm's agent cluster is origin-keyed (`window.originAgentCluster`).
struct AgentClusterKeyed(bool);
/// The document a navigation installed as this realm's browsing-context document;
/// inert documents created in the realm never carry its policy-derived state.
struct ActiveDocument(v8::Weak<v8::Object>);

/// What the binding's Document reads from the response that created it.
struct DocumentFacts {
    last_modified: Option<f64>,
    keyed: bool,
    /// Whether the binding takes `keyed` as the response's agent cluster decision: only a
    /// secure context honours `Origin-Agent-Cluster`; elsewhere the binding's default stands.
    secure: bool,
    domain_sandboxed: bool,
    /// The creator document whose origin an initial about:blank / srcdoc child shares
    /// (Blink's shared `SecurityOrigin`), so `document.domain` relaxes both (turbo-surf#116).
    creator: Option<v8::Global<v8::Object>>,
}
impl DocumentFacts {
    /// A navigation response: its own headers, and this browsing context group's
    /// historical agent cluster keying for the response origin.
    fn response(
        scope: &mut v8::PinScope,
        context: v8::Local<v8::Context>,
        url: &str,
        headers: &[(String, String)],
    ) -> Self {
        let opaque = window_is_opaque(scope, context);
        let keyed = JsRuntime::op_state_from(scope)
            .borrow_mut()
            .borrow_mut::<crate::document_facts::AgentClusters>()
            .keyed(url, opaque, headers, trustworthy_url(url));
        Self {
            last_modified: crate::document_facts::last_modified(headers),
            keyed,
            secure: trustworthy_url(url),
            domain_sandboxed: sandboxed_document_domain(context),
            creator: None,
        }
    }
    /// srcdoc and about:blank documents have no response; they join their
    /// creator's agent cluster (an opaque sandboxed one is always origin-keyed).
    fn inherited(
        scope: &mut v8::PinScope,
        context: v8::Local<v8::Context>,
        parent: v8::Local<v8::Context>,
    ) -> Self {
        let opaque = window_is_opaque(scope, context);
        let keyed = opaque
            || parent
                .get_slot::<AgentClusterKeyed>()
                .is_none_or(|keyed| keyed.0);
        // An opaque (sandboxed) child has its own origin; it shares nothing.
        let creator = (!opaque)
            .then(|| parent.get_slot::<ActiveDocument>())
            .flatten()
            .and_then(|document| document.0.to_global(scope));
        Self {
            last_modified: None,
            keyed,
            // A child sharing its creator's origin reads the creator's clustering; an opaque
            // one is no secure context and keeps the binding's default.
            secure: false,
            domain_sandboxed: sandboxed_document_domain(context),
            creator,
        }
    }
}
fn sandboxed_document_domain(context: v8::Local<v8::Context>) -> bool {
    context
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.document_domain_blocked)
}
/// Record `facts` on the realm's freshly installed document, before guest code runs.
fn install_document_facts(scope: &mut v8::PinScope, facts: DocumentFacts) {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let key = v8::String::new(scope, "document").unwrap();
    let Some(document) = global
        .get(scope, key.into())
        .and_then(|value| value.to_object(scope))
    else {
        return;
    };
    crate::browser_env::set_document_last_modified(scope, document, facts.last_modified);
    if facts.secure {
        crate::browser_env::set_document_origin_keyed(scope, document, facts.keyed);
    }
    crate::browser_env::set_document_domain_sandboxed(scope, document, facts.domain_sandboxed);
    if let Some(creator) = facts.creator {
        let creator = v8::Local::new(scope, creator);
        crate::browser_env::share_document_domain(scope, document, creator);
    }
    context.set_slot(Rc::new(AgentClusterKeyed(facts.keyed)));
    context.set_slot(Rc::new(ActiveDocument(v8::Weak::new(scope, document))));
}
#[derive(Default)]
struct HostCapabilities(
    std::cell::RefCell<std::collections::HashMap<String, v8::Weak<v8::Function>>>,
);

#[op2(nofast, reentrant)]
fn op_set_host_capabilities(
    scope: &mut v8::PinScope,
    record: v8::Local<v8::Object>,
) -> Result<(), JsErrorBox> {
    let Some(context) = record.get_creation_context(scope) else {
        return Err(JsErrorBox::generic(
            "native host capability context unavailable",
        ));
    };
    let capabilities = context.get_slot::<HostCapabilities>().unwrap_or_else(|| {
        let capabilities = Rc::new(HostCapabilities::default());
        context.set_slot(capabilities.clone());
        capabilities
    });
    let mut functions = Vec::new();
    if let Some(names) = record.get_own_property_names(scope, Default::default()) {
        for index in 0..names.length() {
            let Some(key) = names.get_index(scope, index) else {
                continue;
            };
            let name = key.to_rust_string_lossy(scope);
            if let Some(function) = record
                .get(scope, key)
                .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
            {
                if name == "snapshotFormValue" {
                    // Imported host ops can run in the parent context. The reader
                    // must belong to its actual document, without rooting a child.
                    let scope = &mut v8::ContextScope::new(scope, context);
                    if !crate::browser_env::install_form_value_reader(scope, function) {
                        return Err(JsErrorBox::generic(
                            "native form value capability initialization interrupted",
                        ));
                    }
                }
                if let Some(function) = crate::context_ownership::function(scope, function) {
                    functions.push((name, function));
                }
            }
        }
    }
    let has_csp_queue = functions
        .iter()
        .any(|(name, _)| name == "queueCspViolation");
    capabilities.0.borrow_mut().extend(functions);
    if has_csp_queue {
        let scope = &mut v8::ContextScope::new(scope, context);
        flush_csp_bootstrap(scope, context);
    }
    Ok(())
}

/// Window timer scheduling for an owning session. Virtual time remains the crawler default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WindowTimerMode {
    #[default]
    Virtual,
    /// Fire timers only after their monotonic deadline, including during hydration.
    RealTime,
}

/// Host-owned policy installed before any document or frame script executes.
///
/// Not `Copy`: the optional gesture defaults are boxed so this struct stays one
/// pointer wider than before rather than embedding the whole profile patch, keeping
/// it cheap on the deep Page-initialization stack (the V8 isolate bring-up recurses
/// close to the thread stack limit).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageSessionOptions {
    /// Enable browser-style top-level icon requests for this retained Page.
    pub fetch_favicons: bool,
    pub initial_hydration_goal: InitialHydrationGoal,
    pub initial_hydration_deadline: Option<std::time::Instant>,
    /// Explicit per-runtime override; otherwise inherit the browsing profile's
    /// animation presentation policy. Installed before every Window's scripts.
    pub animation_policy: Option<crate::AnimationPolicy>,
    /// Initial host-owned layout viewport, installed before page scripts.
    pub viewport: Option<[u32; 2]>,
    /// Resolve once before the new Page's scripts; later navigation retains position.
    pub initial_cursor: Option<InitialCursorPolicy>,
    /// Page-layer gesture-profile override (issue #541). Retained across navigation
    /// like the other session options; the request/action layers merge on top of it
    /// when a gesture is planned. `None` leaves the library `human-v1` baseline.
    pub gesture_defaults: Option<Box<crate::gesture_profiles::GestureProfilePatch>>,
    /// Optional response-body byte cap for page resources and module graphs.
    pub max_resource_bytes: Option<usize>,
    pub window_timer_mode: WindowTimerMode,
    /// Cap this initial hydration without shortening later operation budgets.
    /// Consumed on open; later document navigations retain the other session options.
    pub initial_hydration_budget_ms: Option<u64>,
}

/// Retained Page-layer gesture-profile override, stored on the owner at creation and
/// kept across navigation (issue #541). Consumed by the gesture planner layering.
struct GestureDefaults(
    #[allow(dead_code)] Option<Box<crate::gesture_profiles::GestureProfilePatch>>,
);

struct ResourceBudget(Option<usize>);

#[derive(Default)]
struct WindowTimerNesting {
    level: std::cell::Cell<u32>,
    /// Whether a timer task (with its microtask checkpoint) is running in this realm.
    task: std::cell::Cell<bool>,
    /// The task base this realm published for its running timer task; cleared when
    /// the outermost task ends, so a later task never reads a stale one (#128).
    published: std::cell::Cell<Option<f64>>,
}

fn window_timer_nesting(context: v8::Local<v8::Context>) -> Rc<WindowTimerNesting> {
    context.get_slot::<WindowTimerNesting>().unwrap_or_else(|| {
        let nesting = Rc::new(WindowTimerNesting::default());
        context.set_slot(nesting.clone());
        nesting
    })
}

#[op2(fast)]
fn op_timer_nesting(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> u32 {
    document
        .get_creation_context(scope)
        .map_or(0, |context| window_timer_nesting(context).level.get())
}

#[op2(fast)]
fn op_timer_task_active(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document
        .get_creation_context(scope)
        .is_some_and(|context| window_timer_nesting(context).task.get())
}

/// Publish `document`'s realm's timer-task base (NaN for a rendering task) agent-wide.
#[op2(fast)]
fn op_timer_publish_task_base(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    base: f64,
) {
    let Some(context) = document.get_creation_context(scope) else {
        return;
    };
    let nesting = window_timer_nesting(context);
    nesting.published.set(Some(base));
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    *state.borrow::<TimerClock>().task_base.borrow_mut() = Some(PublishedTaskBase { nesting });
}

/// The agent's running timer-task base, or NaN outside a (non-rendering) timer task.
/// The publisher's task must still be running (its base is cleared when it ends).
#[op2(fast)]
fn op_timer_agent_task_base(state: &mut OpState) -> f64 {
    state
        .borrow::<TimerClock>()
        .active_task_base()
        .unwrap_or(f64::NAN)
}

#[op2(fast)]
fn op_timer_set_nesting(scope: &mut v8::PinScope, document: v8::Local<v8::Object>, level: u32) {
    if let Some(context) = document.get_creation_context(scope) {
        window_timer_nesting(context).level.set(level);
    }
}

// Keep a Window's timer task active through its complete microtask checkpoint.
// A native guard also clears it on watchdog errors without executing more JS or
// retaining the owning frame context after the checkpoint.
struct WindowTimerTask {
    context: v8::Global<v8::Context>,
    nesting: Rc<WindowTimerNesting>,
    previous: u32,
    previous_task: bool,
}
impl WindowTimerTask {
    fn new(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) -> Self {
        let nesting = window_timer_nesting(context);
        let previous = nesting.level.get();
        let previous_task = nesting.task.replace(true);

        Self {
            context: v8::Global::new(scope, context),
            nesting,
            previous,
            previous_task,
        }
    }
}
impl Drop for WindowTimerTask {
    fn drop(&mut self) {
        self.nesting.level.set(self.previous);
        self.nesting.task.set(self.previous_task);
        if !self.previous_task {
            self.nesting.published.set(None);
        }
    }
}

#[derive(Default)]
struct WindowTimerTurn {
    fired: u32,
    deadline: Option<tokio::time::Instant>,
    _task: Option<WindowTimerTask>,
}

struct TimerClock {
    mode: WindowTimerMode,
    started: std::time::Instant,
    advance: std::cell::Cell<f64>,
    resource_cursor: std::cell::Cell<usize>,
    /// One task order across the agent's Window realms: timers and posted
    /// messages with the same deadline run in the order they were queued.
    sequence: std::cell::Cell<f64>,
    /// The running timer task's base clock, agent-wide: a timer queued in any
    /// same-agent realm during that task counts from it (turbo-surf#128). Valid only
    /// while the publishing realm's task is still active.
    task_base: std::cell::RefCell<Option<PublishedTaskBase>>,
}
/// The realm whose running timer task published the agent's task base. It is not
/// limited to same-origin readers: a srcdoc frame's security token differs while it
/// loads, and the frame-load-order Chrome 156 control needs the shared base there.
struct PublishedTaskBase {
    nesting: Rc<WindowTimerNesting>,
}

impl TimerClock {
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0 + self.advance.get()
    }
    fn active_task_base(&self) -> Option<f64> {
        self.task_base
            .borrow()
            .as_ref()
            .filter(|published| published.nesting.task.get())
            .and_then(|published| published.nesting.published.get())
    }
    fn posted_message_due(&self, source: v8::Local<v8::Context>) -> f64 {
        if self.mode == WindowTimerMode::Virtual {
            // Match the private Window timer clock: the current realm's task,
            // then its agent's active task, then elapsed time outside a task.
            let local = source
                .get_slot::<WindowTimerNesting>()
                .filter(|nesting| nesting.task.get())
                .and_then(|nesting| nesting.published.get());
            if let Some(base) = local
                .filter(|base| base.is_finite())
                .or_else(|| self.active_task_base().filter(|base| base.is_finite()))
            {
                return base;
            }
        }
        self.now()
    }
    fn next_sequence(&self) -> f64 {
        let next = self.sequence.get() + 1.0;
        self.sequence.set(next);
        next
    }
}
impl Default for TimerClock {
    fn default() -> Self {
        Self {
            mode: WindowTimerMode::default(),
            started: std::time::Instant::now(),
            advance: std::cell::Cell::new(0.0),
            resource_cursor: std::cell::Cell::new(0),
            sequence: std::cell::Cell::new(0.0),
            task_base: std::cell::RefCell::new(None),
        }
    }
}
#[op2(fast)]
fn op_window_timers_realtime(state: &mut OpState) -> bool {
    state.borrow::<TimerClock>().mode == WindowTimerMode::RealTime
}
#[op2(fast)]
fn op_timer_clock(state: &mut OpState) -> f64 {
    state.borrow::<TimerClock>().now()
}
#[op2(fast)]
fn op_task_sequence(state: &mut OpState) -> f64 {
    state.borrow::<TimerClock>().next_sequence()
}
#[op2(fast)]
fn op_timer_offset(state: &mut OpState) -> f64 {
    state.borrow::<TimerClock>().advance.get()
}
#[op2(fast)]
fn op_timer_advance(state: &mut OpState, due: f64) {
    let clock = state.borrow::<TimerClock>();
    if clock.mode == WindowTimerMode::Virtual && due.is_finite() {
        clock.advance.set(
            clock
                .advance
                .get()
                .max(due - clock.started.elapsed().as_secs_f64() * 1000.0),
        );
    }
}

/// A realm's `[due, sequence]` next-timer pair. A finite deadline is required; a
/// missing or non-finite sequence orders first rather than stalling the timer.
fn timer_order_key(scope: &mut v8::PinScope, value: v8::Local<v8::Value>) -> Option<(f64, f64)> {
    let pair = v8::Local::<v8::Array>::try_from(value).ok()?;
    let due = pair.get_index(scope, 0)?;
    let due = due.is_number().then(|| due.number_value(scope)).flatten()?;
    let sequence = pair.get_index(scope, 1)?;
    let sequence = sequence
        .is_number()
        .then(|| sequence.number_value(scope))
        .flatten()
        .filter(|sequence| sequence.is_finite())
        .unwrap_or(0.0);
    due.is_finite().then_some((due, sequence))
}

fn window_timer_deadline(clock: &TimerClock, due: f64) -> Option<tokio::time::Instant> {
    if !due.is_finite() {
        return None;
    }
    let seconds = ((due - clock.advance.get()) / 1000.0).max(0.0);
    let delay = std::time::Duration::try_from_secs_f64(seconds).ok()?;
    clock
        .started
        .checked_add(delay)
        .map(tokio::time::Instant::from_std)
}

fn window_timer_contexts(rt: &JsRuntime) -> Vec<v8::Global<v8::Context>> {
    let mut contexts = vec![rt.main_context()];
    contexts.extend(secondary_window_contexts(&rt.op_state().borrow()));
    contexts
}

fn auxiliary_task_contexts(
    rt: &mut JsRuntime,
    owner: Option<u64>,
) -> Result<Vec<v8::Global<v8::Context>>, String> {
    let contexts = window_timer_contexts(rt);
    let Some(owner) = owner else {
        return Ok(contexts);
    };
    deno_core::scope!(scope, rt);
    let root = auxiliary_pages::context(
        scope,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(owner),
    )?;
    Ok(contexts
        .into_iter()
        .filter(|context| {
            let context = v8::Local::new(scope, context);
            context.get_slot::<FrameRetired>().is_none()
                && auxiliary_pages::in_target_tree(scope, context, root)
        })
        .collect())
}

fn poll_auxiliary_document_tasks(
    rt: &mut JsRuntime,
    owner: Option<u64>,
    cx: &mut std::task::Context<'_>,
    timer_wake: &mut Option<(tokio::time::Instant, std::pin::Pin<Box<tokio::time::Sleep>>)>,
) -> Result<bool, String> {
    if indexeddb_store::run_task_for(rt, owner)? {
        return Ok(true);
    }
    let contexts = auxiliary_task_contexts(rt, owner)?;
    // Auxiliary navigation must service real document tasks while its resource
    // promise is pending, without advancing clocks or admitting another Page.
    let real_timers =
        rt.op_state().borrow().borrow::<TimerClock>().mode == WindowTimerMode::RealTime;
    let turn = if real_timers {
        run_next_window_timer_in(rt, false, contexts.clone())
    } else {
        WindowTimerTurn::default()
    };
    if turn.fired > 0 {
        checkpoint_window_timer_turn(rt, &turn)?;
        return Ok(true);
    }
    if run_background_resource_task_in(rt, contexts) > 0 {
        checkpoint_window_timer(rt)?;
        return Ok(true);
    }
    Ok(park_on_window_timer_deadline(cx, timer_wake, turn.deadline).is_some())
}

fn run_next_window_timer(rt: &mut JsRuntime, allow_advance: bool) -> WindowTimerTurn {
    let contexts = window_timer_contexts(rt);
    run_next_window_timer_in(rt, allow_advance, contexts)
}

fn run_next_window_timer_in(
    rt: &mut JsRuntime,
    allow_advance: bool,
    contexts: Vec<v8::Global<v8::Context>>,
) -> WindowTimerTurn {
    deno_core::scope!(scope, rt);
    // Earliest deadline first; equal deadlines in agent-wide queueing order.
    let mut next: Option<((f64, f64), v8::Local<v8::Context>)> = None;
    for context in contexts {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some()
            || context
                .get_slot::<private_boundary::Infrastructure>()
                .is_some()
        {
            continue;
        }
        let active = &mut v8::ContextScope::new(scope, context);
        let _ = call_frame_helper(active, "deliverEmulationState", &[]);
        let Some(key) = call_frame_helper(active, "timerNextDue", &[])
            .and_then(|value| timer_order_key(active, value))
        else {
            continue;
        };
        if next.as_ref().is_none_or(|(previous, _)| key < *previous) {
            next = Some((key, context));
        }
    }
    let Some(((due, _), context)) = next else {
        return WindowTimerTurn::default();
    };
    if !allow_advance {
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        let clock = state.borrow::<TimerClock>();
        let now = clock.started.elapsed().as_secs_f64() * 1000.0 + clock.advance.get();
        if due > now {
            return WindowTimerTurn {
                deadline: window_timer_deadline(clock, due),
                ..Default::default()
            };
        }
    }
    #[cfg(all(test, not(turbo_surf_native_proxy)))]
    admission_cancellation_tests::timer_admission_fence(scope, due);
    admit_window_timer(scope, context)
}

fn admit_window_timer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> WindowTimerTurn {
    let task = WindowTimerTask::new(scope, context);
    let active = &mut v8::ContextScope::new(scope, context);
    let fired = async_owner::with_document_admission(active, context, |active| {
        call_frame_helper(active, "runNextTimer", &[])
            .and_then(|value| value.uint32_value(active))
            .unwrap_or(0)
    })
    .unwrap_or_else(|error| {
        #[cfg(all(test, not(turbo_surf_native_proxy)))]
        admission_cancellation_tests::observe_timer_caller_error(active);
        if let async_owner::AdmissionError::Authority(error) = error {
            async_owner::task_failure(active, format!("Timer owner admission: {error}"));
        }
        0
    });
    WindowTimerTurn {
        fired,
        deadline: None,
        _task: Some(task),
    }
}
// Each callback is a Window task: finish its complete microtask queue before
// selecting another timer, including timers owned by a different frame realm.
fn checkpoint_window_timer(rt: &mut JsRuntime) -> Result<(), String> {
    rt.v8_isolate().perform_microtask_checkpoint();
    if rt.v8_isolate().is_execution_terminating() {
        return Err("Timer task microtasks were interrupted".into());
    }
    Ok(())
}

fn checkpoint_window_timer_turn(rt: &mut JsRuntime, turn: &WindowTimerTurn) -> Result<(), String> {
    checkpoint_window_timer(rt)?;
    if let Some(task) = &turn._task {
        rt.scoped_rejection_checkpoint(&task.context)
            .map_err(|error| error.to_string())?;
    }
    if rt.v8_isolate().is_execution_terminating() {
        return Err("Timer task microtasks were interrupted".into());
    }
    Ok(())
}

fn run_window_timers(rt: &mut JsRuntime, max: u32) -> Result<u32, String> {
    Ok(run_window_timer_tasks(rt, max, false)?.fired)
}

fn run_window_timer_tasks(
    rt: &mut JsRuntime,
    max: u32,
    interleave: bool,
) -> Result<async_owner::QuiescenceTurn, String> {
    checkpoint_window_timer(rt)?;
    let allow_advance =
        rt.op_state().borrow().borrow::<TimerClock>().mode == WindowTimerMode::Virtual;
    let mut total = 0;
    while total < max {
        let turn = if async_owner::enabled(rt) {
            let root = auxiliary_pages::event_log(&rt.op_state().borrow())
                .root()
                .ok_or("Native timer root is unavailable")?
                .parse::<u64>()
                .map_err(|_| "Native timer root is invalid")?;
            let selection = async_owner::selection(rt, root)?;
            if interleave {
                if crate::shim_bindings::pending_in(rt, &selection.contexts) {
                    return Ok(async_owner::QuiescenceTurn {
                        fired: total,
                        busy: true,
                        host_reply: true,
                    });
                }
                if selected_document_tasks::run_selected_tasks(rt, &selection.targets)? {
                    checkpoint_window_timer(rt)?;
                    continue;
                }
            }
            run_next_window_timer_in(
                rt,
                allow_advance && selection.pending_ops == 0,
                selection.contexts,
            )
        } else {
            run_next_window_timer(rt, allow_advance)
        };
        if turn.fired == 0 {
            break;
        }
        total += turn.fired;
        checkpoint_window_timer_turn(rt, &turn)?;
    }
    Ok(async_owner::QuiescenceTurn {
        fired: total,
        ..Default::default()
    })
}

fn run_next_background_resource_task(rt: &mut JsRuntime) -> u32 {
    let contexts = window_timer_contexts(rt);
    run_background_resource_task_in(rt, contexts)
}

fn run_background_resource_task_in(
    rt: &mut JsRuntime,
    contexts: Vec<v8::Global<v8::Context>>,
) -> u32 {
    if contexts.is_empty() {
        return 0;
    }
    let start = rt
        .op_state()
        .borrow()
        .borrow::<TimerClock>()
        .resource_cursor
        .get()
        % contexts.len();
    deno_core::scope!(scope, rt);
    for offset in 0..contexts.len() {
        let index = (start + offset) % contexts.len();
        let context = &contexts[index];
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some()
            || context
                .get_slot::<private_boundary::Infrastructure>()
                .is_some()
        {
            continue;
        }
        let active = &mut v8::ContextScope::new(scope, context);
        let caught = std::pin::pin!(v8::TryCatch::new(active));
        let active = &mut caught.init();
        let fired = async_owner::with_document_admission(active, context, |active| {
            call_frame_helper(active, "runNextBackgroundResourceTask", &[])
                .and_then(|value| value.uint32_value(active))
                .unwrap_or(0)
        })
        .unwrap_or_else(|error| {
            if let async_owner::AdmissionError::Authority(error) = error {
                async_owner::task_failure(active, format!("Resource owner admission: {error}"));
            }
            0
        });
        if fired > 0 || active.has_caught() {
            JsRuntime::op_state_from(active)
                .borrow()
                .borrow::<TimerClock>()
                .resource_cursor
                .set(index + 1);
        }
        if active.has_caught() {
            // The queue removes a task before invoking it; an exception must
            // not retain its callback or discard later networking tasks.
            eprintln!("[render] background resource task failed");
            return 1;
        }
        if fired > 0 {
            return 1;
        }
    }
    0
}

struct FrameRetired;
// Directly discarded frames lose their media-query factory; descendants remain
// retained inactive contexts. Both still stop all native work and have no layout.
struct FrameDirectRetirement;
struct FailFrameInitializationForTesting;
struct FailedFrameInitializationForTesting;

struct WindowMessageLimits {
    max_messages: usize,
    max_bytes: usize,
}
impl Default for WindowMessageLimits {
    fn default() -> Self {
        Self {
            max_messages: 4096,
            max_bytes: 64 * 1024 * 1024,
        }
    }
}
#[derive(Default)]
struct FrameContexts {
    init_script: String,
    engine_init_script: String,
    contexts: Vec<v8::Global<v8::Context>>,
    core: Option<v8::Global<v8::Value>>,
    messages: std::collections::VecDeque<WindowMessage>,
    message_limits: WindowMessageLimits,
    next_document: u32,
    documents: std::collections::HashMap<u32, FrameDocument>,
    next_script: u32,
    scripts: std::collections::HashMap<u32, FrameScriptResponse>,
}
#[derive(Clone)]
struct FrameDocument {
    history_state: Option<Rc<crate::crypto_clone::CloneSnapshot>>,
    local: Option<frame_history::LocalDocument>,
    history_action: Option<u64>,
    request: Option<frame_history::Request>,
    response_metadata: crate::DocumentResponseMetadata,
    partition: Option<Rc<CredentiallessPartition>>,
    url: String,
    html: String,
    headers: Vec<(String, String)>,
}

fn decode_data_document(url: &str) -> Option<(String, String)> {
    use base64::Engine;
    let url = url.strip_prefix("data:")?.split('#').next()?;
    let (metadata, payload) = url.split_once(',')?;
    let mut bytes = Vec::with_capacity(payload.len());
    let input = payload.as_bytes();
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' && index + 2 < input.len() {
            let high = (input[index + 1] as char).to_digit(16);
            let low = (input[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                bytes.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        bytes.push(input[index]);
        index += 1;
    }
    let fields = metadata.split(';').collect::<Vec<_>>();
    if fields
        .last()
        .is_some_and(|field| field.eq_ignore_ascii_case("base64"))
    {
        bytes.retain(|byte| !byte.is_ascii_whitespace());
        let config = base64::engine::general_purpose::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent);
        bytes = base64::engine::general_purpose::GeneralPurpose::new(
            &base64::alphabet::STANDARD,
            config,
        )
        .decode(bytes)
        .ok()?;
    }
    let mime = fields
        .first()
        .copied()
        .filter(|value| !value.is_empty())
        .unwrap_or("text/plain")
        .to_ascii_lowercase();
    let encoding = fields
        .iter()
        .find_map(|field| field.strip_prefix("charset="))
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (body, _, _) = encoding.decode(&bytes);
    let body = match mime.as_str() {
        "text/html" => body.into_owned(),
        "text/plain" => format!(
            "<html><head></head><body><pre>{}</pre></body></html>",
            body.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        ),
        _ => return None,
    };
    Some((body, mime))
}

struct FrameScriptResponse {
    muted_errors: bool,
    request_url: String,
    url: String,
    code: String,
}
#[derive(Clone, serde::Serialize)]
struct FrameScriptSpec {
    index: usize,
    src: Option<String>,
    code: String,
    #[serde(skip)]
    code_units: Vec<u16>,
    source: String,
    line: usize,
    column: usize,
    asynchronous: bool,
    deferred: bool,
    module: bool,
    crossorigin: Option<String>,
    integrity: String,
}
struct FrameScriptPolicy {
    inline: Vec<Vec<u16>>,
    external: std::collections::HashSet<String>,
    scripts: Vec<FrameScriptSpec>,
    base: String,
}

// Tree supplies executable nodes/attributes; this source-only scan retains the
// opening-tag offsets that rtdom does not expose. Quoted '>' and raw-text content
// cannot shift the location into an attribute or a preceding script.
fn script_source_bodies(html: &str) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut cursor = 0;
    let mut bodies = Vec::new();
    while let Some(relative) = lower[cursor..].find('<') {
        let start = cursor + relative;
        if lower[start..].starts_with("<!--") {
            cursor = lower[start + 4..]
                .find("-->")
                .map_or(html.len(), |end| start + 4 + end + 3);
            continue;
        }
        let mut name_end = start + 1;
        while name_end < bytes.len() && bytes[name_end].is_ascii_alphanumeric() {
            name_end += 1;
        }
        let name = &lower[start + 1..name_end];
        let mut end = name_end;
        let mut quote = None;
        while end < bytes.len() {
            match (quote, bytes[end]) {
                (Some(q), c) if q == c => quote = None,
                (None, b'\'' | b'"') => quote = Some(bytes[end]),
                (None, b'>') => break,
                _ => (),
            }
            end += 1;
        }
        cursor = (end + 1).min(html.len());
        if name == "plaintext" {
            break;
        }
        if !matches!(
            name,
            "script" | "style" | "textarea" | "title" | "xmp" | "iframe" | "noembed" | "noframes"
        ) {
            continue;
        }
        let closing = format!("</{name}");
        let mut close = cursor;
        loop {
            let Some(relative) = lower[close..].find(&closing) else {
                close = html.len();
                break;
            };
            close += relative;
            let delimiter = bytes.get(close + closing.len());
            if delimiter.is_none_or(|c| c.is_ascii_whitespace() || matches!(*c, b'>' | b'/')) {
                break;
            }
            close += closing.len();
        }
        if name == "script" {
            bodies.push((cursor, close));
        }
        cursor = close;
    }
    bodies
}

impl FrameScriptPolicy {
    fn from_html_units(units: &[u16], url: &str, base_policy: &crate::csp::Policy) -> Self {
        let html = String::from_utf16_lossy(units);
        let tree = turbo_dom_parser::rtdom::tree::Tree::parse_utf16(units);
        let base = tree
            .query_selector_all("base[href]")
            .iter()
            .copied()
            .find(|node| tree.namespace_id(*node) == 0 && tree.local_name(*node) == Some("base"))
            .and_then(|node| tree.get_attribute(node, "href"))
            .and_then(|href| resolve(url, href))
            .filter(|target| {
                url::Url::parse(target)
                    .is_ok_and(|url| !matches!(url.scheme(), "data" | "javascript"))
                    && base_policy.allows_request("base-uri", target, "", false)
            })
            .unwrap_or_else(|| url.to_string());
        let normalized = html.replace("\r\n", "\n").replace('\r', "\n");
        let bodies = script_source_bodies(&normalized);
        let mut next_body = 0;
        let mut inline = Vec::new();
        let mut external = std::collections::HashSet::new();
        let mut scripts = Vec::new();
        for (index, &node) in tree.query_selector_all("script").iter().enumerate() {
            let code_units = tree.text_content_utf16(node);
            let code = String::from_utf16_lossy(&code_units);
            let location = bodies
                .iter()
                .enumerate()
                .skip(next_body)
                .find(|(_, (start, end))| normalized[*start..*end] == code)
                .map(|(index, (start, _))| {
                    next_body = index + 1;
                    *start
                });
            let kind = tree.get_attribute(node, "type").unwrap_or_default();
            let kind = kind.trim().to_ascii_lowercase();
            let module = kind == "module";
            if (!module
                && !matches!(
                    kind.as_str(),
                    "" | "text/javascript"
                        | "application/javascript"
                        | "text/ecmascript"
                        | "application/ecmascript"
                        | "application/x-javascript"
                        | "text/jscript"
                        | "text/livescript"
                ))
                || tree.has_attribute(node, "nomodule")
            {
                continue;
            }
            let mut ancestor = turbo_dom_parser::rtdom::NodeRef::new(&tree, node).parent();
            let mut inert = false;
            while let Some(parent) = ancestor {
                if tree
                    .tag_name(parent.handle())
                    .is_some_and(|tag| tag.eq_ignore_ascii_case("template"))
                {
                    inert = true;
                    break;
                }
                ancestor = parent.parent();
            }
            if inert {
                continue;
            }
            let src = tree
                .get_attribute(node, "src")
                .and_then(|src| resolve(&base, src));
            if !module {
                if let Some(src) = &src {
                    external.insert(src.clone());
                } else {
                    inline.push(code_units.clone());
                }
            }
            let prefix = location.map_or("", |offset| &normalized[..offset]);
            scripts.push(FrameScriptSpec {
                index,
                src,
                code,
                code_units,
                source: url.to_string(),
                line: prefix.bytes().filter(|c| *c == b'\n').count(),
                column: prefix
                    .rsplit('\n')
                    .next()
                    .unwrap_or("")
                    .encode_utf16()
                    .count(),
                asynchronous: tree.has_attribute(node, "async"),
                deferred: tree.has_attribute(node, "defer"),
                module,
                crossorigin: tree.get_attribute(node, "crossorigin").map(str::to_string),
                integrity: tree
                    .get_attribute(node, "integrity")
                    .unwrap_or_default()
                    .to_string(),
            });
        }
        Self {
            inline,
            external,
            scripts,
            base,
        }
    }
}

#[op2]
fn op_frame_scripts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Array>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let policy = context
        .get_slot::<FrameScriptPolicy>()
        .ok_or_else(|| JsErrorBox::generic("frame script policy unavailable"))?;
    let metadata = serde_json::to_string(&policy.scripts)
        .map_err(|error| JsErrorBox::generic(error.to_string()))?;
    let source = v8::String::new(scope, &metadata)
        .ok_or_else(|| JsErrorBox::generic("frame script metadata allocation failed"))?;
    let scripts = v8::json::parse(scope, source)
        .and_then(|value| v8::Local::<v8::Array>::try_from(value).ok())
        .ok_or_else(|| JsErrorBox::generic("frame script metadata unavailable"))?;
    let key = v8::String::new(scope, "code")
        .ok_or_else(|| JsErrorBox::generic("frame script source key allocation failed"))?;
    for (index, script) in policy.scripts.iter().enumerate() {
        let object = scripts
            .get_index(scope, index as u32)
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
            .ok_or_else(|| JsErrorBox::generic("frame script metadata record unavailable"))?;
        let code =
            v8::String::new_from_two_byte(scope, &script.code_units, v8::NewStringType::Normal)
                .ok_or_else(|| JsErrorBox::generic("frame script source allocation failed"))?;
        if object.create_data_property(scope, key.into(), code.into()) != Some(true) {
            return Err(JsErrorBox::generic("frame script source snapshot failed"));
        }
    }
    Ok(scripts)
}

struct WindowMessage {
    target: v8::Global<v8::Context>,
    source: v8::Global<v8::Context>,
    origin: String,
    target_origin: MessageTargetOrigin,
    data: crate::crypto_clone::CloneSnapshot,
    /// The sender's UserActivation snapshot bits, or -1 when not included.
    activation: i32,
    /// The posting time and agent-wide task order: delivery keeps posting order
    /// with timers and messages of other realms.
    due: f64,
    sequence: f64,
}
enum MessageTargetOrigin {
    Any,
    Tuple(String),
    Opaque(v8::Global<v8::Value>),
    Unmatchable,
}
impl MessageTargetOrigin {
    fn matches(&self, scope: &mut v8::PinScope, target: v8::Local<v8::Context>) -> bool {
        match self {
            Self::Any => true,
            Self::Tuple(origin) => {
                !window_is_opaque(scope, target) && *origin == window_origin(scope, target)
            }
            Self::Opaque(token) => {
                let token = v8::Local::new(scope, token);
                token.strict_equals(target.get_security_token(scope))
            }
            Self::Unmatchable => false,
        }
    }
}

#[op2(fast, reentrant)]
fn op_shim_binding_scripts(
    scope: &mut v8::PinScope,
    #[string] engine: String,
    #[string] guest: String,
    #[string] install: String,
) -> Result<(), JsErrorBox> {
    auxiliary_pages::update_legacy_frame_bootstrap(scope, &engine, &guest);
    let contexts = {
        let state = JsRuntime::op_state_from(scope);
        let mut state = state.borrow_mut();
        let frames = state.borrow_mut::<FrameContexts>();
        frames.engine_init_script = engine.clone();
        frames.init_script = guest;
        frames.contexts.clone()
    };
    for context in contexts {
        let context = v8::Local::new(scope, context);
        if native_frame_is_retired(context) {
            continue;
        }
        let scope = &mut v8::ContextScope::new(scope, context);
        for source in [&engine, &install] {
            if !source.is_empty() {
                crate::browser_env::run_engine_script(scope, &format!("\"use strict\";{source}"))
                    .ok_or_else(|| JsErrorBox::generic("frame driver script installation failed"))?;
            }
        }
    }
    Ok(())
}

fn initialize_frame_scripts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<(), JsErrorBox> {
    let has_native_identity =
        turbo_dom_browser_env::host_internals::auxiliary_context_identity(context).is_some();
    if auxiliary_navigation::defer_navigation_frame_init(scope, has_native_identity)? {
        return Ok(());
    }
    if has_native_identity {
        turbo_dom_browser_env::host_internals::run_auxiliary_init_scripts(scope, context);
    }
    let result = run_frame_init_script(scope);
    auxiliary_navigation::finish_navigation_frame_init(scope);
    result
}

fn run_frame_init_script(scope: &mut v8::PinScope) -> Result<(), JsErrorBox> {
    if auxiliary_navigation::defer_navigation_frame_init(scope, false)? {
        return Ok(());
    }
    let result = run_frame_init_script_active(scope);
    auxiliary_navigation::finish_navigation_frame_init(scope);
    result
}

fn run_frame_init_script_active(scope: &mut v8::PinScope) -> Result<(), JsErrorBox> {
    let context = scope.get_current_context();
    let bootstrap = auxiliary_pages::bootstrap_for_context(scope, context);
    let engine_source = bootstrap.engine_init_script;
    if !engine_source.is_empty() {
        crate::browser_env::run_engine_script(scope, &engine_source)
            .ok_or_else(|| JsErrorBox::generic("frame driver init script failed"))?;
    }
    let source = bootstrap.init_script;
    if source.is_empty() {
        return Ok(());
    }
    let code = v8::String::new(scope, &source)
        .ok_or_else(|| JsErrorBox::generic("frame init source unavailable"))?;
    let name = v8::String::new(scope, "<frame-init>").unwrap();
    let origin = v8::ScriptOrigin::new(
        scope,
        name.into(),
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
    v8::Script::compile(scope, code, Some(&origin))
        .and_then(|script| script.run(scope))
        .ok_or_else(|| JsErrorBox::generic("frame init script failed"))?;
    Ok(())
}

fn frame_namespace<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let context = scope.get_current_context();
    if let Some(environment) = context.get_slot::<FrameEnvironment>() {
        return Some(crate::context_ownership::local(scope, &environment.0));
    }
    crate::browser_env::engine_namespace(scope)
}
#[op2]
fn op_shim_binding_bag<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Value>> {
    let context = window.get_creation_context(scope)?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let namespace = frame_namespace(scope)?;
    let key = v8::String::new(scope, "shimBindings")?;
    namespace.get(scope, key.into())
}

#[op2]
fn op_shim_binding_namespace<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Object>> {
    let context = window.get_creation_context(scope)?;
    if native_frame_is_retired(context) {
        return None;
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    frame_namespace(scope)
}

/// A function the realm's own bootstrap registered through `op_set_host_capabilities`
/// (never a page-reachable namespace lookup).
#[cfg_attr(not(turbo_surf_native_proxy), allow(dead_code))]
fn host_capability<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<v8::Context>,
    name: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let function = context
        .get_slot::<HostCapabilities>()?
        .0
        .borrow()
        .get(name)
        .cloned()?;
    Some(crate::context_ownership::local(scope, function))
}
fn call_frame_helper<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
) -> Option<v8::Local<'s, v8::Value>> {
    let context = scope.get_current_context();
    let capability = context
        .get_slot::<HostCapabilities>()
        .and_then(|capabilities| capabilities.0.borrow().get(name).cloned());
    if let Some(function) = capability {
        let function = crate::context_ownership::local(scope, function);
        let receiver = v8::undefined(scope);
        return function.call(scope, receiver.into(), args);
    }
    if matches!(
        name,
        "frameParsingDone"
            | "frameDomReady"
            | "frameParserScriptDone"
            | "fireFrameLoad"
            | "deliverWindowMessage"
            | "postWindowMessage"
            | "documentLoading"
            | "markDocumentInteractive"
            | "dispatchDocumentInteractive"
            | "dispatchDocumentComplete"
            | "completeModuleGraph"
            | "fireFrameScript"
            | "frameScriptElement"
            | "frameScriptDocument"
            | "reportClassicScriptError"
            | "setCurrentScript"
            | "timerNextDue"
            | "runNextTimer"
            | "runLocalTimers"
            | "runNextBackgroundResourceTask"
            | "cancelDocumentTasks"
            | "retireResourceDocument"
            | "queueCspViolation"
            | "frameRecordFor"
            | "accessFrame"
            | "prepareFrameAdoption"
            | "syncFrameConnections"
            | "frameSourceChanged"
            | "recaptchaBframeHandshake"
    ) {
        return None;
    }
    let namespace = frame_namespace(scope)?;
    let key = v8::String::new(scope, name).unwrap();
    let function = namespace.get(scope, key.into())?;
    let function = v8::Local::<v8::Function>::try_from(function).ok()?;
    function.call(scope, namespace.into(), args)
}
#[op2(reentrant)]
fn op_frame_host_helper<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[string] name: &str,
    arguments: v8::Local<'s, v8::Array>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    if !matches!(
        name,
        "frameRecordFor"
            | "accessFrame"
            | "prepareFrameAdoption"
            | "syncFrameConnections"
            | "frameSourceChanged"
            | "replaceControlSelection"
    ) || arguments.length() > 2
    {
        return Err(JsErrorBox::type_error("Unknown private frame operation"));
    }
    let caller = v8::Global::new(scope, scope.get_entered_or_microtask_context());
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Frame owner document unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Ok(v8::undefined(scope).into());
    }
    let caller = v8::Local::new(scope, caller);
    if !caller
        .get_security_token(scope)
        .strict_equals(context.get_security_token(scope))
    {
        return Err(JsErrorBox::new(
            "DOMExceptionSecurityError",
            "Frame owner is cross-origin",
        ));
    }
    let mut values = Vec::new();
    for index in 0..arguments.length() {
        values.push(
            arguments
                .get_index(scope, index)
                .ok_or_else(|| JsErrorBox::generic("Private frame arguments interrupted"))?,
        );
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    call_frame_helper(scope, name, &values)
        .ok_or_else(|| JsErrorBox::generic("Private frame helper unavailable"))
}

fn set_origin_token(scope: &mut v8::PinScope, context: v8::Local<v8::Context>, url: &str) {
    if let Ok(url) = ModuleSpecifier::parse(url) {
        let origin = url.origin().ascii_serialization();
        if origin != "null" {
            let token = v8::String::new_from_utf8(
                scope,
                origin.as_bytes(),
                v8::NewStringType::Internalized,
            )
            .unwrap();
            context.set_security_token(token.into());
            return;
        }
    }
    context.use_default_security_token();
}
fn window_origin(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) -> String {
    let token = context.get_security_token(scope);
    if token.is_string() {
        token.to_rust_string_lossy(scope)
    } else {
        "null".to_string()
    }
}

fn trustworthy_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    match url.scheme() {
        "https" | "wss" | "file" => true,
        "http" | "ws" => match url.host() {
            Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

fn secure_context(scope: &mut v8::PinScope) -> bool {
    let context = scope.get_current_context();
    secure_context_for(scope, context)
}

// Guest metadata cannot grant shared memory. Navigation/agent-cluster policies
// must install this private capability before isolated sharing is supported.
#[derive(Clone)]
struct SharedMemoryCapability {
    allowed: bool,
    group: u32,
    origin: String,
}
pub(crate) fn shared_memory_allowed(scope: &mut v8::PinScope) -> bool {
    scope
        .get_current_context()
        .get_slot::<SharedMemoryCapability>()
        .is_some_and(|capability| capability.allowed)
}
pub(crate) fn shared_memory_identity(scope: &mut v8::PinScope) -> Option<(u32, String)> {
    let capability = scope
        .get_current_context()
        .get_slot::<SharedMemoryCapability>()?;
    capability
        .allowed
        .then(|| (capability.group, capability.origin.clone()))
}
#[op2(fast)]
fn op_shared_memory_allowed(scope: &mut v8::PinScope) -> bool {
    scope
        .get_entered_or_microtask_context()
        .get_slot::<SharedMemoryCapability>()
        .is_some_and(|capability| capability.allowed)
}

struct SecureContext(bool);
fn secure_context_for<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> bool {
    if let Some(value) = context.get_slot::<SecureContext>() {
        return value.0;
    }
    let secure = compute_secure_context(scope, context);
    context.set_slot(Rc::new(SecureContext(secure)));
    secure
}
fn compute_secure_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    mut context: v8::Local<'s, v8::Context>,
) -> bool {
    loop {
        let parent = context.get_slot::<FrameParent>();
        let url = context
            .get_slot::<FrameDocumentUrl>()
            .map(|value| value.0.clone())
            .unwrap_or_else(|| {
                if parent.is_some() {
                    "about:blank".into()
                } else {
                    JsRuntime::op_state_from(scope)
                        .borrow()
                        .borrow::<Base>()
                        .0
                        .clone()
                }
            });
        let inherited = parent.is_some()
            && (url.starts_with("about:") || url.starts_with("data:") || url.starts_with("blob:"));
        if !inherited && !trustworthy_url(&url) {
            return false;
        }
        let Some(parent) = parent else {
            return true;
        };
        let Some(parent) = parent.0.to_local(scope) else {
            return false;
        };
        context = parent;
    }
}

#[op2(fast)]
fn op_is_secure_context<'s>(scope: &mut v8::PinScope<'s, '_>) -> bool {
    let context = scope.get_entered_or_microtask_context();
    let context = v8::Global::new(scope, context);
    let context = v8::Local::new(scope, context);
    secure_context_for(scope, context)
}

#[op2]
fn op_window_parent<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Window context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Ok(v8::null(scope).into());
    }
    let parent = context
        .get_slot::<FrameParent>()
        .map(|parent| crate::context_ownership::local(scope, &parent.0))
        .unwrap_or(context);
    Ok(parent.global(scope).into())
}

#[op2]
fn op_window_top<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let mut context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Window context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Ok(v8::null(scope).into());
    }
    for _ in 0..64 {
        let Some(parent) = context.get_slot::<FrameParent>() else {
            break;
        };
        context = crate::context_ownership::local(scope, &parent.0);
    }
    Ok(context.global(scope).into())
}

#[op2(reentrant)]
fn op_frame_owner_element<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    if !window.strict_equals(context.global(scope).into()) {
        return Err(JsErrorBox::type_error("Illegal invocation"));
    }
    if context.get_slot::<FrameRetired>().is_some() {
        return Ok(v8::null(scope).into());
    }
    let Some(parent) = context
        .get_slot::<FrameParent>()
        .and_then(|parent| parent.0.to_local(scope))
    else {
        return Ok(v8::null(scope).into());
    };
    if !parent
        .get_security_token(scope)
        .strict_equals(context.get_security_token(scope))
    {
        return Ok(v8::null(scope).into());
    }
    Ok(context
        .get_slot::<FrameHost>()
        .and_then(|host| host.0.to_local(scope))
        .map(|host| host.into())
        .unwrap_or_else(|| v8::null(scope).into()))
}

#[op2(fast)]
fn op_windows_same_origin(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> bool {
    let caller = scope.get_entered_or_microtask_context();
    let Some(target) = window.get_creation_context(scope) else {
        return false;
    };
    let a = caller.get_security_token(scope);
    let b = target.get_security_token(scope);
    a.strict_equals(b)
}

/// `window.postMessage`'s native entry. The message source is the incumbent realm
/// (HTML "incumbent settings object"): V8's incumbent is the topmost JavaScript
/// frame, so it must be read here, before the JS validation below becomes that
/// frame (turbo-surf#90). The implementation receives the incumbent window, the
/// argument count and the first three arguments.
fn window_post_message_entry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut result: v8::ReturnValue,
) {
    let Ok(implementation) = v8::Local::<v8::Function>::try_from(args.data()) else {
        return;
    };
    let incumbent = scope.get_incumbent_context().global(scope);
    let count = v8::Integer::new(scope, args.length());
    let call_args = [
        incumbent.into(),
        count.into(),
        args.get(0),
        args.get(1),
        args.get(2),
    ];
    if let Some(value) = implementation.call(scope, args.this().into(), &call_args) {
        result.set(value);
    }
}

#[op2]
fn op_window_post_message_entry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    implementation: v8::Local<'s, v8::Function>,
) -> Result<v8::Local<'s, v8::Function>, JsErrorBox> {
    // Ops run in the main realm; the entry belongs to its implementation's realm
    // (`postMessage.constructor` is that realm's `Function`, as in Chrome).
    let realm = implementation
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("postMessage entry unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, realm);
    let function = v8::Function::builder(window_post_message_entry)
        .data(implementation.into())
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .ok_or_else(|| JsErrorBox::generic("postMessage entry unavailable"))?;
    let name = v8::String::new(scope, "postMessage").unwrap();
    function.set_name(name);
    Ok(function)
}

/// The incumbent window's context, as captured by `window_post_message_entry`.
fn incumbent_window<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    incumbent: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    incumbent
        .get_creation_context(scope)
        .filter(|context| incumbent.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))
}

#[op2(fast, reentrant)]
fn op_window_post_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    incumbent: v8::Local<'s, v8::Object>,
    window: v8::Local<'s, v8::Object>,
    message: v8::Local<'s, v8::Value>,
    #[string] target_origin: &str,
    transfer: Option<v8::Local<'s, v8::Value>>,
    include_activation: bool,
) -> Result<(), JsErrorBox> {
    let source = incumbent_window(scope, incumbent)?;
    queue_window_message(
        scope,
        source,
        window,
        message,
        target_origin,
        transfer,
        include_activation,
    )
}

/// The entered window's UserActivation snapshot bits for an outgoing message.
pub(crate) fn activation_snapshot_bits(context: v8::Local<v8::Context>) -> i32 {
    user_activation::snapshot_bits(context)
}

fn admit_window_snapshot(scope: &mut v8::PinScope, size: usize) -> Result<(), JsErrorBox> {
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    let frames = state.borrow::<FrameContexts>();
    let bytes = frames.messages.iter().fold(0usize, |sum, message| {
        sum.saturating_add(message.data.size_bytes())
    });
    if frames.messages.len() >= frames.message_limits.max_messages
        || bytes.saturating_add(size) > frames.message_limits.max_bytes
    {
        return Err(JsErrorBox::range_error(
            "Native Window message queue budget exceeded",
        ));
    }
    Ok(())
}

/// The `targetOrigin` a message from `source` (serialized as `origin`) must match.
fn message_target_origin(
    scope: &mut v8::PinScope,
    source: v8::Local<v8::Context>,
    origin: &str,
    target_origin: &str,
) -> Result<MessageTargetOrigin, JsErrorBox> {
    Ok(match target_origin {
        "*" => MessageTargetOrigin::Any,
        "/" if window_is_opaque(scope, source) => {
            let token = source.get_security_token(scope);
            MessageTargetOrigin::Opaque(v8::Global::new(scope, token))
        }
        "/" => MessageTargetOrigin::Tuple(origin.to_string()),
        value => {
            let parsed = url::Url::parse(value)
                .map_err(|_| JsErrorBox::new("DOMExceptionSyntaxError", "Invalid target origin"))?;
            match parsed.origin() {
                url::Origin::Tuple(..) => {
                    MessageTargetOrigin::Tuple(parsed.origin().ascii_serialization())
                }
                url::Origin::Opaque(..) => MessageTargetOrigin::Unmatchable,
            }
        }
    })
}

/// Serializes (and transfers) a message in the `source` realm; `None` when a guest
/// getter threw (the exception is rethrown to the poster).
fn serialize_window_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: v8::Local<'s, v8::Context>,
    target: v8::Local<'s, v8::Context>,
    expected: &MessageTargetOrigin,
    message: v8::Local<'s, v8::Value>,
    transfer: Option<v8::Local<'s, v8::Value>>,
) -> Result<Option<crate::crypto_clone::CloneSnapshot>, JsErrorBox> {
    let scope = &mut v8::ContextScope::new(scope, source);
    v8::tc_scope!(let scope, scope);
    let result = crate::crypto_clone::prepare_transfer(scope, message, transfer, None, true);
    if scope.has_caught() || scope.has_terminated() {
        scope.rethrow();
        return Ok(None);
    }
    let prepared = result?;
    // Guest getters may enqueue recursively or retire/navigate the receiver.
    // Validate current capacity after them, before native ownership commits.
    if source != target
        && target.get_slot::<FrameRetired>().is_none()
        && expected.matches(scope, target)
    {
        admit_window_snapshot(scope, prepared.size_bytes())?;
    }
    prepared.commit(scope).map(Some)
}

/// Queues a message from the `source` realm (the poster's incumbent window,
/// turbo-surf#90) to `window`.
fn queue_window_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: v8::Local<'s, v8::Context>,
    window: v8::Local<'s, v8::Object>,
    message: v8::Local<'s, v8::Value>,
    target_origin: &str,
    transfer: Option<v8::Local<'s, v8::Value>>,
    include_activation: bool,
) -> Result<(), JsErrorBox> {
    let activation = if include_activation {
        user_activation::snapshot_bits(source)
    } else {
        -1
    };
    let target = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("message target is not a Window"))?;
    let origin = window_origin(scope, source);
    let expected = message_target_origin(scope, source, &origin, target_origin)?;
    let Some(data) = serialize_window_message(scope, source, target, &expected, message, transfer)?
    else {
        return Ok(());
    };
    let (due, sequence) = {
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        let clock = state.borrow::<TimerClock>();
        (clock.posted_message_due(source), clock.next_sequence())
    };
    // Structured serialization/transfer precedes the inactive-target check.
    // A payload getter can retire the destination while serialization runs.
    if target.get_slot::<FrameRetired>().is_some() || !expected.matches(scope, target) {
        return Ok(());
    }
    if source == target {
        let scope = &mut v8::ContextScope::new(scope, target);
        if !expected.matches(scope, target) {
            return Ok(());
        }
        let crate::crypto_clone::MessageClone {
            value: cloned,
            ports,
            failed,
        } = crate::crypto_clone::deserialize_message(scope, &data)?;
        let port_values = ports
            .into_iter()
            .map(|port| port.into())
            .collect::<Vec<_>>();
        let port_array = v8::Array::new_with_elements(scope, &port_values);
        let origin = v8::String::new(scope, &origin).unwrap();
        let source_window = source.global(scope);
        let failed = v8::Boolean::new(scope, failed);
        let activation = v8::Integer::new(scope, activation);
        let due = v8::Number::new(scope, due);
        let sequence = v8::Number::new(scope, sequence);
        // Queue the JS task immediately for synchronous run_with_dom callers;
        // listener delivery remains asynchronous and sees an actual clone.
        call_frame_helper(
            scope,
            "deliverWindowMessage",
            &[
                cloned,
                source_window.into(),
                origin.into(),
                port_array.into(),
                failed.into(),
                activation.into(),
                due.into(),
                sequence.into(),
            ],
        )
        .ok_or_else(|| JsErrorBox::generic("message dispatch unavailable"))?;
        return Ok(());
    }
    let item = WindowMessage {
        target: v8::Global::new(scope, target),
        source: v8::Global::new(scope, source),
        origin,
        target_origin: expected,
        data,
        activation,
        due,
        sequence,
    };
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<FrameContexts>()
        .messages
        .push_back(item);
    Ok(())
}

/// The locals [`finish_frame_document_install`] borrows from its caller. Using
/// a struct beats a 9-arg function for readability.
struct FrameDocumentInstall<'s, 'a> {
    attempt: v8::Local<'s, v8::Object>,
    context: v8::Local<'s, v8::Context>,
    previous: Option<v8::Local<'s, v8::Context>>,
    parent: v8::Local<'s, v8::Context>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    document: Option<&'a FrameDocument>,
    history_state: Option<&'a crate::crypto_clone::CloneSnapshot>,
    history_direction: i32,
    html_units: &'a [u16],
    url: &'a str,
    metadata: &'a mut serde_json::Value,
    document_base: String,
}

/// Fallback `DocumentResponseMetadata` for a frame with no fetched response
/// (srcdoc / about:blank): derive its `referrer` from the parent's own location
/// and the host element's `referrerpolicy`.
fn compute_local_frame_response_metadata<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    metadata: &serde_json::Value,
) -> crate::DocumentResponseMetadata {
    let source = parent.get_slot::<FrameDocumentLocation>().map_or_else(
        || {
            JsRuntime::op_state_from(scope)
                .borrow()
                .borrow::<Base>()
                .0
                .clone()
        },
        |location| location.0.clone(),
    );
    let referrer =
        if metadata.get("location").and_then(|value| value.as_str()) == Some("about:blank") {
            source
        } else {
            let policy = frame_referrer_policy_token(scope, host)
                .as_deref()
                .and_then(turbo_surf_core::referrer_policy::ReferrerPolicy::parse)
                .unwrap_or_else(|| {
                    parent
                        .get_slot::<CspHandle>()
                        .map_or(Default::default(), |handle| {
                            handle.policy.borrow().referrer_policy
                        })
                });
            crate::document_response::local_navigation_referrer(&source, policy)
        };
    crate::DocumentResponseMetadata {
        status: 0,
        referrer,
    }
}

/// Install the per-frame runtime: register modules, parse the source HTML in
/// the right installer flavour, hand over the document facts and
/// window proxy, install the environment / crypto / audio / geometry cores,
/// then call `configureFrame`. Split out of [`op_frame_set_document`]'s
/// closure to keep its cyclomatic complexity under the gate.
fn finish_frame_document_install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: FrameDocumentInstall<'s, '_>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let FrameDocumentInstall {
        attempt,
        context,
        previous,
        parent,
        parent_window,
        host,
        document,
        history_state,
        history_direction,
        html_units,
        url,
        metadata,
        document_base,
    } = args;
    let core = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .core
        .clone()
        .ok_or_else(|| JsErrorBox::generic("iframe host core unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    frame_modules::register_frame_modules(scope, &document_base)?;
    install_frame_document_html(scope, context, html_units, metadata);
    install_css_authorization(scope)?;
    // Before the environment bootstrap, which already creates the parsed iframes.
    let facts = match document {
        Some(document) => DocumentFacts::response(scope, context, &document.url, &document.headers),
        None => DocumentFacts::inherited(scope, context, parent),
    };
    install_document_facts(scope, facts);
    window_proxy::install_document(scope);
    auxiliary_navigation::bind_frame_execution(scope, context, parent, host, attempt)?;
    let global = context.global(scope);
    let core = v8::Local::new(scope, core);

    install_frame_document_location(scope, global, url, metadata);
    let metadata_location = metadata
        .get("location")
        .and_then(|value| value.as_str())
        .unwrap_or("about:blank")
        .to_string();
    window_proxy::install_location(scope, &metadata_location);
    let depth = context.get_slot::<FrameDepth>().map_or(1, |depth| depth.0);
    context.set_slot(Rc::new(BootstrapDepth(depth)));
    install_frame_environment_marker(scope, context)?;
    install_environment(scope, core).map_err(JsErrorBox::generic)?;
    install_frame_native_backends(scope, core)?;
    check_frame_initialization_failure(parent)?;
    window_proxy::capture_exception(scope);
    install_frame_environment_marker(scope, context)?;
    metadata["base"] = serde_json::Value::String(document_base);
    let json = v8::String::new(scope, &metadata.to_string()).unwrap();
    let metadata = v8::json::parse(scope, json).unwrap();
    call_frame_helper(
        scope,
        "configureFrame",
        &[metadata, parent_window.into(), host.into()],
    )
    .ok_or_else(|| JsErrorBox::generic("frame configuration failed"))?;
    crate::browser_env::finish_key_order(scope);
    auxiliary_host::finish_nested_navigation(
        scope,
        context,
        previous,
        parent,
        host,
        &metadata_location,
    )?;
    frame_history::import_local(scope, context, history_state, history_direction)?;
    run_frame_init_script(scope)?;
    Ok(global)
}

fn install_frame_native_backends<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    core: v8::Local<'s, v8::Value>,
) -> Result<(), JsErrorBox> {
    let secure = secure_context(scope);
    let crypto_core = core
        .to_object(scope)
        .ok_or_else(|| JsErrorBox::generic("Native crypto core unavailable"))?;
    crate::crypto_backend::install(scope, crypto_core, secure).map_err(JsErrorBox::generic)?;
    crate::audio_backend::install(scope, crypto_core).map_err(JsErrorBox::generic)?;
    crate::geometry_backend::install(scope, crypto_core).map_err(JsErrorBox::generic)?;
    Ok(())
}

fn check_frame_initialization_failure(parent: v8::Local<v8::Context>) -> Result<(), JsErrorBox> {
    if parent
        .remove_slot::<FailFrameInitializationForTesting>()
        .is_some()
    {
        parent.set_slot(Rc::new(FailedFrameInitializationForTesting));
        return Err(JsErrorBox::generic("injected frame initialization failure"));
    }
    Ok(())
}

/// Pick the right HTML installer for this frame: srcdoc uses the srcdoc path,
/// others take either the source-positions or plain UTF-16 installer.
fn install_frame_document_html<'s>(
    scope: &mut v8::ContextScope<'_, 's, v8::HandleScope<'_>>,
    context: v8::Local<'s, v8::Context>,
    html_units: &[u16],
    metadata: &serde_json::Value,
) {
    let source_positions = context.get_slot::<CspHandle>().is_some_and(|handle| {
        let policy = handle.policy.borrow();
        policy.initial_base.has_policy() || policy.report_only.has_policy()
    });
    crate::browser_env::defer_key_order(scope);
    if metadata["location"] == "about:srcdoc" {
        crate::browser_env::install_independent_srcdoc_units(scope, html_units, source_positions);
    } else if source_positions {
        crate::browser_env::install_independent_utf16_source_positions(scope, html_units);
    } else {
        crate::browser_env::install_independent_html_units(scope, html_units);
    }
}

/// Seed `location.href` / `location.origin` on the frame's own window so it
/// matches the installed document before `configureFrame` runs.
fn install_frame_document_location<'s>(
    scope: &mut v8::ContextScope<'_, 's, v8::HandleScope<'_>>,
    global: v8::Local<'s, v8::Object>,
    url: &str,
    metadata: &serde_json::Value,
) {
    let location_key = v8::String::new(scope, "location").unwrap();
    let Some(location) = global
        .get(scope, location_key.into())
        .and_then(|v| v.to_object(scope))
    else {
        return;
    };
    let origin = metadata
        .get("origin")
        .and_then(|v| v.as_str())
        .unwrap_or("null");
    for (name, value) in [("href", url), ("origin", origin)] {
        let key = v8::String::new(scope, name).unwrap();
        let value = v8::String::new(scope, value).unwrap();
        location.set(scope, key.into(), value.into());
    }
}

/// Stamp `isFrame = true` on the frame-engine namespace (if present) and stash
/// its handle on the context, so later host code can find it.
fn install_frame_environment_marker<'s>(
    scope: &mut v8::ContextScope<'_, 's, v8::HandleScope<'_>>,
    context: v8::Local<'s, v8::Context>,
) -> Result<(), JsErrorBox> {
    let Some(namespace) = frame_namespace(scope) else {
        return Ok(());
    };
    let name = v8::String::new(scope, "isFrame").unwrap();
    let flag = v8::Boolean::new(scope, true);
    namespace.set(scope, name.into(), flag.into());
    context.set_slot(Rc::new(FrameEnvironment(
        crate::context_ownership::object(scope, namespace)
            .ok_or_else(|| JsErrorBox::generic("Frame environment ownership interrupted"))?,
    )));
    Ok(())
}

/// The essence (type/subtype, lowercased, no parameters) of the response's
/// Content-Type header, or "text/html" when there is no response or no header.
/// Chrome's `document.contentType` reports this normalized form.
fn frame_response_content_type(document: Option<&FrameDocument>) -> String {
    let Some(document) = document else {
        return "text/html".to_string();
    };
    let header = document
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.as_str())
        .unwrap_or("");
    let essence = header
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if essence.is_empty() {
        "text/html".to_string()
    } else {
        essence
    }
}

/// Escape the HTML special characters a `<pre>` text child needs (`&`, `<`,
/// `>`): other characters stay as themselves. The top-level viewer inherits
/// the default `pre` white-space rules, so no further transforms apply.
fn escape_pre_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

/// A text/plain blob / data response renders in Chrome's styled text viewer: the
/// decoded bytes sit inside a `<pre>` with no `<title>`, so `body.textContent`
/// is the original text and `document.title` is empty.
fn wrap_text_plain_body(text: &str) -> String {
    format!(
        "<!doctype html><html><head></head><body><pre>{}</pre></body></html>",
        escape_pre_text(text)
    )
}

/// The UTF-16 code units installed as the frame's HTML. A text/plain response
/// is wrapped in Chrome's text viewer shell; everything else goes in verbatim.
fn frame_document_html_units(document: &FrameDocument, content_type: &str) -> Vec<u16> {
    if content_type == "text/plain" {
        wrap_text_plain_body(&document.html)
            .encode_utf16()
            .collect()
    } else {
        document.html.encode_utf16().collect()
    }
}

/// Build the per-frame [`CspHandle`]: a response document gets its headers
/// applied directly; an about:blank / srcdoc frame inherits the parent's
/// current policy / reporting state.
fn build_frame_csp_handle<'s>(
    parent: v8::Local<'s, v8::Context>,
    document: Option<&FrameDocument>,
    url: &str,
    html: &str,
) -> CspHandle {
    if let Some(document) = document.filter(|document| !document.url.starts_with("data:")) {
        return CspHandle::new(url, &document.headers, html);
    }
    let handle = CspHandle::new(url, &[], html);
    let Some(parent_policy) = parent.get_slot::<CspHandle>() else {
        return handle;
    };
    let inherited = parent_policy.policy.borrow().current().clone();
    let mut policy = handle.policy.borrow_mut();
    policy.header = inherited.clone();
    policy.initial_base.inherit_headers(&inherited);
    policy.active = inherited;
    policy.report_only = parent_policy.policy.borrow().report_only.clone();
    policy.referrer_policy = parent_policy.policy.borrow().referrer_policy;
    policy.reporting_endpoints = parent_policy.policy.borrow().reporting_endpoints.clone();
    policy.embedder_policy = parent_policy.policy.borrow().embedder_policy;
    drop(policy);
    handle
}

/// Inherit the parent frame's permissions-policy into this child: a document
/// response's own `Permissions-Policy` header starts fresh; the container's
/// `allow` attribute is then overlaid, carrying any delegations.
fn inherit_frame_permissions_policy<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    csp: &CspHandle,
    parent: v8::Local<'s, v8::Context>,
    context: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    document: Option<&FrameDocument>,
) {
    let Some(parent_policy) = parent.get_slot::<CspHandle>() else {
        return;
    };
    let parent_origin = window_origin(scope, parent);
    let child_origin = window_origin(scope, context);
    if let Some(document) = document {
        csp.policy.borrow_mut().permissions_policy =
            crate::permissions_policy::PermissionsPolicy::from_headers(
                &child_origin,
                &document.headers,
            );
    }
    let allow = frame_container_allow(scope, host);
    csp.policy.borrow_mut().permissions_policy.inherit(
        &parent_policy.policy.borrow().permissions_policy,
        &parent_origin,
        &child_origin,
        &child_origin,
        &allow,
    );
}

/// Install this frame's [`SharedMemoryCapability`]: cross-origin-isolated when
/// the sandbox is open, the context is secure, and both the parent's own
/// capability and the permissions policy grant it.
fn install_frame_shared_memory_capability<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    csp: &CspHandle,
    parent: v8::Local<'s, v8::Context>,
    context: v8::Local<'s, v8::Context>,
    sandbox_opaque: bool,
    embedding_blocked: bool,
) {
    let child_origin = window_origin(scope, context);
    let allowed = !sandbox_opaque
        && !embedding_blocked
        && secure_context_for(scope, context)
        && parent
            .get_slot::<SharedMemoryCapability>()
            .is_some_and(|capability| capability.allowed)
        && csp.policy.borrow().permissions_policy.allows(
            "cross-origin-isolated",
            &child_origin,
            &child_origin,
        );
    let group = parent
        .get_slot::<SharedMemoryCapability>()
        .map_or(csp.id, |capability| capability.group);
    context.set_slot(Rc::new(SharedMemoryCapability {
        allowed,
        group,
        origin: child_origin,
    }));
}

/// Fetch's "embedded resource policies" check for a child frame: refuse the
/// embed when an ancestor is retired, the chain is too deep, the response's
/// COEP/CORP + permissions-policy reject this embedder, or the response's own
/// embedder policy conflicts. Split from [`op_frame_set_document`]'s closure
/// to keep its cyclomatic complexity under the gate.
fn frame_embedding_blocked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    document: &FrameDocument,
    credentialless: bool,
) -> bool {
    let mut ancestors = Vec::new();
    let mut context = parent;
    loop {
        if ancestors.len() > 12 || context.get_slot::<FrameRetired>().is_some() {
            return true;
        }
        ancestors.push(window_origin(scope, context));
        let Some(link) = context.get_slot::<FrameParent>() else {
            break;
        };
        let Some(owner) = link.0.to_local(scope) else {
            return true;
        };
        context = owner;
    }
    if !crate::resource_policy::ancestors_allowed(&document.url, &document.headers, &ancestors) {
        return true;
    }
    let Some(parent_policy) = parent.get_slot::<CspHandle>() else {
        return false;
    };
    let policy = parent_policy.policy.borrow().embedder_policy;
    if policy == crate::resource_policy::EmbedderPolicy::UnsafeNone || credentialless {
        return false;
    }
    let mut request = turbo_surf_core::request_context::RequestContext::resource(
        &window_origin(scope, parent),
        turbo_surf_core::request_context::Destination::Iframe,
        turbo_surf_core::request_context::RequestMode::NoCors,
    );
    request.opaque_origin = window_is_opaque(scope, parent);
    crate::resource_policy::EmbedderPolicy::from_headers(&document.headers)
        == crate::resource_policy::EmbedderPolicy::UnsafeNone
        || !crate::resource_policy::embedder_allowed(
            policy,
            &request,
            &document.url,
            &document.headers,
        )
}

#[op2(reentrant)]
fn op_frame_set_document<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    html: v8::Local<'s, v8::String>,
    #[string] metadata: &str,
    response_id: u32,
    attempt: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    let guard = auxiliary_navigation::start_frame_execution_deadline(scope, parent, host, attempt)
        .map_err(frame_start_error)?;
    let mut ownership = FrameInstallOwnership::default();
    let result = set_frame_document_active(
        scope,
        FrameDocumentRequest {
            window,
            parent_window,
            host,
            html,
            metadata,
            response_id,
            attempt,
        },
        &mut ownership,
    );
    finish_frame_document_transaction(scope, result, guard, ownership)
}

fn frame_start_error(error: auxiliary_navigation::FrameStartError) -> JsErrorBox {
    match error {
        auxiliary_navigation::FrameStartError::Cancelled => {
            JsErrorBox::generic("Frame load attempt is cancelled")
        }
        auxiliary_navigation::FrameStartError::Authority(error) => JsErrorBox::generic(error),
    }
}

fn finish_frame_document_transaction<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Object>, JsErrorBox>,
    guard: Option<auxiliary_navigation::FrameExecutionDeadline>,
    ownership: FrameInstallOwnership<'s>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let outcome = guard
        .map(|guard| guard.finish(scope))
        .unwrap_or(auxiliary_navigation::FrameExecutionOutcome::Completed);
    if outcome == auxiliary_navigation::FrameExecutionOutcome::Interrupted
        || scope.is_execution_terminating()
    {
        if let Some(context) = ownership.current {
            auxiliary_navigation::queue_interrupted_frame(scope, context, ownership.previous);
        }
        return Err(JsErrorBox::generic("Frame execution was interrupted"));
    }
    let expired = outcome == auxiliary_navigation::FrameExecutionOutcome::Cancelled;
    if result.is_err() || expired {
        if let Some(context) = ownership.current {
            retire_failed_frame_navigation(scope, context, ownership.previous);
        }
    }
    if expired {
        Err(JsErrorBox::generic("Frame load attempt is cancelled"))
    } else {
        result
    }
}

struct FrameDocumentRequest<'s, 'a> {
    window: v8::Local<'s, v8::Object>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    html: v8::Local<'s, v8::String>,
    metadata: &'a str,
    response_id: u32,
    attempt: v8::Local<'s, v8::Object>,
}
#[derive(Default)]
struct FrameInstallOwnership<'s> {
    current: Option<v8::Local<'s, v8::Context>>,
    previous: Option<v8::Local<'s, v8::Context>>,
}

fn set_frame_document_active<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    request: FrameDocumentRequest<'s, '_>,
    ownership: &mut FrameInstallOwnership<'s>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let FrameDocumentRequest {
        window,
        parent_window,
        host,
        html,
        metadata,
        response_id,
        attempt,
    } = request;
    let supplied_units = crate::browser_env::string_code_units(scope, html);
    let mut context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("iframe document has been replaced"));
    }
    if context.get_slot::<FrameHost>().is_some_and(|registered| {
        registered
            .0
            .to_local(scope)
            .is_none_or(|registered| !registered.strict_equals(host.into()))
    }) {
        return Err(JsErrorBox::generic("iframe host cannot be replaced"));
    }
    let parent = context
        .get_slot::<FrameParent>()
        .ok_or_else(|| JsErrorBox::generic("target is not a child frame"))?;
    let parent = crate::context_ownership::local(scope, &parent.0);
    let native_parent = parent.global(scope);
    if !is_frame_attempt_owner(scope, parent, parent_window) {
        return Err(JsErrorBox::generic(
            "frame document can only be replaced by its owning context",
        ));
    }
    auxiliary_navigation::check_frame_load_attempt(scope, parent, host, attempt)?;
    // The recorded owner and V8 token authorize borrowed same-origin callbacks;
    // a guest __ownerWin facade cannot substitute for the owner's actual global.
    let parent_window = native_parent;
    let mut metadata: serde_json::Value =
        serde_json::from_str(metadata).map_err(|e| JsErrorBox::generic(e.to_string()))?;
    // Origin assignment is authorized by a native network result, never by the
    // guest's JSON or URL getters. srcdoc/blank documents inherit their owner.
    let frame_history::Prepared {
        document,
        state: history_state,
        commit: history_commit,
        units: supplied_units,
    } = frame_history::prepare(scope, context, &mut metadata, response_id, supplied_units)?;
    let mut replaced = None;
    if cfg!(turbo_surf_native_proxy)
        || context.get_slot::<FrameConfigured>().is_some()
        || document.is_some()
    {
        // References obtained from the initial empty document must retain its
        // realm/tree. A token change on the same context would turn those old
        // Function/document handles into access to the replacement origin.
        let previous = context;
        let window = replace_frame_context(scope, parent, previous)?;
        context = window.get_creation_context(scope).unwrap();
        replaced = Some(previous);
    }
    ownership.current = Some(context);
    ownership.previous = replaced;
    let configure = || {
        let mut sandbox = FrameSandbox::from_host(scope, parent, host);
        if let Some(document) = &document {
            let policy = crate::csp::Policy::new(
                &document.url,
                document
                    .headers
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("content-security-policy"))
                    .map(|(_, value)| value.clone()),
            );
            sandbox.apply_csp(&policy);
        }
        let credentialless =
            crate::browser_env::node_attribute(scope, host, "credentialless").is_some();
        let embedding_blocked = document
            .as_ref()
            .is_some_and(|d| frame_embedding_blocked(scope, parent, d, credentialless));
        if embedding_blocked {
            sandbox.opaque = true;
            sandbox.origin_restricted = true;
            sandbox.scripts_blocked = true;
        }
        let data_document = document
            .as_ref()
            .is_some_and(|document| document.url.starts_with("data:"));
        sandbox.opaque |= data_document || document.is_none() && window_is_opaque(scope, parent);
        context.set_slot(Rc::new(sandbox));
        context.set_slot(Rc::new(FrameConfigured));
        context.set_slot(Rc::new(FrameHost(v8::Weak::new(scope, host))));
        if let Some(document) = &document {
            set_origin_token(scope, context, &document.url);
            metadata["url"] = serde_json::Value::String(document.url.clone());
            metadata["location"] = serde_json::Value::String(document.url.clone());
            metadata["origin"] = serde_json::Value::String(window_origin(scope, context));
        } else {
            context.set_security_token(parent.get_security_token(scope));
            metadata["origin"] = serde_json::Value::String(window_origin(scope, parent));
            let owner_url = parent
                .get_slot::<FrameDocumentUrl>()
                .map(|url| url.0.clone())
                .unwrap_or_else(|| {
                    JsRuntime::op_state_from(scope)
                        .borrow()
                        .borrow::<Base>()
                        .0
                        .clone()
                });
            metadata["url"] = serde_json::Value::String(owner_url);
        }
        if sandbox.origin_restricted || data_document {
            context.use_default_security_token();
        }
        if sandbox.opaque {
            metadata["origin"] = serde_json::Value::String("null".into());
        }
        if replaced.is_some() {
            window_proxy::synchronize_origins(scope, context);
        }
        metadata["depth"] =
            serde_json::Value::from(context.get_slot::<FrameDepth>().map_or(1, |depth| depth.0));
        if metadata
            .get("initial")
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
        {
            metadata["location"] = serde_json::Value::String("about:blank".into());
        }
        let url_owned = metadata
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("about:blank")
            .to_string();
        let url = url_owned.as_str();
        context.set_slot(Rc::new(FrameDocumentUrl(url.to_string())));
        context.set_slot(Rc::new(FrameDocumentLocation(
            metadata
                .get("location")
                .and_then(|value| value.as_str())
                .unwrap_or(url)
                .to_string(),
        )));
        let frame_content_type = frame_response_content_type(document.as_ref());
        metadata["contentType"] = serde_json::Value::String(frame_content_type.clone());
        let html_units = if embedding_blocked {
            "<!doctype html><html><head></head><body></body></html>"
                .encode_utf16()
                .collect::<Vec<_>>()
        } else {
            document.as_ref().map_or(supplied_units, |document| {
                frame_document_html_units(document, &frame_content_type)
            })
        };
        let html = String::from_utf16_lossy(&html_units);
        let mut csp = build_frame_csp_handle(parent, document.as_ref(), url, &html);
        let response_metadata = document.as_ref().map_or_else(
            || compute_local_frame_response_metadata(scope, parent, host, &metadata),
            |document| document.response_metadata.clone(),
        );
        csp.response_metadata.replace(response_metadata.clone());
        let state = JsRuntime::op_state_from(scope);
        csp.partition = document
            .as_ref()
            .and_then(|document| document.partition.clone())
            .or_else(|| frame_partition(scope, &mut state.borrow_mut(), parent, host));
        inherit_frame_permissions_policy(scope, &csp, parent, context, host, document.as_ref());
        install_frame_shared_memory_capability(
            scope,
            &csp,
            parent,
            context,
            sandbox.opaque,
            embedding_blocked,
        );
        let initial_base = csp.policy.borrow().initial_base.clone();
        context.set_slot(Rc::new(csp.clone()));
        JsRuntime::op_state_from(scope)
            .borrow_mut()
            .borrow_mut::<CspContexts>()
            .0
            .insert(csp.id, csp);
        let mut policy = FrameScriptPolicy::from_html_units(&html_units, url, &initial_base);
        let source = metadata
            .get("location")
            .and_then(|value| value.as_str())
            .unwrap_or(url)
            .to_string();
        context.set_slot(Rc::new(FrameDocumentSourceUrl(source.clone())));
        for script in &mut policy.scripts {
            if script.src.is_none() {
                script.source = source.clone();
            }
        }
        if sandbox.scripts_blocked {
            policy.scripts.clear();
            policy.inline.clear();
            policy.external.clear();
        }
        let document_base = policy.base.clone();
        context.set_slot(Rc::new(policy));
        let installed = finish_frame_document_install(
            scope,
            FrameDocumentInstall {
                attempt,
                context,
                previous: replaced,
                parent,
                parent_window,
                host,
                document: document.as_ref(),
                history_state: history_state.as_deref(),
                history_direction: history_commit.direction,
                html_units: &html_units,
                url,
                metadata: &mut metadata,
                document_base,
            },
        );
        frame_history::finish_result(
            installed,
            frame_history::Installed {
                context,
                commit: history_commit,
                document: document.as_ref(),
                state: history_state,
                metadata: &metadata,
                units: html_units,
                response_metadata,
                url: url_owned,
            },
        )
    };
    configure()
}

#[op2(nofast, reentrant)]
fn op_retire_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    owner: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let parent = context
        .get_slot::<FrameParent>()
        .ok_or_else(|| JsErrorBox::generic("target is not a child frame"))?;
    let parent = crate::context_ownership::local(scope, &parent.0);
    let caller = scope.get_entered_or_microtask_context();
    if !owner.strict_equals(parent.global(scope).into())
        || !caller
            .get_security_token(scope)
            .strict_equals(parent.get_security_token(scope))
    {
        return Err(JsErrorBox::generic(
            "frame can only be retired by its owning context",
        ));
    }
    retire_frame_tree(scope, context);
    Ok(())
}

#[op2(fast)]
fn op_set_frame_navigator(scope: &mut v8::PinScope, callback: v8::Local<v8::Function>) {
    if let Some(context) = callback.get_creation_context(scope) {
        let Some(callback) = crate::context_ownership::function(scope, callback) else {
            return;
        };
        context.set_slot(Rc::new(FrameNavigator(callback)));
    }
}

fn frame_children<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    owner: v8::Local<'s, v8::Context>,
) -> Vec<v8::Local<'s, v8::Context>> {
    let contexts = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    contexts
        .into_iter()
        .filter_map(|context| {
            let context = v8::Local::new(scope, context);
            if context.get_slot::<FrameRetired>().is_some()
                || context.get_slot::<FrameConfigured>().is_none()
            {
                return None;
            }
            let parent = context.get_slot::<FrameParent>()?;
            if crate::context_ownership::local(scope, &parent.0) != owner {
                return None;
            }
            let host = context.get_slot::<FrameHost>()?;
            let host = host.0.to_local(scope)?;
            crate::browser_env::is_light_document_node(scope, host).then_some(context)
        })
        .collect()
}

#[op2]
fn op_frame_move_candidates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    nodes: v8::Local<'s, v8::Array>,
) -> v8::Local<'s, v8::Array> {
    let contexts = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    let owner = document.get_creation_context(scope);
    let mut values = Vec::new();
    for context in contexts {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some() {
            continue;
        }
        let Some(parent) = context.get_slot::<FrameParent>() else {
            continue;
        };
        if Some(crate::context_ownership::local(scope, &parent.0)) != owner {
            continue;
        }
        let Some(host) = context.get_slot::<FrameHost>() else {
            continue;
        };
        let Some(host) = host.0.to_local(scope) else {
            continue;
        };
        for index in 0..nodes.length() {
            let Some(node) = nodes
                .get_index(scope, index)
                .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
            else {
                continue;
            };
            if crate::browser_env::composed_contains_node(scope, node, host) {
                values.push(host.into());
                break;
            }
        }
    }
    v8::Array::new_with_elements(scope, &values)
}

#[op2]
fn op_window_child_frames<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Array> {
    let contexts = document
        .get_creation_context(scope)
        .map(|owner| frame_children(scope, owner))
        .unwrap_or_default();
    let values = contexts
        .into_iter()
        .map(|context| context.global(scope).into())
        .collect::<Vec<_>>();
    v8::Array::new_with_elements(scope, &values)
}

/// The bootstrap nesting depth of `window`'s realm: 0 for a top-level page.
#[op2(fast)]
fn op_window_bootstrap_depth(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> u32 {
    window
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<BootstrapDepth>().map(|depth| depth.0))
        .unwrap_or(0)
}

#[op2(fast)]
fn op_window_opaque(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> bool {
    window
        .get_creation_context(scope)
        .is_none_or(|context| window_is_opaque(scope, context))
}

fn window_is_opaque(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) -> bool {
    context.get_slot::<FrameSandbox>().map_or_else(
        || !context.get_security_token(scope).is_string(),
        |flags| flags.opaque,
    )
}

#[op2(fast)]
fn op_document_scripts_allowed(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document.get_creation_context(scope).is_some_and(|context| {
        context.get_slot::<FrameRetired>().is_none()
            && !context
                .get_slot::<FrameSandbox>()
                .is_some_and(|flags| flags.scripts_blocked)
    })
}

/// HTML "allowed by sandboxing to navigate" for a top-level target: a sandboxed
/// browsing context without `allow-top-navigation` may not navigate the top-level
/// document from script (turbo-surf#84). Shared by the page's own Location setters
/// (window_location.js) and the native cross-origin Location.
pub(crate) fn sandbox_blocks_top_navigation(
    source: v8::Local<v8::Context>,
    target: v8::Local<v8::Context>,
) -> bool {
    source != target
        && target.get_slot::<FrameParent>().is_none()
        && source
            .get_slot::<FrameSandbox>()
            .is_some_and(|flags| flags.top_navigation_without_activation_blocked)
}

/// Whether the calling (entered) realm may not navigate `window`'s Location. The
/// target realm comes from the window: an op's own current context is the realm that
/// owns the op functions, not the frame realm calling it.
#[op2(fast)]
fn op_location_navigation_sandboxed(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
) -> bool {
    let source = scope.get_entered_or_microtask_context();
    window
        .get_creation_context(scope)
        .is_some_and(|target| sandbox_blocks_top_navigation(source, target))
}

#[op2(fast)]
fn op_native_location_installed(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document
        .get_creation_context(scope)
        .is_some_and(window_proxy::location_installed)
}

#[op2(fast)]
fn op_native_window_proxy() -> bool {
    true
}

#[op2(fast)]
fn op_producer_window_proxy(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document.get_creation_context(scope).is_some_and(|context| {
        turbo_dom_browser_env::host_internals::auxiliary_context_identity(context).is_some()
    })
}

#[op2(fast)]
fn op_window_message_pending(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    // Bootstrap passes its own physical Document; a peer's task is not runnable here.
    let context = document.get_creation_context(scope).unwrap();
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    state
        .borrow::<FrameContexts>()
        .messages
        .iter()
        .any(|message| v8::Local::new(scope, &message.target) == context)
}

#[op2(fast)]
fn op_window_active(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> bool {
    window
        .get_creation_context(scope)
        .is_some_and(|context| context.get_slot::<FrameRetired>().is_none())
}

#[op2(reentrant)]
fn op_frame_finish<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    call_frame_helper(scope, "fireFrameLoad", &[])
        .ok_or_else(|| JsErrorBox::generic("frame lifecycle unavailable"))
}

#[op2(fast, reentrant)]
fn op_frame_parser_script_done(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
    index: u32,
) {
    let Some(context) = window.get_creation_context(scope) else {
        return;
    };
    if context.get_slot::<FrameRetired>().is_some() {
        return;
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let index = v8::Integer::new_from_unsigned(scope, index);
    call_frame_helper(scope, "frameParserScriptDone", &[index.into()]);
}

#[op2(fast, reentrant)]
fn op_frame_parser_done(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    call_frame_helper(scope, "frameParsingDone", &[])
        .ok_or_else(|| JsErrorBox::generic("frame lifecycle unavailable"))?;
    Ok(())
}

#[op2(fast, reentrant)]
fn op_frame_dom_ready(
    scope: &mut v8::PinScope,
    window: v8::Local<v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    call_frame_helper(scope, "frameDomReady", &[])
        .ok_or_else(|| JsErrorBox::generic("frame lifecycle unavailable"))?;
    Ok(())
}

#[op2(reentrant)]
fn op_frame_resources<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let global = context.global(scope);
    let key = v8::String::new(scope, "document").unwrap();
    let document = global.get(scope, key.into()).unwrap();
    async_owner::with_document(scope, context, |scope| {
        call_frame_helper(scope, "loadDocumentResources", &[document, global.into()])
    })
    .map_err(JsErrorBox::generic)?
    .ok_or_else(|| JsErrorBox::generic("frame resource loading unavailable"))
}

fn is_frame_attempt_owner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    window: v8::Local<'s, v8::Object>,
) -> bool {
    let caller = v8::Global::new(scope, scope.get_entered_or_microtask_context());
    let caller = v8::Local::new(scope, caller);
    window.strict_equals(parent.global(scope).into())
        && caller
            .get_security_token(scope)
            .strict_equals(parent.get_security_token(scope))
}

fn frame_attempt_owner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    let parent = parent_window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("frame owner context unavailable"))?;
    let caller = scope.get_entered_or_microtask_context();
    if !parent_window.strict_equals(parent.global(scope).into())
        || !caller
            .get_security_token(scope)
            .strict_equals(parent.get_security_token(scope))
    {
        return Err(JsErrorBox::generic("frame owner is not same-origin"));
    }
    Ok(parent)
}

#[op2(reentrant)]
fn op_frame_load_attempt<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    auxiliary_navigation::new_frame_load_attempt(scope, parent, host)
}

#[op2(nofast, reentrant)]
fn op_frame_load_complete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    attempt: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    auxiliary_navigation::complete_frame_load_attempt(scope, parent, host, attempt)
}

#[op2(fast, reentrant)]
fn op_frame_load_active<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    attempt: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    auxiliary_navigation::frame_load_attempt_active(scope, parent, host, attempt)
}

fn frame_window_document_current<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    document: v8::Local<'s, v8::Object>,
) -> bool {
    use turbo_dom_browser_env::host_internals as host;
    let Some(_document) = host::enter_context_document(context) else {
        return false;
    };
    let Some(root) = host::with_tree(|tree| tree.root()) else {
        return false;
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let actual = host::wrap(scope, root);
    actual.strict_equals(document.into()) && actual.get_creation_context(scope) == Some(context)
}

#[op2(nofast, reentrant)]
fn op_frame_load_window_valid<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    window: v8::Local<'s, v8::Object>,
    attempt: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    auxiliary_navigation::frame_load_attempt_active(scope, parent, host, attempt)?;
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("Frame window context unavailable"))?;
    if native_frame_is_retired(context) {
        return Ok(false);
    }
    if let Some(identity) =
        turbo_dom_browser_env::host_internals::auxiliary_context_identity(context)
    {
        if identity.closed {
            return Ok(false);
        }
    }
    let document = context
        .get_slot::<ActiveDocument>()
        .and_then(|document| document.0.to_local(scope))
        .ok_or_else(|| JsErrorBox::generic("Frame window document unavailable"))?;
    let actual_parent = context
        .get_slot::<FrameParent>()
        .and_then(|parent| parent.0.to_local(scope));
    let actual_host = context
        .get_slot::<FrameHost>()
        .and_then(|host| host.0.to_local(scope));
    if !window.strict_equals(context.global(scope).into())
        || actual_parent != Some(parent)
        || !actual_host.is_some_and(|saved| saved.strict_equals(host.into()))
        || !frame_window_document_current(scope, context, document)
    {
        return Err(JsErrorBox::generic("Frame window ownership changed"));
    }
    Ok(true)
}

#[op2(reentrant)]
fn op_create_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent_window: v8::Local<'s, v8::Object>,
    host: v8::Local<'s, v8::Object>,
    attempt: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let parent = frame_attempt_owner(scope, parent_window)?;
    let guard = auxiliary_navigation::start_frame_execution_deadline(scope, parent, host, attempt)
        .map_err(frame_start_error)?;
    let mut current = None;
    let result = (|| {
        let window = allocate_frame(scope, parent, None)?;
        let context = window
            .get_creation_context(scope)
            .ok_or_else(|| JsErrorBox::generic("Frame context unavailable"))?;
        current = Some(context);
        if cfg!(turbo_surf_native_proxy) {
            initialize_created_frame(scope, context, parent)?;
            auxiliary_navigation::bind_frame_execution(scope, context, parent, host, attempt)?;
        }
        Ok(window)
    })();
    finish_frame_document_transaction(
        scope,
        result,
        guard,
        FrameInstallOwnership {
            current,
            previous: None,
        },
    )
}

fn retire_frame_tree<'s>(scope: &mut v8::PinScope<'s, '_>, previous: v8::Local<'s, v8::Context>) {
    retire_frame_tree_impl(scope, previous, true, false);
}

// Frame allocation and document installation are separate synchronous native ops.
// If their caller was interrupted between them, no legitimate provisional frame
// can resume after the fully-unwound command boundary.
fn retire_uninstalled_frame_allocations(rt: &mut JsRuntime) {
    let contexts = rt
        .op_state()
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    deno_core::scope!(scope, rt);
    for context in contexts {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameContextMarker>().is_some()
            && context.get_slot::<FrameParent>().is_some()
            && context.get_slot::<FrameRetired>().is_none()
            && context.get_slot::<FrameConfigured>().is_none()
            && context.get_slot::<CspHandle>().is_none()
            && context.get_slot::<ActiveDocument>().is_none()
            && turbo_dom_browser_env::host_internals::auxiliary_context_identity(context).is_none()
        {
            retire_failed_frame_tree(scope, context);
        }
    }
}

// Failed initialization has no published document or runnable guest task. Stop
// native ownership without invoking partially installed JavaScript helpers.
fn retire_failed_frame_tree<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    previous: v8::Local<'s, v8::Context>,
) {
    retire_frame_tree_impl(scope, previous, false, false);
}

// Navigation retires the old document and its descendants, but transfers the
// navigating root's browsing-context identity to its replacement WindowProxy.
fn replace_frame_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    previous: v8::Local<'s, v8::Context>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    retire_frame_tree_impl(scope, previous, true, true);
    allocate_frame(scope, parent, Some(previous)).inspect_err(|_| {
        turbo_dom_browser_env::host_internals::retire_auxiliary_context(scope, previous);
    })
}

fn retire_failed_frame_navigation<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    current: v8::Local<'s, v8::Context>,
    previous: Option<v8::Local<'s, v8::Context>>,
) {
    retire_failed_frame_tree(scope, current);
    if let Some(previous) = previous {
        turbo_dom_browser_env::host_internals::retire_auxiliary_context(scope, previous);
    }
}

fn retire_frame_identity<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    preserved: Option<v8::Local<'s, v8::Context>>,
) {
    if preserved != Some(context) {
        turbo_dom_browser_env::host_internals::retire_auxiliary_context(scope, context);
    }
}

fn retire_frame_tree_impl<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    previous: v8::Local<'s, v8::Context>,
    call_helpers: bool,
    preserve_identity: bool,
) {
    let preserved = preserve_identity.then_some(previous);
    previous.set_slot(Rc::new(FrameDirectRetirement));
    let contexts = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    for context in contexts {
        let context = v8::Local::new(scope, context);
        let mut ancestor = context;
        loop {
            if ancestor == previous {
                if call_helpers {
                    let old_scope = &mut v8::ContextScope::new(scope, context);
                    let _ = call_frame_helper(old_scope, "cancelModuleGraphs", &[]);
                    let _ = call_frame_helper(old_scope, "cancelDocumentTasks", &[]);
                    let _ = call_frame_helper(old_scope, "shimCancelBindings", &[]);
                    let _ = call_frame_helper(old_scope, "retireResourceDocument", &[]);
                }
                if context.get_slot::<FrameRetired>().is_none() {
                    crate::script_inventory::retire_frame(scope, context);
                }
                crate::shim_bindings::retire(context);
                crate::native_timer_tasks::retire(context);
                dedicated_workers::retire_owner(scope, context);
                crate::remote_handles::retire_context(scope, context);
                fetch_streams::retire_context(scope, context);
                network_transports::retire_context(scope, context);
                web_transport_native::retire_context(scope, context);
                crate::message_ports::retire_context(scope, context);
                blob_urls::retire_context(scope, context);
                storage_events::retire(context);
                retire_frame_identity(scope, context, preserved);
                turbo_dom_browser_env::host_internals::retire_context(context);
                indexeddb_store::retire_context(scope, context);
                resident_image_assets::retire(context);
                initial_document_images::retire(scope, context);
                frame_history::retire(context);
                context.set_slot(Rc::new(FrameRetired));
                crate::context_ownership::release_parent(scope, context);
                retire_module_context(scope, context);
                break;
            }
            let Some(parent) = ancestor.get_slot::<FrameParent>() else {
                break;
            };
            ancestor = crate::context_ownership::local(scope, &parent.0);
        }
    }
    let state = JsRuntime::op_state_from(scope);
    let discarded = {
        let mut state = state.borrow_mut();
        let frames = state.borrow_mut::<FrameContexts>();
        frames.contexts.retain(|context| {
            v8::Local::new(scope, context)
                .get_slot::<FrameRetired>()
                .is_none()
        });
        let messages = std::mem::take(&mut frames.messages);
        let (discarded, deliverable) = messages
            .into_iter()
            .partition::<std::collections::VecDeque<_>, _>(|message| {
                v8::Local::new(scope, &message.target)
                    .get_slot::<FrameRetired>()
                    .is_some()
            });
        frames.messages = deliverable;
        discarded
    };
    // Native transfer destructors can touch endpoint queues; release them after
    // the op-state borrow. Messages addressed to a live parent remain pending.
    drop(discarded);
}

fn initialize_created_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    parent: v8::Local<'s, v8::Context>,
) -> Result<(), JsErrorBox> {
    let core = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .core
        .clone()
        .ok_or_else(|| JsErrorBox::generic("Frame host core unavailable"))?;
    let core = v8::Local::new(scope, core);
    let depth = context.get_slot::<FrameDepth>().map_or(1, |depth| depth.0);
    initialize_new_frame(scope, context, parent, core, depth)
}

fn allocate_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    previous: Option<v8::Local<'s, v8::Context>>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    if parent.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic(
            "cannot create a child of an inactive document",
        ));
    }
    let depth = parent
        .get_slot::<FrameDepth>()
        .map_or(1, |depth| depth.0 + 1);
    if depth > 12 {
        return Err(JsErrorBox::generic("iframe depth limit reached"));
    }
    let token = parent.get_security_token(scope);
    let state = JsRuntime::op_state_from(scope);
    let saved_core = state
        .borrow()
        .borrow::<FrameContexts>()
        .core
        .clone()
        .ok_or_else(|| JsErrorBox::generic("frame host core unavailable"))?;
    let _core = v8::Local::new(scope, saved_core);
    let context = window_proxy::context(scope, previous);
    crate::script_inventory::register_frame(scope, context);
    context.set_slot(Rc::new(FrameContextMarker));
    context.set_slot(Rc::new(FrameDepth(depth)));
    context.set_slot(Rc::new(FrameParent(
        crate::context_ownership::parent(scope, context, parent)
            .ok_or_else(|| JsErrorBox::generic("Frame parent ownership interrupted"))?,
    )));
    context.set_security_token(token);
    if let Some(capability) = parent.get_slot::<SharedMemoryCapability>() {
        context.set_slot(Rc::new((*capability).clone()));
    }
    // deno_core's isolate-wide Promise/import callbacks use these public slots.
    // Borrow the main realm's allocation; child contexts never own/decrement it.
    for slot in [
        deno_core::CONTEXT_STATE_SLOT_INDEX,
        deno_core::MODULE_MAP_SLOT_INDEX,
    ] {
        let pointer = parent.get_aligned_pointer_from_embedder_data(slot);
        // SAFETY: the main realm owns these pointers until this isolate drops.
        unsafe {
            context.set_aligned_pointer_in_embedder_data(slot, pointer);
        }
    }
    let global = context.global(scope);
    let retained = v8::Global::new(scope, context);
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<FrameContexts>()
        .contexts
        .push(retained);
    Ok(global)
}

/// Bring up a freshly-allocated child frame context: inherit the parent's CSP,
/// install the HTML scaffold / document / environment, and register the shared
/// crypto / audio / geometry cores. Split from [`allocate_frame`] to keep that
/// function under the complexity gate.
fn initialize_new_frame<'s>(
    outer: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    parent: v8::Local<'s, v8::Context>,
    core: v8::Local<'s, v8::Value>,
    depth: u32,
) -> Result<(), JsErrorBox> {
    let scope = &mut v8::ContextScope::new(outer, context);
    inherit_parent_csp(scope, context, parent);
    crate::browser_env::defer_key_order(scope);
    if JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<auxiliary_pages::Pages>()
        .enabled
    {
        turbo_dom_browser_env::host_internals::initialize_auxiliary_document(
            scope,
            "<!DOCTYPE html><html><head></head><body></body></html>",
        );
    } else {
        crate::browser_env::install_independent_html(
            scope,
            "<!DOCTYPE html><html><head></head><body></body></html>",
        );
    }
    install_css_authorization(scope)?;
    let facts = DocumentFacts::inherited(scope, context, parent);
    install_document_facts(scope, facts);
    window_proxy::install_document(scope);

    let namespace = crate::browser_env::engine_namespace(scope).ok_or_else(|| {
        storage_events::retire(context);
        indexeddb_store::retire_context(scope, context);
        resident_image_assets::retire(context);
        initial_document_images::retire(scope, context);
        context.set_slot(Rc::new(FrameRetired));
        crate::context_ownership::release_parent(scope, context);
        JsErrorBox::generic("frame initialization was interrupted")
    })?;
    let name = v8::String::new(scope, "isFrame").unwrap();
    let flag = v8::Boolean::new(scope, true);
    namespace.set(scope, name.into(), flag.into());
    context.set_slot(Rc::new(FrameEnvironment(
        crate::context_ownership::object(scope, namespace)
            .ok_or_else(|| JsErrorBox::generic("Frame environment ownership interrupted"))?,
    )));
    context.set_slot(Rc::new(BootstrapDepth(depth)));
    install_environment(scope, core).map_err(JsErrorBox::generic)?;
    let secure = secure_context(scope);
    let crypto_core = core
        .to_object(scope)
        .ok_or_else(|| JsErrorBox::generic("Native crypto core unavailable"))?;
    crate::crypto_backend::install(scope, crypto_core, secure).map_err(JsErrorBox::generic)?;
    crate::audio_backend::install(scope, crypto_core).map_err(JsErrorBox::generic)?;
    crate::geometry_backend::install(scope, crypto_core).map_err(JsErrorBox::generic)?;
    window_proxy::capture_exception(scope);
    crate::browser_env::finish_key_order(scope);
    if turbo_dom_browser_env::host_internals::auxiliary_context_identity(parent).is_some() {
        auxiliary_host::install_nested(scope, context, parent, "about:blank", "")
            .map_err(JsErrorBox::generic)?;
    }
    initialize_frame_scripts(scope, context)?;
    // Host capabilities are passed privately and never installed on the global.
    Ok(())
}

/// Copy the parent context's CSP / embedder / permissions / referrer policy
/// into a fresh handle attached to `context`, and register it with the host
/// bookkeeping map.
fn inherit_parent_csp<'s>(
    scope: &mut v8::ContextScope<'_, 's, v8::HandleScope<'_>>,
    context: v8::Local<'s, v8::Context>,
    parent: v8::Local<'s, v8::Context>,
) {
    let Some(parent_policy) = parent.get_slot::<CspHandle>() else {
        return;
    };
    let mut csp = CspHandle::new("about:blank", &[], "");
    csp.partition = parent_policy.partition.clone();
    let inherited = parent_policy.policy.borrow().current().clone();
    {
        let mut policy = csp.policy.borrow_mut();
        policy.header = inherited.clone();
        policy.initial_base.inherit_headers(&inherited);
        policy.active = inherited;
        policy.referrer_policy = parent_policy.policy.borrow().referrer_policy;
        policy.reporting_endpoints = parent_policy.policy.borrow().reporting_endpoints.clone();
        policy.embedder_policy = parent_policy.policy.borrow().embedder_policy;
        policy.permissions_policy = parent_policy.policy.borrow().permissions_policy.clone();
    }
    context.set_slot(Rc::new(csp.clone()));
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<CspContexts>()
        .0
        .insert(csp.id, csp);
}

#[op2(nofast, reentrant)]
fn op_run_local_timers<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    max: v8::Local<'s, v8::Value>,
) -> u32 {
    let Some(context) = document.get_creation_context(scope) else {
        return 0;
    };
    if context.get_slot::<FrameRetired>().is_some()
        || !context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .is_some_and(|active| active.strict_equals(document.into()))
    {
        return 0;
    }
    let max = max.number_value(scope).unwrap_or(0.0);
    if max.is_nan()
        || max <= 0.0
        || context
            .get_microtask_queue()
            .is_none_or(|queue| queue.is_running_microtasks())
    {
        return 0;
    }
    // Hydration may call this private drain from a Promise continuation. Such
    // turns cannot nest a full checkpoint, so the outer host pump owns their tasks.
    let active = &mut v8::ContextScope::new(scope, context);
    active.perform_microtask_checkpoint();
    let mut fired = 0;
    while f64::from(fired) < max
        && !active.is_execution_terminating()
        && context.get_slot::<FrameRetired>().is_none()
    {
        let _task = WindowTimerTask::new(active, context);
        let next = call_frame_helper(active, "runNextTimer", &[])
            .and_then(|value| value.uint32_value(active))
            .unwrap_or(0);
        if next == 0 {
            break;
        }
        fired += next;
        // Promise reactions and observers from this task finish before the next
        // timer, including a fullscreenchange task queued by requestFullscreen.
        active.perform_microtask_checkpoint();
    }
    fired
}

#[op2(fast)]
fn op_network_online(state: &mut OpState) -> bool {
    !state.borrow::<ClientHints>().is_offline()
}

#[op2(nofast, reentrant)]
fn op_sync_network_state(scope: &mut v8::PinScope) -> u32 {
    let frames = secondary_window_contexts(&JsRuntime::op_state_from(scope).borrow());
    let current = scope.get_current_context();
    let mut contexts = vec![v8::Global::new(scope, current)];
    contexts.extend(frames);
    let mut fired = 0;
    for context in contexts {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some() {
            continue;
        }
        let active = &mut v8::ContextScope::new(scope, context);
        for name in ["deliverNetworkState", "deliverEmulationState"] {
            if let Some(callback) = host_capability(active, context, name) {
                let receiver = v8::undefined(active);
                if let Some(value) = callback.call(active, receiver.into(), &[]) {
                    fired += value.uint32_value(active).unwrap_or(0);
                }
            }
        }
    }
    fired
}

#[op2(fast, reentrant)]
fn op_run_frame_timers(scope: &mut v8::PinScope) -> u32 {
    run_frame_timers(scope, 5000)
}

fn secondary_window_contexts(state: &OpState) -> Vec<v8::Global<v8::Context>> {
    let mut contexts = state.borrow::<FrameContexts>().contexts.clone();
    contexts.extend(auxiliary_pages::contexts(state));
    contexts
}

fn run_frame_timers(scope: &mut v8::PinScope, max: u32) -> u32 {
    let frames = secondary_window_contexts(&JsRuntime::op_state_from(scope).borrow());
    let mut fired = 0;
    for context in frames {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some() {
            continue;
        }
        let scope = &mut v8::ContextScope::new(scope, context);
        // The frame's namespace function, called natively (turbo-surf#87).
        let max = v8::Number::new(scope, f64::from(max));
        if let Some(result) = call_frame_helper(scope, "runTimers", &[max.into()]) {
            fired += result.uint32_value(scope).unwrap_or(0);
        }
    }
    fired
}

#[op2(fast, reentrant)]
fn op_frame_pending(scope: &mut v8::PinScope) -> u32 {
    let root = scope.get_current_context();
    let frames = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<FrameContexts>()
        .contexts
        .clone();
    let mut pending = 0;
    for context in frames {
        let context = v8::Local::new(scope, context);
        if context.get_slot::<FrameRetired>().is_some()
            || !auxiliary_pages::in_target_tree(scope, context, root)
        {
            continue;
        }
        let scope = &mut v8::ContextScope::new(scope, context);
        if call_frame_helper(scope, "pendingWork", &[])
            .is_some_and(|result| result.to_rust_string_lossy(scope) == "1")
        {
            pending += 1;
        }
    }
    pending
}

#[op2(reentrant)]
fn op_queue_frame_script<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    window: v8::Local<'s, v8::Object>,
    source: v8::Local<'s, v8::String>,
    #[string] mut source_url: String,
    response_id: u32,
    script_index: u32,
) -> Result<v8::Local<'s, v8::Promise>, JsErrorBox> {
    let mut code = crate::browser_env::string_code_units(scope, source);
    let caller = v8::Global::new(scope, scope.get_entered_or_microtask_context());
    let caller_local = v8::Local::new(scope, &caller);
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::generic("iframe document has been replaced"));
    }
    if context
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.scripts_blocked)
    {
        return Err(JsErrorBox::generic(
            "script execution is blocked by the iframe sandbox",
        ));
    }
    let same_origin = caller_local
        .get_security_token(scope)
        .strict_equals(context.get_security_token(scope));
    let response = if response_id != 0 {
        Some(
            state
                .borrow_mut::<FrameContexts>()
                .scripts
                .remove(&response_id)
                .ok_or_else(|| JsErrorBox::generic("frame script response unavailable"))?,
        )
    } else {
        None
    };
    let muted_errors = response
        .as_ref()
        .is_some_and(|response| response.muted_errors);
    if !same_origin {
        // Parent-side guest parsers can be replaced by page code. Cross-origin
        // execution must match the host's authenticated document/network bytes.
        let policy = context
            .get_slot::<FrameScriptPolicy>()
            .ok_or_else(|| JsErrorBox::generic("frame script policy unavailable"))?;
        if let Some(response) = response {
            if !policy.external.contains(&response.request_url) {
                return Err(JsErrorBox::generic(
                    "frame script URL is not authorized by its document",
                ));
            }
            code = response.code.encode_utf16().collect();
            source_url = response.url;
        } else {
            let candidate = normalized_frame_source(&code);
            if !policy
                .inline
                .iter()
                .any(|trusted| normalized_frame_source(trusted) == candidate)
            {
                return Err(JsErrorBox::generic(
                    "frame script body is not authorized by its document",
                ));
            }
            source_url = context
                .get_slot::<FrameDocumentSourceUrl>()
                .map_or_else(|| "about:blank".to_string(), |url| url.0.clone());
        }
    }
    let element = {
        let scope = &mut v8::ContextScope::new(scope, context);
        let index = v8::Integer::new_from_unsigned(scope, script_index);
        call_frame_helper(scope, "frameScriptElement", &[index.into()])
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
            .map(|value| v8::Global::new(scope, value))
    };
    let document = {
        let scope = &mut v8::ContextScope::new(scope, context);
        let document = call_frame_helper(scope, "frameScriptDocument", &[])
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
            .ok_or_else(|| JsErrorBox::generic("frame script document unavailable"))?;
        v8::Global::new(scope, document)
    };
    let scope = &mut v8::ContextScope::new(scope, caller_local);
    let resolver = v8::PromiseResolver::new(scope)
        .ok_or_else(|| JsErrorBox::generic("frame script completion allocation failed"))?;
    let promise = resolver.get_promise(scope);
    let context = v8::Global::new(scope, context);
    let queue = state.borrow_mut::<ClassicScripts>();
    queue.jobs.push_back(ClassicScriptJob {
        resolver: v8::Global::new(scope, resolver),
        source: source_url,
        code,
        context,
        waiter_context: caller,
        document,
        muted_errors,
        element,
    });
    Ok(promise)
}

fn normalized_frame_source(units: &[u16]) -> Vec<u16> {
    let mut source = Vec::with_capacity(units.len());
    let mut previous_cr = false;
    for &unit in units {
        if unit == 10 && previous_cr {
            previous_cr = false;
            continue;
        }
        previous_cr = unit == 13;
        source.push(if previous_cr { 10 } else { unit });
    }
    let start = source
        .iter()
        .take_while(|&&unit| char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace))
        .count();
    source.drain(..start);
    source
}

fn frame_document_url(scope: &mut v8::PinScope, state: &OpState) -> String {
    scope
        .get_entered_or_microtask_context()
        .get_slot::<FrameDocumentUrl>()
        .map(|url| url.0.clone())
        .unwrap_or_else(|| state.borrow::<Base>().0.clone())
}

struct DocumentRuntimeStateAccessor(v8::Weak<v8::Function>);
#[op2(fast)]
fn op_set_document_runtime_state_accessor(
    scope: &mut v8::PinScope,
    callback: v8::Local<v8::Function>,
) {
    if let Some(context) = callback.get_creation_context(scope) {
        let Some(callback) = crate::context_ownership::function(scope, callback) else {
            return;
        };
        context.set_slot(Rc::new(DocumentRuntimeStateAccessor(callback)));
    }
}
#[op2(fast, reentrant)]
fn op_register_document_stream_readiness<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    turbo_dom_browser_env::host_internals::register_document_stream_readiness(scope, document)
        .map_err(JsErrorBox::type_error)
}
#[op2(reentrant)]
fn op_document_runtime_state<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    document_runtime_state(scope, document)
}

fn document_runtime_state<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    let accessor = context
        .get_slot::<DocumentRuntimeStateAccessor>()
        .ok_or_else(|| JsErrorBox::type_error("Document context unavailable"))?;
    let callback = crate::context_ownership::local(scope, &accessor.0);
    let receiver = v8::undefined(scope).into();
    callback
        .call(scope, receiver, &[document.into()])
        .and_then(|value| value.to_object(scope))
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))
}

#[op2(reentrant)]
fn op_frame_owner_window<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    if document
        .get_creation_context(scope)
        .is_none_or(|context| context.get_slot::<FrameRetired>().is_some())
    {
        return Ok(v8::null(scope).into());
    }
    let state = document_runtime_state(scope, document)?;
    let key = v8::String::new(scope, "window").unwrap();
    state
        .get(scope, key.into())
        .ok_or_else(|| JsErrorBox::generic("Frame owner interrupted"))
}

#[op2(fast)]
fn op_document_cookie_allowed(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> bool {
    document
        .get_creation_context(scope)
        .is_some_and(|context| !window_is_opaque(scope, context))
}

#[op2(fast)]
fn op_set_inert_document_initializer(
    scope: &mut v8::PinScope,
    function: v8::Local<v8::Function>,
) -> Result<(), JsErrorBox> {
    if crate::browser_env::set_inert_document_initializer(scope, function) {
        Ok(())
    } else {
        Err(JsErrorBox::generic(
            "Inert document initializer installation interrupted",
        ))
    }
}

/// The document's parser scripts in parse order (declarative shadow roots included).
#[op2(reentrant)]
fn op_parser_scripts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Array> {
    let scripts = crate::browser_env::parser_scripts(scope, document)
        .into_iter()
        .map(Into::into)
        .collect::<Vec<v8::Local<v8::Value>>>();
    v8::Array::new_with_elements(scope, &scripts)
}

#[op2(reentrant)]
fn op_parse_html_document<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    html: v8::Local<v8::String>,
    sanitize: bool,
) -> v8::Local<'s, v8::Object> {
    let units = crate::browser_env::string_code_units(scope, html);
    crate::browser_env::parse_html_document_units(scope, &units, sanitize)
}

/// `DOMParser` / XHR `responseXML` XML parsing (turbo-dom#186): an inert `XMLDocument`
/// of `content_type`, Chrome's `<parsererror>` document for ill-formed input.
#[op2(reentrant)]
fn op_parse_xml_document<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    xml: v8::Local<v8::String>,
    #[string] content_type: &str,
) -> v8::Local<'s, v8::Object> {
    let units = crate::browser_env::string_code_units(scope, xml);
    crate::browser_env::parse_xml_document_units(scope, &units, content_type).document
}

/// XHR `responseXML` parsing: the `XMLDocument`, or `None` when the input is not
/// well-formed (Chrome's `responseXML` is `null` then). Uses turbo-dom's
/// `ParsedXmlDocument::well_formed`, so a literal `<parsererror>` in a well-formed
/// response stays content.
#[op2(reentrant)]
fn op_parse_xml_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    xml: v8::Local<v8::String>,
    #[string] content_type: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let units = crate::browser_env::string_code_units(scope, xml);
    let parsed = crate::browser_env::parse_xml_document_units(scope, &units, content_type);
    parsed.well_formed.then_some(parsed.document)
}

#[op2(reentrant)]
fn op_document_create_element<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[string] tag: &str,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    crate::browser_env::create_document_element(scope, document, tag)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))
}

#[op2(reentrant)]
fn op_document_import_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    node: v8::Local<'s, v8::Object>,
    deep: bool,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    crate::browser_env::import_document_node(scope, document, node, deep)
        .map_err(JsErrorBox::type_error)
}

#[op2(fast)]
fn op_document_has_active_window(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
) -> bool {
    document
        .get_creation_context(scope)
        .is_some_and(|context| context.get_slot::<FrameRetired>().is_none())
}

#[op2]
#[string]
fn op_document_location_url(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
) -> String {
    let Some(context) = document.get_creation_context(scope) else {
        return state.borrow::<Base>().0.clone();
    };
    if let Some(url) = window_proxy::location_url(context) {
        return url;
    }
    context.get_slot::<FrameDocumentLocation>().map_or_else(
        || state.borrow::<Base>().0.clone(),
        |location| location.0.clone(),
    )
}

fn frame_referrer_policy_token(
    scope: &mut v8::PinScope,
    host: v8::Local<v8::Object>,
) -> Option<String> {
    let token =
        crate::browser_env::node_attribute(scope, host, "referrerpolicy")?.to_ascii_lowercase();
    turbo_surf_core::referrer_policy::ReferrerPolicy::parse(&token).map(|_| token)
}

#[op2]
#[string]
fn op_frame_referrer_policy(scope: &mut v8::PinScope, host: v8::Local<v8::Object>) -> String {
    frame_referrer_policy_token(scope, host).unwrap_or_default()
}

#[op2]
#[string]
fn op_document_referrer(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) -> String {
    document
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<CspHandle>())
        .map_or_else(String::new, |handle| {
            handle.response_metadata.borrow().referrer.clone()
        })
}

#[op2]
#[string]
fn op_document_request_url(scope: &mut v8::PinScope, state: &mut OpState) -> String {
    frame_document_url(scope, state)
}

#[op2]
#[string]
fn op_frame_owner_metadata(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
) -> Result<String, JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Frame owner document unavailable"))?;
    let location = context.get_slot::<FrameDocumentLocation>().map_or_else(
        || state.borrow::<Base>().0.clone(),
        |location| location.0.clone(),
    );
    let origin = window_origin(scope, context);
    serde_json::to_string(&(location, origin))
        .map_err(|error| JsErrorBox::generic(error.to_string()))
}

#[op2(reentrant)]
#[string]
fn op_auxiliary_fallback_base(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
) -> Result<String, JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Document base owner is unavailable"))?;
    if let Some(parent) = context.get_slot::<FrameParent>() {
        let parent = parent
            .0
            .to_local(scope)
            .filter(|parent| parent.get_slot::<FrameRetired>().is_none())
            .ok_or_else(|| JsErrorBox::type_error("Document base parent is unavailable"))?;
        let scope = &mut v8::ContextScope::new(scope, parent);
        let callback = host_capability(scope, parent, "documentBaseURL")
            .ok_or_else(|| JsErrorBox::type_error("Document base capability is unavailable"))?;
        let receiver = v8::undefined(scope).into();
        return callback
            .call(scope, receiver, &[])
            .and_then(|value| v8::Local::<v8::String>::try_from(value).ok())
            .map(|value| value.to_rust_string_lossy(scope))
            .ok_or_else(|| JsErrorBox::type_error("Document base could not be read"));
    }
    Ok(context
        .get_slot::<AuxiliaryFallbackBase>()
        .map_or_else(String::new, |base| base.0.clone()))
}

#[op2]
#[string]
fn op_document_request_source(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
) -> String {
    document
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<FrameDocumentUrl>())
        .map_or_else(|| state.borrow::<Base>().0.clone(), |url| url.0.clone())
}

fn frame_cookie_site_is_opaque<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    mut context: v8::Local<'s, v8::Context>,
) -> bool {
    let mut origins = Vec::new();
    for _ in 0..64 {
        if window_is_opaque(scope, context) {
            return true;
        }
        origins.push(window_origin(scope, context));
        let Some(parent) = context.get_slot::<FrameParent>() else {
            return origins.last().is_none_or(|top| {
                origins
                    .iter()
                    .any(|origin| !turbo_surf_core::request_context::same_site(origin, top))
            });
        };
        context = crate::context_ownership::local(scope, &parent.0);
    }
    true
}

#[op2(reentrant)]
#[serde]
fn op_document_cookie_site<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<serde_json::Value, JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Request document unavailable"))?;
    let opaque = frame_cookie_site_is_opaque(scope, context);
    let (source, viewport_requested) = {
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        let source = state.borrow::<Base>().0.clone();
        let url = context
            .get_slot::<FrameDocumentLocation>()
            .map_or_else(|| source.clone(), |location| location.0.clone());
        (
            source,
            state.borrow::<ClientHints>().requests_viewport(&url),
        )
    };
    let viewport = if viewport_requested {
        Some(
            crate::live_layout_backend::request_viewport(scope, context)
                .map_err(JsErrorBox::generic)?,
        )
    } else {
        None
    };
    Ok(
        serde_json::json!({"top_level_source":source,"cookie_site_is_opaque":opaque,"viewport":viewport}),
    )
}

/// The cookie URL and jar a document's cookie APIs act on: a frame's own URL and
/// its partition jar, else the session's top-level document and jar.
fn document_cookie_target(
    scope: &mut v8::PinScope,
    state: &OpState,
    document: v8::Local<v8::Object>,
) -> (String, Jar) {
    let context = document.get_creation_context(scope);
    let url = context
        .as_ref()
        .and_then(|context| context.get_slot::<FrameDocumentUrl>())
        .map(|url| url.0.clone())
        .unwrap_or_else(|| state.borrow::<Base>().0.clone());
    let jar = context
        .and_then(|context| context.get_slot::<CspHandle>())
        .and_then(|handle| handle.partition.clone())
        .map_or_else(
            || state.borrow::<Jar>().clone(),
            |partition| partition.jar.clone(),
        );
    (url, jar)
}

#[op2]
#[string]
fn op_frame_cookie_get(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
) -> String {
    apply_report_cookies(state);
    let (url, jar) = document_cookie_target(scope, state, document);
    let value = jar.borrow().document_cookie(&url, cookie_now());
    value
}

#[op2(fast)]
fn op_frame_cookie_set(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
    #[string] line: &str,
) {
    apply_report_cookies(state);
    let (url, jar) = document_cookie_target(scope, state, document);
    jar.borrow_mut().set_from_document(&url, line, cookie_now());
}

/// The script-visible cookies of a document as CookieStore list items, in
/// `document.cookie` order (#108).
#[op2]
#[serde]
fn op_cookie_store_list(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    document: v8::Local<v8::Object>,
) -> serde_json::Value {
    apply_report_cookies(state);
    let (url, jar) = document_cookie_target(scope, state, document);
    let cookies = jar.borrow().cookies_for(&url, cookie_now());
    cookies
        .into_iter()
        .filter(|cookie| !cookie.http_only)
        .map(|cookie| {
            serde_json::json!({
                "domain": (!cookie.host_only).then_some(cookie.domain),
                "expires": cookie.expires_at.is_finite().then_some(cookie.expires_at),
                "name": cookie.name,
                "partitioned": false,
                "path": cookie.path,
                "sameSite": cookie.same_site,
                "secure": cookie.secure,
                "value": cookie.value,
            })
        })
        .collect()
}

type StorageEntries = Vec<(Vec<u16>, Vec<u16>)>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct StorageKey {
    partition: u32,
    site: String,
    origin: String,
    cross_site_ancestor: bool,
    session: bool,
    tab: u64,
}

#[derive(Default)]
struct StorageAreas {
    next: u32,
    next_tab: u64,
    by_origin: std::collections::BTreeMap<StorageKey, u32>,
    values: std::collections::BTreeMap<u32, StorageEntries>,
    subscribers: Vec<std::sync::Weak<std::sync::Mutex<storage_events::Inbox>>>,
    /// Private State Token issuers each top-frame origin has queried.
    private_token_issuers: std::collections::BTreeMap<String, Vec<String>>,
}

/// Native storage backing for one browsing tab across document navigations.
/// Independent handles have separate state. Frames share only within the same
/// top-level schemeful site, origin and credentialless partition.
struct StorageTab {
    areas: std::sync::Arc<std::sync::Mutex<StorageAreas>>,
    id: u64,
}
impl Drop for StorageTab {
    fn drop(&mut self) {
        let Ok(mut areas) = self.areas.lock() else {
            return;
        };
        let ids = areas
            .by_origin
            .iter()
            .filter_map(|(key, id)| (key.session && key.tab == self.id).then_some(*id))
            .collect::<Vec<_>>();
        areas
            .by_origin
            .retain(|key, _| !key.session || key.tab != self.id);
        for id in ids {
            areas.values.remove(&id);
        }
    }
}
#[derive(Clone)]
pub struct BrowserStorage(
    std::sync::Arc<std::sync::Mutex<StorageAreas>>,
    turbo_surf_core::http_cache::HttpCache,
    std::sync::Arc<StorageTab>,
    crate::csp_reporting::Reporter,
    std::sync::Arc<std::sync::RwLock<crate::browser_emulation::BrowserEmulation>>,
);
impl Default for BrowserStorage {
    fn default() -> Self {
        let areas = std::sync::Arc::new(std::sync::Mutex::new(StorageAreas::default()));
        Self(
            areas.clone(),
            turbo_surf_core::http_cache::HttpCache::default(),
            std::sync::Arc::new(StorageTab { areas, id: 0 }),
            crate::csp_reporting::Reporter::default(),
            Default::default(),
        )
    }
}
impl BrowserStorage {
    /// Select presentation for future sessions without replacing other preferences.
    pub fn set_animation_policy(&self, policy: crate::AnimationPolicy) -> Result<(), String> {
        self.4
            .write()
            .map_err(|_| "Context preferences unavailable")?
            .animations = policy;
        Ok(())
    }

    pub fn animation_policy(&self) -> crate::AnimationPolicy {
        self.with_emulation(|options| options.animations)
    }

    pub fn context_emulation_handle(&self) -> crate::ContextEmulationHandle {
        crate::ContextEmulationHandle::new(self.4.clone())
    }
    pub fn configure_emulation(&self, json: &str) -> Result<(), String> {
        let mut options: crate::browser_emulation::BrowserEmulation =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        options.validate()?;
        let changed = {
            let mut current = self
                .4
                .write()
                .map_err(|_| "Context preferences unavailable")?;
            options.changed = current.changed.clone();
            let changed = options.changed.clone();
            *current = options;
            changed
        };
        changed.notify_waiters();
        Ok(())
    }
    /// Bind hints to this owner's live preferences while retaining origin opt-in.
    pub fn client_hints(&self, hints: ClientHints) -> ClientHints {
        let preferences = self.4.clone();
        hints.with_color_scheme(move || {
            preferences.read().ok().and_then(|options| {
                options
                    .color_scheme
                    .as_deref()
                    .map(|scheme| scheme == "dark")
            })
        })
    }
    pub fn http_credentials(&self) -> Option<turbo_surf_core::http_auth::Credentials> {
        self.with_emulation(|options| options.http_credentials.clone())
    }
    pub fn request_headers(
        &self,
        authored: std::collections::BTreeMap<String, String>,
    ) -> std::collections::BTreeMap<String, String> {
        self.with_emulation(|options| options.request_headers(authored))
    }
    pub(crate) fn with_emulation<R>(
        &self,
        read: impl FnOnce(&crate::browser_emulation::BrowserEmulation) -> R,
    ) -> R {
        match self.4.read() {
            Ok(options) => read(&options),
            Err(_) => read(&Default::default()),
        }
    }
    pub(crate) fn emulation(&self) -> crate::browser_emulation::BrowserEmulation {
        self.4
            .read()
            .map(|options| options.clone())
            .unwrap_or_default()
    }
    /// Share the profile's native HTTP cache with host navigation/resource callers.
    pub fn http_cache(&self) -> turbo_surf_core::http_cache::HttpCache {
        self.1.clone()
    }
    /// A new tab shares local storage and HTTP cache, with its own session namespace.
    /// Clones retain this tab's identity across document navigation.
    pub fn new_tab(&self) -> Result<Self, String> {
        let id = {
            let mut areas = self.0.lock().map_err(|_| "Storage backing unavailable")?;
            areas.next_tab = areas
                .next_tab
                .checked_add(1)
                .ok_or("Too many browsing tabs")?;
            areas.next_tab
        };
        Ok(Self(
            self.0.clone(),
            self.1.clone(),
            std::sync::Arc::new(StorageTab {
                areas: self.0.clone(),
                id,
            }),
            self.3.clone(),
            std::sync::Arc::new(std::sync::RwLock::new(self.emulation())),
        ))
    }
    /// Storage side effects for actual native HTTP response headers. This
    /// captures native storage only; it cannot retain a profile/report owner.
    /// Call before guest response policy, never for a replayed cache entry.
    pub fn response_storage_effects(
        &self,
    ) -> std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>> {
        self.partition_response_effects(0)
    }
    fn partition_response_effects(
        &self,
        partition: u32,
    ) -> std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>> {
        let storage = self.0.clone();
        let cache = self.1.clone();
        std::sync::Arc::new(move |context, target, headers| {
            cache.observe_response(context, target, headers);
            clear_storage_from_response(&storage, partition, context, target, headers);
        })
    }
    #[cfg(test)]
    fn clear_from_response(
        &self,
        partition: u32,
        context: &RequestContext,
        target: &str,
        headers: &[(String, String)],
    ) {
        clear_storage_from_response(&self.0, partition, context, target, headers)
    }
}

/// True when `url` is a potentially-trustworthy origin for the purposes of
/// Fetch's "secure contexts" gate: https, or http on localhost / 127.0.0.1 / ::1.
fn is_trustworthy_target(url: &url::Url) -> bool {
    let loopback = match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    url.scheme() == "https" || url.scheme() == "http" && loopback
}

/// True when a response's `Clear-Site-Data` headers ask for the `"storage"`
/// (or `"*"`) directive.
fn clear_site_data_requests_storage(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("clear-site-data"))
        .any(|(_, value)| {
            value
                .split(',')
                .map(str::trim)
                .any(|token| matches!(token, "\"storage\"" | "\"*\""))
        })
}

/// Pick the right scope for `Clear-Site-Data`'s storage key. A top-level
/// navigation uses the target itself and is never a cross-site ancestor; a
/// subresource or iframe keeps the top-level source and flags cross-site
/// embedding so the right partitioned-storage rows match.
fn storage_clear_scope<'a>(context: &'a RequestContext, target: &'a str) -> (&'a str, bool) {
    let top_navigation =
        context.destination == Destination::Document && context.mode == RequestMode::Navigate;
    if top_navigation {
        return (target, false);
    }
    let source = context
        .top_level_source
        .as_deref()
        .or(context.source.as_deref())
        .unwrap_or(target);
    let cross_site_ancestor = context.cookie_site_is_opaque
        || context.destination == Destination::Iframe
            && !turbo_surf_core::request_context::same_site(source, target);
    (source, cross_site_ancestor)
}

fn clear_storage_from_response(
    storage: &std::sync::Mutex<StorageAreas>,
    partition: u32,
    context: &RequestContext,
    target: &str,
    headers: &[(String, String)],
) {
    let Ok(url) = url::Url::parse(target) else {
        return;
    };
    if !is_trustworthy_target(&url) || !context.sends_credentials(target) {
        return;
    }
    if !clear_site_data_requests_storage(headers) {
        return;
    }
    let (source, cross_site_ancestor) = storage_clear_scope(context, target);
    let Some(site) = turbo_surf_core::request_context::schemeful_site(source) else {
        return;
    };
    let Some(origin) = turbo_surf_core::request_context::origin(target) else {
        return;
    };
    let Ok(mut areas) = storage.lock() else {
        return;
    };
    let ids = areas
        .by_origin
        .iter()
        .filter(|(key, _)| {
            key.partition == partition
                && key.site == site
                && key.origin == origin
                && key.cross_site_ancestor == cross_site_ancestor
        })
        .map(|(key, id)| (*id, key.session))
        .collect::<Vec<_>>();
    let mut changed = Vec::new();
    for (id, session) in ids {
        if let Some(values) = areas.values.get_mut(&id) {
            // Chrome clears session namespaces and notifies their windows
            // even if empty; local storage only reports an actual change.
            if session || !values.is_empty() {
                values.clear();
                changed.push(id);
            }
        }
    }
    areas
        .subscribers
        .retain(|receiver| receiver.strong_count() != 0);
    let mut wake = Vec::new();
    for receiver in &areas.subscribers {
        let Some(receiver) = receiver.upgrade() else {
            continue;
        };
        let Ok(mut inbox) = receiver.lock() else {
            continue;
        };
        for area in &changed {
            inbox.push(*area);
        }
        if !changed.is_empty() {
            if let Some(waiter) = inbox.take_waiter() {
                wake.push(waiter);
            }
        }
    }
    drop(areas);
    for waiter in wake {
        waiter.wake();
    }
}

impl BrowserStorage {
    /// Host-only private transport injection for localhost certificate fixtures.
    #[doc(hidden)]
    pub fn set_csp_report_transport_for_testing(
        &mut self,
        client: turbo_surf_core::net::ReportClient,
    ) {
        self.3 = crate::csp_reporting::Reporter::with_client(client);
    }
    /// Native raw response effects. Capture storage/cache backing, never this
    /// profile or a V8/OpState owner, so pending IO cannot retain its sender.
    pub fn set_csp_report_response_effects(
        &self,
        effects: std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>>,
    ) {
        self.3.set_response_effects(effects);
    }
    #[doc(hidden)]
    pub fn csp_report_diagnostics_for_testing(&self) -> serde_json::Value {
        self.3.diagnostics()
    }
}

#[derive(Default)]
struct ReportCookieTargets(std::collections::HashMap<u64, std::rc::Weak<RefCell<CookieJar>>>);
fn apply_report_cookies(state: &mut OpState) {
    if !state.has::<BrowserStorage>() || !state.has::<ReportCookieTargets>() {
        return;
    }
    for (target, url, lines) in state.borrow::<BrowserStorage>().3.drain_cookies() {
        if let Some(jar) = state
            .borrow::<ReportCookieTargets>()
            .0
            .get(&target)
            .and_then(std::rc::Weak::upgrade)
        {
            jar.borrow_mut()
                .set_from_response(&url, &lines, cookie_now());
        }
    }
    state
        .borrow_mut::<ReportCookieTargets>()
        .0
        .retain(|_, jar| jar.strong_count() > 0);
}

#[op2(fast)]
fn op_storage_area(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    window: v8::Local<v8::Object>,
    session: bool,
    unpartitioned: bool,
) -> Result<u32, JsErrorBox> {
    storage_area(scope, state, window, session, unpartitioned)
}
fn storage_area(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    window: v8::Local<v8::Object>,
    session: bool,
    unpartitioned: bool,
) -> Result<u32, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    if !window.strict_equals(context.global(scope).into()) {
        return Err(JsErrorBox::type_error("Illegal invocation"));
    }
    if window_is_opaque(scope, context) {
        return Err(JsErrorBox::type_error(
            "Storage is unavailable to an opaque origin",
        ));
    }
    let origin = window_origin(scope, context);
    let source = if unpartitioned {
        origin.clone()
    } else {
        auxiliary_storage::site_source(scope, state, context)?
    };
    let site = turbo_surf_core::request_context::schemeful_site(&source).unwrap_or(source);
    let partition = context
        .get_slot::<CspHandle>()
        .and_then(|handle| handle.partition.clone())
        .map_or(0, |partition| partition.id);
    if !state.has::<BrowserStorage>() {
        state.put(BrowserStorage::default());
    }
    let backing = auxiliary_storage::backing(scope, state, context)?;
    let key = StorageKey {
        partition,
        site,
        origin,
        cross_site_ancestor: !unpartitioned && frame_cookie_site_is_opaque(scope, context),
        session,
        tab: if session { backing.2.id } else { 0 },
    };
    let mut areas = backing
        .0
        .lock()
        .map_err(|_| JsErrorBox::generic("Storage backing unavailable"))?;
    if let Some(id) = areas.by_origin.get(&key) {
        return Ok(*id);
    }
    areas.next = areas
        .next
        .checked_add(1)
        .ok_or_else(|| JsErrorBox::range_error("Too many storage areas"))?;
    let id = areas.next;
    areas.by_origin.insert(key, id);
    areas.values.insert(id, Vec::new());
    Ok(id)
}

/// Validate a factory's actual storage partition without retaining its realm.
#[op2(nofast, reentrant)]
fn op_idb_registry(
    scope: &mut v8::PinScope,
    state: &mut OpState,
    window: v8::Local<v8::Object>,
    unpartitioned: bool,
) -> Result<u32, JsErrorBox> {
    storage_area(scope, state, window, false, unpartitioned)
}
struct StorageFactory(v8::Weak<v8::Function>);
#[op2(fast)]
fn op_storage_factory(scope: &mut v8::PinScope, callback: v8::Local<v8::Function>) {
    if let Some(context) = callback.get_creation_context(scope) {
        if let Some(callback) = crate::context_ownership::function(scope, callback) {
            context.set_slot(Rc::new(StorageFactory(callback)));
        }
    }
}
#[op2(reentrant)]
fn op_storage_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    id: u32,
    session: bool,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    if !window.strict_equals(context.global(scope).into()) {
        return Err(JsErrorBox::type_error("Illegal invocation"));
    }
    let factory = context
        .get_slot::<StorageFactory>()
        .ok_or_else(|| JsErrorBox::generic("Storage context unavailable"))?;
    let callback = crate::context_ownership::local(scope, &factory.0);
    let scope = &mut v8::ContextScope::new(scope, context);
    let id = v8::Integer::new_from_unsigned(scope, id).into();
    let session = v8::Boolean::new(scope, session).into();
    let receiver = v8::undefined(scope).into();
    callback
        .call(scope, receiver, &[id, session])
        .ok_or_else(|| JsErrorBox::generic("Storage object creation interrupted"))
}

struct StorageAccessFactory(v8::Weak<v8::Function>);

#[op2(fast)]
fn op_storage_access_factory(scope: &mut v8::PinScope, callback: v8::Local<v8::Function>) {
    if let Some(context) = callback.get_creation_context(scope) {
        if let Some(callback) = crate::context_ownership::function(scope, callback) {
            context.set_slot(Rc::new(StorageAccessFactory(callback)));
        }
    }
}

#[op2(reentrant)]
fn op_storage_access_handle<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    types: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let context = document
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    let factory = context
        .get_slot::<StorageAccessFactory>()
        .ok_or_else(|| JsErrorBox::generic("Storage access context unavailable"))?;
    let callback = crate::context_ownership::local(scope, &factory.0);
    let scope = &mut v8::ContextScope::new(scope, context);
    let receiver = v8::undefined(scope).into();
    callback
        .call(scope, receiver, &[types.into()])
        .ok_or_else(|| JsErrorBox::generic("Storage handle creation interrupted"))
}

#[op2]
#[serde]
fn op_storage_access_state(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
) -> serde_json::Value {
    let Some(context) = document.get_creation_context(scope) else {
        return serde_json::Value::Null;
    };
    let opaque = window_is_opaque(scope, context);
    let credentialless = context
        .get_slot::<CspHandle>()
        .is_some_and(|handle| handle.partition.is_some());
    let policy = context.get_slot::<CspHandle>().is_none_or(|handle| {
        handle
            .policy
            .borrow()
            .permissions_policy
            .allows_self("storage-access", &window_origin(scope, context))
    });
    let sandbox = context
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.storage_access_blocked);
    serde_json::json!({"opaque":opaque,"credentialless":credentialless,"allowed":policy && !sandbox,"frame":context.get_slot::<FrameParent>().is_some()})
}

fn storage_string<'s>(scope: &mut v8::PinScope<'s, '_>, units: &[u16]) -> v8::Local<'s, v8::Value> {
    v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal)
        .unwrap()
        .into()
}

#[path = "storage_events.rs"]
mod storage_events;

enum StorageReply {
    QuotaExceeded,
    Null,
    Value(Vec<u16>),
    Keys(Vec<Vec<u16>>),
}

enum StorageEdit {
    Set(Option<usize>, Vec<u16>, Vec<u16>),
    Remove(usize),
    Clear,
}
impl StorageEdit {
    fn apply(self, values: &mut StorageEntries) {
        match self {
            Self::Set(Some(index), _, value) => values[index].1 = value,
            Self::Set(None, key, value) => values.push((key, value)),
            Self::Remove(index) => {
                values.remove(index);
            }
            Self::Clear => values.clear(),
        }
    }
}

/// `localStorage.getItem` / `removeItem` on a key longer than any stored one
/// cannot match — return null early (after validating the area id). Returns
/// `None` when the caller should fall through to a full dispatch.
fn short_circuit_oversized_storage_key<'s>(
    state: &OpState,
    scope: &mut v8::PinScope<'s, '_>,
    id: u32,
    command: &str,
    key_length: usize,
) -> Result<Option<v8::Local<'s, v8::Value>>, JsErrorBox> {
    const QUOTA_UNITS: usize = 5 * 1024 * 1024;
    if key_length <= QUOTA_UNITS || !matches!(command, "get" | "delete") {
        return Ok(None);
    }
    let backing = state.borrow::<BrowserStorage>().clone();
    let valid = backing
        .0
        .lock()
        .map_err(|_| JsErrorBox::generic("Storage backing unavailable"))?
        .values
        .contains_key(&id);
    if !valid {
        return Err(JsErrorBox::type_error("Storage area unavailable"));
    }
    Ok(Some(v8::null(scope).into()))
}

/// Dispatch one storage area operation ("get"/"set"/"delete"/"clear"/"keys")
/// to its backing entry list. Returns the wire reply and (for mutating calls)
/// the edit to apply plus the mutation record for the storage-event stream.
fn dispatch_storage_command(
    command: &str,
    values: &[(Vec<u16>, Vec<u16>)],
    key: Vec<u16>,
    value: Vec<u16>,
    url: String,
    quota_units: usize,
) -> Result<
    (
        StorageReply,
        Option<(StorageEdit, storage_events::Mutation)>,
    ),
    JsErrorBox,
> {
    match command {
        "get" => Ok((storage_get(values, &key), None)),
        "set" => storage_set(values, key, value, url, quota_units),
        "delete" => Ok(storage_delete(values, key, url)),
        "clear" => Ok(storage_clear(values, url)),
        "keys" => Ok((
            StorageReply::Keys(values.iter().map(|(name, _)| name.clone()).collect()),
            None,
        )),
        _ => Err(JsErrorBox::type_error("Unknown storage operation")),
    }
}

/// `getItem` — look up the value for a key or report null.
fn storage_get(values: &[(Vec<u16>, Vec<u16>)], key: &[u16]) -> StorageReply {
    values
        .iter()
        .find(|(name, _)| name.as_slice() == key)
        .map_or(StorageReply::Null, |(_, value)| {
            StorageReply::Value(value.clone())
        })
}

/// `setItem` — reject on quota, build the edit + mutation for an actual change,
/// or report Null when the new value already matches the stored one.
fn storage_set(
    values: &[(Vec<u16>, Vec<u16>)],
    key: Vec<u16>,
    value: Vec<u16>,
    url: String,
    quota_units: usize,
) -> Result<
    (
        StorageReply,
        Option<(StorageEdit, storage_events::Mutation)>,
    ),
    JsErrorBox,
> {
    let other_units: usize = values
        .iter()
        .filter(|(name, _)| *name != key)
        .map(|(name, value)| name.len() + value.len())
        .sum();
    if other_units + key.len() + value.len() > quota_units {
        return Ok((StorageReply::QuotaExceeded, None));
    }
    let index = values.iter().position(|(name, _)| *name == key);
    let edit = if index.is_none_or(|index| values[index].1 != value) {
        let mutation = storage_events::Mutation {
            key: Some(key.clone()),
            old: index.map(|index| values[index].1.clone()),
            new: Some(value.clone()),
            url,
        };
        Some((StorageEdit::Set(index, key, value), mutation))
    } else {
        None
    };
    Ok((StorageReply::Null, edit))
}

/// `removeItem` — build the edit + mutation when the key exists, else no-op.
fn storage_delete(
    values: &[(Vec<u16>, Vec<u16>)],
    key: Vec<u16>,
    url: String,
) -> (
    StorageReply,
    Option<(StorageEdit, storage_events::Mutation)>,
) {
    let Some(index) = values.iter().position(|(name, _)| *name == key) else {
        return (StorageReply::Null, None);
    };
    let edit = Some((
        StorageEdit::Remove(index),
        storage_events::Mutation {
            key: Some(key),
            old: Some(values[index].1.clone()),
            new: None,
            url,
        },
    ));
    (StorageReply::Null, edit)
}

/// `clear` — build the edit + mutation only when there's something to drop.
fn storage_clear(
    values: &[(Vec<u16>, Vec<u16>)],
    url: String,
) -> (
    StorageReply,
    Option<(StorageEdit, storage_events::Mutation)>,
) {
    if values.is_empty() {
        return (StorageReply::Null, None);
    }
    let edit = Some((
        StorageEdit::Clear,
        storage_events::Mutation {
            key: None,
            old: None,
            new: None,
            url,
        },
    ));
    (StorageReply::Null, edit)
}

#[op2]
fn op_storage_call<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    id: u32,
    receiver: v8::Local<'s, v8::Object>,
    #[string] command: &str,
    key: v8::Local<'s, v8::String>,
    value: v8::Local<'s, v8::String>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    const QUOTA_UNITS: usize = 5 * 1024 * 1024;
    let owner = receiver
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    if storage_id(scope, receiver)? != id {
        return Err(JsErrorBox::type_error("Illegal invocation"));
    }
    let location = window_proxy::location_url(owner);
    let url = location
        .or_else(|| {
            owner
                .get_slot::<FrameDocumentLocation>()
                .map(|url| url.0.clone())
        })
        .unwrap_or_else(|| state.borrow::<Base>().0.clone());
    if command == "set" && key.length() + value.length() > QUOTA_UNITS {
        return Ok(storage_reply_to_js(scope, StorageReply::QuotaExceeded));
    }
    // An oversized key cannot have been stored. Avoid materializing a guest rope
    // that cannot possibly match an entry or pass the write quota.
    if let Some(out) = short_circuit_oversized_storage_key(state, scope, id, command, key.length())?
    {
        return Ok(out);
    }
    let recipients = storage_events::recipients(scope, state, Some(owner), id);
    let key = crate::browser_env::string_code_units(scope, key);
    let value = crate::browser_env::string_code_units(scope, value);
    let (reply, wake) = {
        let backing = state.borrow::<BrowserStorage>().clone();
        let mut areas = backing
            .0
            .lock()
            .map_err(|_| JsErrorBox::generic("Storage backing unavailable"))?;
        let StorageAreas {
            values,
            subscribers,
            ..
        } = &mut *areas;
        let values = values
            .get_mut(&id)
            .ok_or_else(|| JsErrorBox::type_error("Storage area unavailable"))?;
        let (reply, edit) =
            dispatch_storage_command(command, values, key, value, url, QUOTA_UNITS)?;
        let wake = if let Some((edit, mutation)) = edit {
            storage_events::commit(state, recipients, subscribers, id, mutation, || {
                edit.apply(values)
            })?
        } else {
            Vec::new()
        };
        (reply, wake)
    };
    for waiter in wake {
        waiter.wake();
    }
    // V8 allocation may collect a credentialless realm whose native partition
    // destructor reclaims this storage; no backing lock can survive that call.
    Ok(storage_reply_to_js(scope, reply))
}

/// Convert the sync reply from [`dispatch_storage_command`] into the V8 value
/// the caller will see (null / string / array).
fn storage_reply_to_js<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    reply: StorageReply,
) -> v8::Local<'s, v8::Value> {
    match reply {
        StorageReply::QuotaExceeded => v8::Integer::new(scope, -1).into(),
        StorageReply::Null => v8::null(scope).into(),
        StorageReply::Value(units) => storage_string(scope, &units),
        StorageReply::Keys(keys) => {
            let array = v8::Array::new(scope, keys.len() as i32);
            for (index, key) in keys.iter().enumerate() {
                let key = storage_string(scope, key);
                array.set_index(scope, index as u32, key);
            }
            array.into()
        }
    }
}

#[op2(fast)]
fn op_storage_bind(scope: &mut v8::PinScope, object: v8::Local<v8::Object>, id: u32) {
    let name = v8::String::new(scope, "turbo-surf.Storage.area").unwrap();
    let key = v8::Private::for_api(scope, Some(name));
    let value = v8::Integer::new_from_unsigned(scope, id);
    object.set_private(scope, key, value.into());
}

#[op2(reentrant)]
fn op_interface_record_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Value> {
    crate::browser_env::get_interface_record(scope, object)
        .unwrap_or_else(|| v8::undefined(scope).into())
}

#[op2(fast, reentrant)]
fn op_interface_record_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    record: v8::Local<'s, v8::Value>,
) -> bool {
    crate::browser_env::set_interface_record(scope, object, record)
}

#[op2(fast)]
fn op_storage_id(scope: &mut v8::PinScope, receiver: v8::Local<v8::Value>) -> u32 {
    let Ok(object) = v8::Local::<v8::Object>::try_from(receiver) else {
        return 0;
    };
    storage_id(scope, object).unwrap_or(0)
}
fn storage_id(scope: &mut v8::PinScope, object: v8::Local<v8::Object>) -> Result<u32, JsErrorBox> {
    let name = v8::String::new(scope, "turbo-surf.Storage.area").unwrap();
    let key = v8::Private::for_api(scope, Some(name));
    object
        .get_private(scope, key)
        .filter(|value| value.is_uint32())
        .and_then(|value| value.uint32_value(scope))
        .filter(|id| *id != 0)
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))
}

struct RuntimeCore(v8::Weak<v8::Object>);

/// Native platform factories receive captured bootstrap prototypes, never page arguments.
pub(crate) fn platform_object_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    let owner = platform_value_context(scope, prototype)?;
    if owner.get_slot::<FrameRetired>().is_some() {
        return Err(JsErrorBox::type_error(
            "Native platform owner is closed or invalid",
        ));
    }
    Ok(owner)
}

#[cfg(test)]
#[path = "platform_value_context_tests.rs"]
mod platform_value_context_tests;

/// Passive value allocation preserves a retained realm without admitting new work.
pub(crate) fn platform_value_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Context>, JsErrorBox> {
    let owner = prototype
        .get_creation_context(scope)
        .ok_or_else(|| JsErrorBox::type_error("Native platform owner unavailable"))?;
    let owner = v8::Global::new(scope, owner);
    let owner = v8::Local::new(scope, &owner);
    if owner.get_slot::<CspHandle>().is_none() {
        return Err(JsErrorBox::type_error(
            "Native platform owner is closed or invalid",
        ));
    }
    let caller = scope.get_current_context();
    let caller_core = caller
        .get_slot::<RuntimeCore>()
        .and_then(|core| core.0.to_local(scope));
    let owner_core = owner
        .get_slot::<RuntimeCore>()
        .and_then(|core| core.0.to_local(scope));
    if !caller_core
        .zip(owner_core)
        .is_some_and(|(caller, owner)| caller.strict_equals(owner.into()))
    {
        return Err(JsErrorBox::type_error(
            "Native platform owner belongs to another actor",
        ));
    }
    Ok(owner)
}

#[op2(fast)]
fn op_capture_runtime_core(scope: &mut v8::PinScope, core: v8::Local<v8::Object>) {
    let context = scope.get_current_context();
    let Some(owned_core) = crate::context_ownership::object(scope, core) else {
        return;
    };
    context.set_slot(Rc::new(RuntimeCore(owned_core)));
    let core_value: v8::Local<v8::Value> = core.into();
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<FrameContexts>()
        .core = Some(v8::Global::new(scope, core_value));
}

/// The private key holding a realm's promise-rejection dispatcher (turbo-surf#103),
/// `{unhandled, handled}`, on that realm's own global: no host handle keeps a retired
/// frame realm alive.
fn rejection_realm_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Private>> {
    let name = v8::String::new(scope, "turbo-surf.rejectionRealm")?;
    Some(v8::Private::for_api(scope, Some(name)))
}

#[op2(fast)]
fn op_register_rejection_realm(scope: &mut v8::PinScope, realm: v8::Local<v8::Object>) {
    // Frame bootstraps call the main realm's op functions, so the calling context is
    // not the registering realm: the dispatcher object's own creation context is.
    let (Some(context), Some(key)) = (
        realm.get_creation_context(scope),
        rejection_realm_key(scope),
    ) else {
        return;
    };
    context.global(scope).set_private(scope, key, realm.into());
}

/// deno_core's reject callback is isolate-wide and frame contexts borrow the main
/// realm's state, so its report reaches whichever realm installed the JS handler last.
/// Chrome reports on the global of the realm that created the promise: route there.
#[op2(fast, reentrant)]
fn op_route_promise_rejection(
    scope: &mut v8::PinScope,
    promise: v8::Local<v8::Object>,
    reason: v8::Local<v8::Value>,
    handled: bool,
) -> bool {
    // No creation context or tracker key: not a page realm, so deno_core's default
    // reporting applies on purpose.
    let (Some(context), Some(key)) = (
        promise.get_creation_context(scope),
        rejection_realm_key(scope),
    ) else {
        return false;
    };
    // E is not a Window. Preserve core's default reporting for an unknown
    // infrastructure rejection instead of queuing a task on its blank document.
    if context
        .get_slot::<private_boundary::Infrastructure>()
        .is_some()
    {
        return false;
    }
    // A page realm the report cannot reach (not yet tracked, or retired) is logged and
    // handled: a routing miss must never abort the session.
    let miss = || {
        eprintln!("turbo-surf: unrouted promise rejection (handled = {handled})");
        true
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let Some(realm) = context
        .global(scope)
        .get_private(scope, key)
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    else {
        return miss();
    };
    let name = if handled { "handled" } else { "unhandled" };
    let Some(key) = v8::String::new(scope, name) else {
        return miss();
    };
    let Some(method) = realm
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
    else {
        return miss();
    };
    method
        .call(scope, realm.into(), &[promise.into(), reason])
        .is_some()
        || miss()
}

fn register_network_activity_context<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) {
    let target = auxiliary_pages::top_level_identity(scope, context);
    let shared = JsRuntime::op_state_from(scope);
    let state = shared.borrow();
    let log = state.borrow::<NetworkLog>();
    if let Some(loader) = state.try_borrow::<ModuleNetworkLog>() {
        *loader.0.borrow_mut() = log.clone();
    }
    if let (Some(target), Some(csp)) = (target, context.get_slot::<CspHandle>()) {
        log.register_network_context(csp.id, &target.0.to_string());
    }
}

fn install_environment<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    core: v8::Local<'s, v8::Value>,
) -> Result<(), String> {
    let context = scope.get_current_context();
    // Every Window starts with the same font policy that web-font detach restores.
    // Discovery already ran before the isolate's first guest turn.
    if let Some(fonts) = crate::live_layout_backend::loaded_system_fonts() {
        crate::browser_env::set_canvas_fonts(context, fonts.clone());
    }
    register_network_activity_context(scope, context);
    let core_object = core
        .to_object(scope)
        .ok_or("Native runtime core unavailable")?;
    let core_handle = crate::context_ownership::object(scope, core_object)
        .ok_or("Native runtime core ownership interrupted")?;
    context.set_slot(Rc::new(RuntimeCore(core_handle)));
    crate::animation_policy::install(scope)?;
    // A navigation can be interrupted while trusted bootstrap is compiling. The
    // retained WindowProxy must never expose bootstrap-only host capabilities.
    v8::tc_scope!(let scope, scope);
    let web_source = v8::String::new(scope, crate::web_streams_backend::SOURCE).unwrap();
    let web_factory = v8::Script::compile(scope, web_source, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or("Native stream initialization failed")?;
    let namespace = crate::browser_env::engine_namespace(scope)
        .ok_or("Native environment namespace unavailable")?;
    let boundary = private_boundary::capabilities(scope)?;
    let code = v8::String::new(scope, ENV_BOOTSTRAP).unwrap();
    let function = v8::Script::compile(scope, code, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok());
    if let Some(function) = function {
        let receiver = v8::undefined(scope);
        if function
            .call(
                scope,
                receiver.into(),
                &[core, web_factory.into(), namespace.into(), boundary.into()],
            )
            .is_some()
        {
            crate::browser_env::capture_popover_scheduler(scope);
            crate::browser_env::capture_window_event_interfaces(scope);
            scope
                .get_current_context()
                .set_slot(Rc::new(crate::browser_env::PointerLockPolicy {
                    activation: host_user_activation,
                    sandboxed: pointer_lock_sandboxed,
                }));
            crate::browser_env::capture_file_host(scope);
            code_generation::install_code_generation_authorization(scope)?;
            return Ok(());
        }
    }
    Err(scope
        .exception()
        .map(|error| error.to_rust_string_lossy(scope))
        .unwrap_or_else(|| "Native environment initialization failed".into()))
}

/// The realm's sandboxed pointer lock flag, read when a lock request runs.
fn pointer_lock_sandboxed(context: v8::Local<v8::Context>) -> bool {
    context
        .get_slot::<FrameSandbox>()
        .is_some_and(|flags| flags.pointer_lock_blocked)
}

pub(crate) fn native_pointer_media_capability(context: v8::Local<v8::Context>) -> bool {
    context.get_slot::<HostInputDriver>().is_some()
}

pub(crate) fn native_frame_layout_host<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Option<v8::Local<'s, v8::Object>> {
    if context.get_slot::<FrameRetired>().is_some() {
        return None;
    }
    context.get_slot::<FrameHost>()?.0.to_local(scope)
}

pub(crate) fn native_frame_is_retired(context: v8::Local<v8::Context>) -> bool {
    context.get_slot::<FrameRetired>().is_some()
}

#[op2(fast)]
fn op_window_media_state(scope: &mut v8::PinScope, window: v8::Local<v8::Object>) -> u32 {
    let Some(context) = window.get_creation_context(scope) else {
        return 0;
    };
    if context.get_slot::<FrameDirectRetirement>().is_some() {
        0
    } else if context.get_slot::<FrameRetired>().is_some() {
        1
    } else {
        2
    }
}

#[op2(fast)]
fn op_driver_sync_changed(state: &mut OpState) {
    driver_sync::changed(state);
}

#[op2(reentrant)]
#[string]
fn op_history_document_id<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<String, JsErrorBox> {
    native_history::document_id_for_script(scope, document)
}

#[op2(nofast)]
fn op_script_navigation_admitted(scope: &mut v8::PinScope, #[string] target: String) {
    driver_sync::changed(&mut JsRuntime::op_state_from(scope).borrow_mut());
    script_navigation::record(
        scope.get_entered_or_microtask_context(),
        scope.get_current_context(),
        target,
    );
}

struct HostInputDriver {
    pointer: v8::Weak<v8::Function>,
    initialize_cursor: v8::Weak<v8::Function>,
    input: v8::Weak<v8::Function>,
    cancel: v8::Weak<v8::Function>,
    reconcile: v8::Weak<v8::Function>,
}

#[op2(fast)]
fn op_set_host_input_driver<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: v8::Local<'s, v8::Function>,
    cancel: v8::Local<'s, v8::Function>,
    initialize_cursor: v8::Local<'s, v8::Function>,
    pointer: v8::Local<'s, v8::Function>,
    reconcile: v8::Local<'s, v8::Function>,
) {
    register_host_input_driver(
        scope,
        [callback, cancel, initialize_cursor, pointer, reconcile],
    );
}

fn register_host_input_driver<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callbacks: [v8::Local<'s, v8::Function>; 5],
) {
    let context = callbacks[0]
        .get_creation_context(scope)
        .expect("host input callback realm");
    let Some([input, cancel, initialize_cursor, pointer, reconcile]) =
        crate::context_ownership::functions(scope, callbacks)
    else {
        return;
    };
    context.set_slot(Rc::new(HostInputDriver {
        pointer,
        input,
        cancel,
        initialize_cursor,
        reconcile,
    }));
}

#[op2(nofast, reentrant)]
fn op_event_trust(scope: &mut v8::PinScope, event: v8::Local<v8::Object>, timestamp: f64) {
    crate::browser_env::mark_event_trusted(scope, event, (timestamp >= 0.0).then_some(timestamp));
}

/// The host input driver's pointer capture / lock steps on the binding's native state.
#[op2]
fn op_host_pointer<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    #[string] command: String,
) -> v8::Local<'s, v8::Value> {
    crate::browser_env::host_pointer(scope, document, &command)
}

#[op2(nofast, reentrant)]
fn op_dispatch_host_event(
    scope: &mut v8::PinScope,
    event: v8::Local<v8::Object>,
    target: v8::Local<v8::Object>,
) {
    crate::browser_env::dispatch_host_event(scope, event, target);
}

deno_core::extension!(
    turbo_dom,
    ops = [
        op_create_frame,
        op_frame_load_attempt,
        op_frame_load_active,
        op_frame_load_complete,
        op_frame_load_window_valid,
        op_frame_host_helper,
        op_windows_same_origin,
        op_window_parent,
        op_frame_owner_element,
        op_window_top,
        op_window_post_message,
        op_window_post_message_entry,
        op_frame_set_document,
        op_retire_frame,
        op_window_active,
        op_window_media_state,
        op_window_message_pending,
        op_native_window_proxy,
        op_producer_window_proxy,
        auxiliary_host::op_auxiliary_anchor_default,
        op_native_location_installed,
        op_location_navigation_sandboxed,
        op_location_object,
        op_location_seed,
        op_location_ancestor_origins,
        op_window_opaque,
        op_document_scripts_allowed,
        op_set_frame_navigator,
        op_window_child_frames,
        op_window_bootstrap_depth,
        op_frame_move_candidates,
        op_frame_finish,
        op_frame_dom_ready,
        op_frame_parser_done,
        op_frame_parser_script_done,
        op_frame_scripts,
        op_frame_resources,
        op_timer_clock,
        crate::native_timer_tasks::op_timer_queue_pending,
        op_task_sequence,
        op_timer_offset,
        op_window_timers_realtime,
        op_timer_advance,
        op_timer_nesting,
        op_timer_set_nesting,
        op_timer_task_active,
        op_timer_publish_task_base,
        op_timer_agent_task_base,
        op_run_local_timers,
        op_run_frame_timers,
        op_network_online,
        op_sync_network_state,
        op_engine_task_scope,
        op_frame_pending,
        op_queue_frame_script,
        op_frame_module,
        op_event_trust,
        op_register_rejection_realm,
        op_route_promise_rejection,
        op_set_host_input_driver,
        input_runs::op_host_input_check,
        document_navigation::op_driver_navigation_active,
        input_runs::op_host_input_delay,
        input_documents::op_host_pointer_device,
        input_documents::op_host_pointer_position,
        input_documents::op_host_pointer_coordinates,
        input_documents::op_host_page_pointer,
        input_documents::op_host_child_pointer,
        op_host_user_activation,
        op_host_input_dispatch,
        op_host_close_request,
        op_host_light_dismiss,
        op_host_modal_backdrop,
        op_user_activation_snapshot,
        op_user_activation_install,
        op_user_activation_navigator,
        op_user_activation_read,
        op_script_navigation_admitted,
        op_history_document_id,
        op_history_initialize,
        op_history_precommit,
        op_history_clone,
        op_history_select,
        op_history_ack,
        op_history_notify,
        op_history_status,
        op_history_scroll_restoration,
        op_history_queue_task,
        op_history_traverse,
        op_driver_sync_changed,
        op_capture_runtime_core,
        op_set_host_capabilities,
        op_form_data_entries,
        op_form_data_finish,
        op_form_data_event,
        op_form_navigation_blocked,
        op_storage_area,
        op_idb_registry,
        indexeddb_store::op_idb_clone,
        indexeddb_store::op_idb_load,
        indexeddb_store::op_idb_save,
        indexeddb_store::op_idb_delete,
        indexeddb_store::op_idb_databases,
        indexeddb_store::op_idb_live,
        crate::indexed_db::op_idb_dispatch,
        op_storage_factory,
        op_storage_object,
        op_storage_access_factory,
        op_storage_access_handle,
        op_storage_access_state,
        op_storage_call,
        storage_events::op_storage_events_factory,
        storage_events::op_storage_events,
        storage_events::op_storage_event_create,
        op_storage_bind,
        op_infrastructure_adopt_crypto_key,
        op_infrastructure_active,
        op_infrastructure_origin,
        op_interface_record_get,
        op_interface_record_set,
        op_storage_id,
        op_dispatch_host_event,
        op_host_pointer,
        native_hover::op_host_hover_commit,
        native_drag::op_host_drag_begin,
        native_drag::op_host_drag_associate,
        native_drag::op_host_drag_disassociate,
        native_drag::op_host_drag_finish,
        native_drag::op_host_drag_dispose,
        keyboard_commands::op_host_caret_selection,
        keyboard_commands::op_host_sequential_focus,
        keyboard_commands::op_host_keyboard_delete,
        keyboard_commands::op_host_editing_input,
        crate::locator_dom::op_locator_revision,
        crate::locator_dom::op_locator_has_shadow,
        crate::stream_transfers::op_stream_transfer_install,
        crate::web_streams_backend::op_web_abort_bind,
        crate::web_streams_backend::op_web_abort_listener,
        crate::web_streams_backend::op_web_abort_dispatch,
        op_install_microtask_queue,
        crate::window_named_properties::op_install_window_named_properties,
        crate::window_named_properties::op_window_named_elements,
        op_report_exception,
        op_value_is_promise,
        op_frame_cookie_get,
        op_document_location_url,
        op_frame_request_partition,
        op_document_request_url,
        op_document_referrer,
        op_frame_referrer_policy,
        op_document_request_source,
        op_auxiliary_fallback_base,
        op_frame_owner_metadata,
        op_frame_owner_window,
        op_document_cookie_site,
        op_set_document_runtime_state_accessor,
        op_register_document_stream_readiness,
        op_document_runtime_state,
        op_document_has_active_window,
        op_document_cookie_allowed,
        op_parse_html_document,
        op_parse_xml_document,
        op_parse_xml_response,
        op_parser_scripts,
        document_content::op_replace_document_content,
        op_trusted_type_string,
        op_timer_code_allowed,
        op_run_timer_code,
        op_set_inert_document_initializer,
        op_document_create_element,
        op_document_import_node,
        op_frame_cookie_set,
        op_cookie_store_list,
        op_queue_classic_script,
        op_install_resource_consumer,
        op_prepare_resource_script,
        op_retire_resource_document,
        op_execute_inline_script,
        op_cookie_get,
        op_cookie_set,
        fetch_streams::op_fetch_prepare,
        fetch_streams::op_fetch_prepare_frame,
        fetch_streams::op_fetch_upload_start,
        fetch_streams::op_fetch_upload_write,
        fetch_streams::op_fetch_upload_finish,
        fetch_streams::op_fetch_watch_body,
        fetch_streams::op_fetch_cancel,
        fetch_streams::op_fetch_abort,
        fetch_streams::op_fetch_release,
        fetch_streams::op_fetch_read,
        op_fetch,
        crate::shim_bindings::op_shim_binding_pending,
        op_shim_binding_scripts,
        op_shim_binding_bag,
        op_shim_binding_namespace,
        op_page_diagnostic,
        op_page_lifecycle,
        op_console_message,
        dialog_ops::op_dialog,
        network_transports::op_connect_allowed,
        network_transports::op_ws_open,
        network_transports::op_ws_send_text,
        network_transports::op_ws_send_binary,
        network_transports::op_ws_close,
        network_transports::op_ws_drop,
        network_transports::op_ws_next,
        network_transports::op_net_transport_hold,
        web_transport_native::op_wt_start,
        web_transport_native::op_wt_ready,
        web_transport_native::op_wt_closed,
        web_transport_native::op_wt_close,
        web_transport_native::op_wt_stream,
        web_transport_native::op_wt_read,
        web_transport_native::op_wt_write,
        web_transport_native::op_wt_finish,
        web_transport_native::op_wt_stop,
        web_transport_native::op_wt_datagram_read,
        web_transport_native::op_wt_datagram_write,
        blob_urls::op_blob_url_create,
        blob_urls::op_blob_url_revoke,
        blob_urls::op_blob_url_key,
        blob_urls::op_blob_url_read,
        blob_urls::op_blob_url_download,
        sync_xhr::op_fetch_sync,
        op_load_image,
        resident_image_assets::op_begin_image_asset,
        resident_image_assets::op_commit_image_asset,
        resident_image_assets::op_discard_image_asset,
        op_decode_data_image,
        op_dictionary_active,
        op_dictionary_headers,
        op_dictionary_links,
        op_dictionary_prepare,
        op_user_agent,
        op_fingerprint,
        op_browser_brands,
        op_browser_device_memory,
        op_is_secure_context,
        op_shared_memory_allowed,
        op_now_perf,
        op_now_epoch,
        op_inline_module,
        op_module_credentials,
        module_preloads::op_module_prefetch,
        module_preloads::op_module_prefetch_reset,
        op_csp_context,
        op_csp_base_url,
        op_permissions_policy,
        context_geolocation::op_context_emulation,
        op_document_feature_enabled,
        op_private_token_issuer,
        op_private_token_query,
        op_origin_agent_cluster,
        op_document_origin_opaque,
        op_iframe_permissions_policy,
        op_csp_meta,
        op_referrer_meta,
        op_csp_finish_parser,
        op_csp_request,
        op_frame_script_allowed,
        op_worker_create,
        op_worker_start,
        op_worker_post,
        op_worker_deliver,
        op_worker_host,
        op_worker_close,
        op_worker_platform,
        op_worker_error_details,
        op_worker_foreign_error,
        op_worker_script_type,
        op_worker_facts,
        op_worker_request_source,
        op_worker_classic,
        op_frame_script_event,
        op_csp_script,
        op_csp_nonce,
        op_module_staging_enabled,
        op_heap_statistics,
        op_text_decoder_new,
        op_text_decode,
        op_text_decoder_drop,
        op_text_encode,
        op_random_fill,
        op_surf_url_parse,
        op_url_update,
        op_url_params_parse,
        op_url_params_serialize,
        op_raster_rgba_available,
        op_measure_text,
        op_raster_png,
        op_raster_rgba,
        op_webgl_metadata,
        op_webgl_readback,
        op_webgl_available
    ],
);

// Non-DOM browser globals, layered over the ops AFTER the native DOM binding is
// installed (`browser_env` owns document/Element/window/navigator/Event/etc.; this
// adds what a network-free test env lacks and overrides a few brand/host values).
// Window timers are queued here and selected one task at a time by the host,
// with microtask checkpoints between callbacks. Virtual mode advances deadlines;
// real-time mode leaves future timers queued. `fetch`/XHR use the tier-1 net stack.
//
// Wrapped in an IIFE so it is RE-RUNNABLE on a reused isolate: a persistent
// runtime (see `run_with_dom`) re-installs the page per call, which re-runs this;
// top-level `const`/`let` would throw "already declared" the second time, but
// inside the IIFE they're per-invocation. Globals are assigned to `globalThis`
// (idempotent) and the cookie bridge re-applies to the current `document`.
const ENV_BOOTSTRAP: &str = concat!(
    r##"((__core, __webFactory, __tsNs, __boundary) => {
"use strict";
// Core is a private embedder argument; no page global temporarily exposes ops.
const ops = __core.ops;
const __print = (message) => __core.print(message, true);
let __web;
ops.op_capture_runtime_core(__core);
if(!ops.op_shared_memory_allowed())delete globalThis.SharedArrayBuffer;
// The engine namespace (turbo-dom#222): a V8 private on the global, handed to this
// bootstrap by Rust; page script cannot reach it.
const __G = __tsNs;
__G.remoteHandleRetain = (owner, value) => ops.op_remote_handle_retain(owner, value);
__G.remoteHandleGet = (id, owner) => ops.op_remote_handle_get(id, owner);
__G.remoteHandleDispose = id => ops.op_remote_handle_dispose(id);
__G.remoteHandleCount = () => ops.op_remote_handle_count();
__G.remoteHandleCompile = (owner, source) => ops.op_remote_handle_compile(owner, source);
const __remoteHandleApply = Reflect.apply;
const __remoteHandleFunctionSource = Function.prototype.toString;
const __remoteHandleFrameStates = new WeakMap();
const __remoteHandleFrameGet = WeakMap.prototype.get, __remoteHandleFrameSet = WeakMap.prototype.set;
__G.remoteHandleFunctionSource = fn => __remoteHandleApply(__remoteHandleFunctionSource, fn, []);
__G.remoteHandleFrameState = owner => {
  let state = __remoteHandleApply(__remoteHandleFrameGet, __remoteHandleFrameStates, [owner]);
  if (!state) {
    state = {__proto__:null};
    __remoteHandleApply(__remoteHandleFrameSet, __remoteHandleFrameStates, [owner, state]);
  }
  return state;
};
// Blink's message for an interface constructor called without `new` (turbo-surf#86):
// interfaces without a constructor say "Illegal constructor", the others "Failed to
// construct 'X': Please use the 'new' operator, ...". Every constructor this bootstrap
// creates through the native factory gets it unless its site names its own message.
{
  const __makeNative = __G.makeNativeFunction;
  const __illegalConstructors = { __proto__: null,
  AbortSignal: 1, AbstractRange: 1, Attr: 1, CDATASection: 1, CSSImportRule: 1,
  CSSPseudoElement: 1, CSSRule: 1, CSSRuleList: 1, CSSStyleDeclaration: 1, CSSStyleRule: 1,
  CaretPosition: 1, CharacterData: 1, Crypto: 1, CryptoKey: 1, CustomStateSet: 1,
  DOMImplementation: 1, DOMRectList: 1, DOMStringList: 1, DOMTokenList: 1, DocumentType: 1,
  Element: 1, ElementInternals: 1, EventCounts: 1, FragmentDirective: 1, HTMLCollection: 1,
  HTMLDocument: 1, HTMLFormControlsCollection: 1, HTMLOptionsCollection: 1, HTMLUnknownElement: 1,
  History: 1, IntersectionObserverEntry: 1, MathMLElement: 1, MediaList: 1, MessagePort: 1,
  MutationRecord: 1, NamedNodeMap: 1, Navigator: 1, NavigatorUAData: 1, Node: 1, NodeList: 1, NodeRange: 1,
  Performance: 1, PerformanceEntry: 1, PerformanceMeasure: 1, PerformanceNavigationTiming: 1,
  PerformanceObserverEntryList: 1, PermissionStatus: 1, Permissions: 1, PermissionsPolicy: 1,
  ProcessingInstruction: 1, RadioNodeList: 1, ReadableByteStreamController: 1,
  ReadableStreamBYOBRequest: 1, ReadableStreamDefaultController: 1, ResizeObserverEntry: 1,
  ResizeObserverSize: 1, SVGElement: 1, SVGSVGElement: 1, Screen: 1, ScreenOrientation: 1,
  ShadowRoot: 1, Storage: 1, StyleSheet: 1, StyleSheetList: 1, SubtleCrypto: 1, TextTrack: 1,
  TextTrackCueList: 1, TransformStreamDefaultController: 1, UserActivation: 1, ValidityState: 1,
  VisualViewport: 1, Window: 1, WritableStreamDefaultController: 1, XMLDocument: 1,
  XMLHttpRequestEventTarget: 1, XMLHttpRequestUpload: 1, XPathExpression: 1, XPathResult: 1,
  };
  if (typeof __makeNative === "function")
    __G.makeNativeFunction = (delegate, name, length, constructor, classConstruct, requireNew, callMessage) =>
      __makeNative(delegate, name, length, constructor, classConstruct, requireNew,
        typeof callMessage !== "string" && constructor && (requireNew === undefined || requireNew) && typeof name === "string"
          ? __illegalConstructors[name] === 1 ? "Illegal constructor"
            : "Failed to construct '" + name + "': Please use the 'new' operator, this DOM object constructor cannot be called as a function."
          : callMessage);
}
// In-flight fetches and frame loads (turbo-surf#83): bootstrap-private, so page
// script can neither read nor forge the count the idle/settle checks rely on.
let __pendingFetchCount = 0;
const __hostEvent=globalThis.Event;
let __hostErrorEvent;
let __markDocumentInteractive;
// Interface records use a native, isolate-owned ephemeron map. Same-origin
// borrowed methods accept foreign-realm objects without exposing a brand setter.
const __stringify = JSON.stringify, __String = String;
__G.requestContextId = window => ops.op_csp_context(window);
__G.requestFrameSnapshot = () => __stringify({__proto__:null,url:location.href,id:ops.op_csp_context(globalThis)});
__G.shimAuthorizeRoute = (document, url) => ops.op_csp_request(document, url, "connect-src", "");
__G.shimBindingPending = active => ops.op_shim_binding_pending(__document, active);
__G.shimBindingScripts = (engine, guest, install) => ops.op_shim_binding_scripts(engine, guest, install);
__G.shimBindingBag = window => ops.op_shim_binding_bag(window);
__G.shimBindingNamespace = window => ops.op_shim_binding_namespace(window);
__G.shimBindingId = () => ops.op_csp_context(__document);
__G.shimBindingPromise = executor => new __intrinsicPromise(executor);
const __shimError = Error;
__G.shimBindingError = (message, name) => {
  const error = new __shimError(message);
  __intrinsicDefine(error,"name",{__proto__:null,value:name,writable:true,configurable:true});
  return error;
};
const __shimOwnKeys = Object.keys;
__G.shimCancelBindings = () => {
  const pending=__G.shimBindings?.pending;
  if (!pending) return;
  for (const id of __shimOwnKeys(pending)) {
    const call=pending[id]; delete pending[id];
    call.reject(__G.shimBindingError("Frame has been detached", "Error"));
  }
};
// Intrinsics captured at install time (turbo-surf#87): engine code on the document
// load and node insertion paths calls these, never a builtin it looks up at run time
// (a page can replace any prototype method, accessor or static, and install index
// accessors on Array.prototype / Object.prototype). Internal lists the engine grows are
// prototype-less records, so no inherited index setter runs.
const __intrinsicApply = Reflect.apply, __intrinsicDefine = Object.defineProperty,
  __intrinsicPromise = Promise,
  __intrinsicFloor = Math.floor, __intrinsicMax = Math.max, __intrinsicMin = Math.min,
  __intrinsicHasOwn = Object.hasOwn,
  __intrinsicSetAdd = Set.prototype.add, __intrinsicSetDelete = Set.prototype.delete,
  __intrinsicSetEach = Set.prototype.forEach,
  __intrinsicSetSize = Object.getOwnPropertyDescriptor(Set.prototype, "size").get,
  __intrinsicWeakGet = WeakMap.prototype.get, __intrinsicWeakSet = WeakMap.prototype.set,
  __intrinsicExec = RegExp.prototype.exec,
  __intrinsicLower = String.prototype.toLowerCase, __intrinsicTrim = String.prototype.trim,
  __intrinsicEndsWith = String.prototype.endsWith, __intrinsicRepeat = String.prototype.repeat,
  __intrinsicIndexOf = Array.prototype.indexOf;
const __regexpTest = (pattern, text) => __intrinsicApply(__intrinsicExec, pattern, [text]) !== null;
const __lower = text => __intrinsicApply(__intrinsicLower, text, []);
const __trim = text => __intrinsicApply(__intrinsicTrim, text, []);
const __setSize = set => __intrinsicApply(__intrinsicSetSize, set, []);
// A prototype-less list: `length` plus own indices.
const __list = () => ({__proto__: null, length: 0});
const __listPush = (list, value) => { list[list.length] = value; list.length++; };
const __listIncludes = (list, value) => {
  for (let index = 0; index < list.length; index++) if (list[index] === value) return true;
  return false;
};
// Promise.prototype.finally without its `then` and @@species lookups: `await` on a
// native promise reacts to it directly.
const __promiseFinally = async (promise, callback) => {
  let value;
  try { value = await promise; } catch (error) { callback(); throw error; }
  callback();
  return value;
};
// Promise.all over an array-like of native promises (or plain values), resolving to an
// array, without the iterator, `Promise.resolve`, `then` or @@species lookups
// Promise.all makes; it rejects with the first rejection.
const __framePromiseAll = list => new __intrinsicPromise((resolve, reject) => {
  const length = list.length, values = [];
  let remaining = length;
  if (!remaining) { resolve(values); return; }
  const settle = async (item, index) => {
    try {
      const value = await item;
      __intrinsicDefine(values, index, {__proto__: null, value, writable: true, enumerable: true, configurable: true});
      if (--remaining === 0) resolve(values);
    } catch (error) { reject(error); }
  };
  for (let index = 0; index < length; index++) settle(list[index], index);
});
const __recordOwn = Object.hasOwn, __recordCreate = Object.create, __recordDefine = Object.defineProperty;
const __interfaceMap = brand => ({
  has(receiver) { return this.get(receiver) !== undefined; },
  get(receiver) {
    if (receiver===null || (typeof receiver!=='object'&&typeof receiver!=='function')) return undefined;
    const record=ops.op_interface_record_get(receiver);
    return record && __recordOwn(record,'runtime') ? record.runtime[brand] : undefined;
  },
  set(receiver,value) {
    let record=ops.op_interface_record_get(receiver);
    if (!record) {record=__recordCreate(null);record.kind='runtime';if(!ops.op_interface_record_set(receiver,record))throw new TypeError('Interface state unavailable');}
    if (!__recordOwn(record,'runtime')) __recordDefine(record,'runtime',{__proto__:null,value:__recordCreate(null)});
    record.runtime[brand]=value;return this;
  },
});
globalThis.self = globalThis;
// DOMException carries branded Web-IDL accessors, including the names/codes used
// by origin checks and clone failures. The upstream interface shell has no state.
const __domExceptionState = __interfaceMap("DOMException");
const __domExceptionCodes = {IndexSizeError:1, HierarchyRequestError:3, WrongDocumentError:4,
  InvalidCharacterError:5, NoModificationAllowedError:7, NotFoundError:8, NotSupportedError:9,
  InUseAttributeError:10, InvalidStateError:11, SyntaxError:12, InvalidModificationError:13,
  NamespaceError:14, InvalidAccessError:15, TypeMismatchError:17, SecurityError:18,
  NetworkError:19, AbortError:20, URLMismatchError:21, QuotaExceededError:22,
  TimeoutError:23, InvalidNodeTypeError:24, DataCloneError:25};
const __exceptionStringConstructor = String, __exceptionTypeError = TypeError;
const __exceptionState = (exception) => {
  const state = __domExceptionState.get(exception);
  if (!state) throw new __exceptionTypeError("Illegal invocation");
  return state;
};
const __exceptionString = value => {
  if (typeof value === "symbol") throw new __exceptionTypeError("Cannot convert a Symbol to a string");
  return __exceptionStringConstructor(value);
};
globalThis.DOMException = class DOMException {
  constructor(message = "", name = "Error") {
    const text = __exceptionString(message), kind = __exceptionString(name);
    __domExceptionState.set(this, {message: text, name: kind});
  }
  get name() { return __exceptionState(this).name; }
  get message() { return __exceptionState(this).message; }
  get code() { return __domExceptionCodes[__exceptionState(this).name] || 0; }
};
Object.setPrototypeOf(DOMException.prototype, Error.prototype);
for (const name of ["name", "message", "code"]) {
  const descriptor = Object.getOwnPropertyDescriptor(DOMException.prototype, name);
  Object.defineProperty(DOMException.prototype, name, {...descriptor, enumerable: true});
}
Object.defineProperty(DOMException.prototype, Symbol.toStringTag, {value: "DOMException", configurable: true});
ops.op_register_dom_exception(DOMException);
for (const [name, code] of Object.entries({INDEX_SIZE_ERR:1, DOMSTRING_SIZE_ERR:2,
  HIERARCHY_REQUEST_ERR:3, WRONG_DOCUMENT_ERR:4, INVALID_CHARACTER_ERR:5, NO_DATA_ALLOWED_ERR:6,
  NO_MODIFICATION_ALLOWED_ERR:7, NOT_FOUND_ERR:8, NOT_SUPPORTED_ERR:9, INUSE_ATTRIBUTE_ERR:10,
  INVALID_STATE_ERR:11, SYNTAX_ERR:12, INVALID_MODIFICATION_ERR:13, NAMESPACE_ERR:14,
  INVALID_ACCESS_ERR:15, VALIDATION_ERR:16, TYPE_MISMATCH_ERR:17, SECURITY_ERR:18,
  NETWORK_ERR:19, ABORT_ERR:20, URL_MISMATCH_ERR:21, QUOTA_EXCEEDED_ERR:22, TIMEOUT_ERR:23,
  INVALID_NODE_TYPE_ERR:24, DATA_CLONE_ERR:25})) {
  // Configurable until the binding's key-order step moves and freezes them.
  for (const object of [DOMException, DOMException.prototype]) Object.defineProperty(object, name, {value: code, enumerable: true, configurable: true});
}

// Deno's error builders live for the whole isolate. Register them in the main
// realm before frame bootstrap can install crypto, so an initial iframe never
// becomes a permanent constructor/context root in the shared native core.
if (!__G.isFrame && !__G.isAuxiliary) {
  const NativeDOMException = globalThis.DOMException;
  for (const name of [
    "DataCloneError",
    "DataError",
    "InvalidAccessError",
    "NotSupportedError",
    "OperationError",
    "SecurityError",
    "SyntaxError",
    "QuotaExceededError",
    "TypeMismatchError",
  ]) {
    const nativeName = "DOMException" + name;
    if (__core.buildCustomError(nativeName, "") === undefined)
      __core.registerErrorBuilder(nativeName, (message) => new NativeDOMException(message, name));
  }
}

// Present a real Chrome (macOS) navigator so page JS that profiles the browser
// (consistency-only anti-bot gates, feature detection) sees Chrome, not the old
// `turbo-surf`/`turbo-test` tell. Kept in sync with the tier-1 HTTP UA in
// turbo-surf-core (fingerprint::default_profile): same Chrome major + macOS, so navigator
// and the request headers agree (a UA/platform mismatch is itself a bot signal).
// This is no-Chromium env emulation — it satisfies passive/consistency probes,
// not active canvas/WebGL/audio draw-and-hash or PoW challenges.
// `onLine: true` matters: auth SDKs (PropelAuth) only auto-refresh the session from the
// cookie when the browser reports online — an undefined/falsy onLine made a cold load of
// an authed page skip the refresh and render nothing.
// Runtime fingerprint overrides (JSON object from op_fingerprint). Every navigator
// field below has a current configured Chrome release default and is overridable by the matching key —
// settable per process via `set_fingerprint` (MCP `set_fingerprint` tool).
const __fp = (() => { try { return JSON.parse(ops.op_fingerprint()); } catch (e) { return {}; } })();
const __pick = (k, d) => (__fp[k] !== undefined ? __fp[k] : d);
// Locale is a per-context default; leave ICU's process-global locale untouched.
// Proxies retain the real Intl constructors, native formatting and receiver brands.
if (__fp.locale) {
  const locale = Intl.getCanonicalLocales(__fp.locale)[0];
  const defaultArgs = (args, index = 0) => { if (args[index] === undefined) args[index] = locale; return args; };
  for (const name of ["Collator", "DateTimeFormat", "DisplayNames", "ListFormat", "NumberFormat", "PluralRules", "RelativeTimeFormat", "Segmenter"]) {
    const target = Intl[name];
    if (typeof target !== "function") continue;
    Intl[name] = new Proxy(target, {
      apply(target, receiver, args) { return Reflect.apply(target, receiver, defaultArgs(args)); },
      construct(target, args, constructor) { return Reflect.construct(target, defaultArgs(args), constructor); },
    });
  }
  for (const [prototype, names, index] of [[Date.prototype,["toLocaleString","toLocaleDateString","toLocaleTimeString"],0],[Number.prototype,["toLocaleString"],0],[BigInt.prototype,["toLocaleString"],0],[String.prototype,["localeCompare"],1]]) {
    for (const name of names) {
      const target = prototype[name];
      prototype[name] = new Proxy(target, { apply(target, receiver, args) { return Reflect.apply(target, receiver, defaultArgs(args,index)); } });
    }
  }
}

const __ua = __pick("userAgent",
  (ops.op_user_agent && ops.op_user_agent()) || __fp.defaultUserAgent || "");
// Derive the major from the ACTUAL UA string so navigator.userAgentData.brands always
// agree with navigator.userAgent (a UA-string `Chrome/153` with `brands` v154 is a hard
// tell). An explicit chromeMajor override still wins; else parse `Chrome/<major>` from
// __ua, falling back to the registry default major from op_fingerprint.
const __major = String(__pick("chromeMajor", ((__ua.match(/Chrome\/(\d+)/) || [])[1]) || __fp.defaultMajor));
// Full build for high-entropy UA-CH (fullVersionList / uaFullVersion) — real Chrome
// reports the FULL version here (e.g. 154.0.8037.98), NOT the reduced <major>.0.0.0
// the UA string carries. op_fingerprint always supplies the registry default release's
// full version (the fallback is unreachable); a caller rotating to a non-default major should pass fullVersion too (the
// session pushes it from the wire profile so both layers stay coherent).
const __fullVersion = String(__pick("fullVersion", `${__major}.0.0.0`));
const __brands=JSON.parse(ops.op_browser_brands(Number(__major), __major, false));
const __fullBrands=JSON.parse(ops.op_browser_brands(Number(__major), __fullVersion, true));
// Chrome ships exactly these five PDF-viewer plugins, all aliased to the internal
// viewer; `navigator.plugins.length === 0` is a classic headless giveaway.
const __plugin = (name) => ({ name, filename: "internal-pdf-viewer", description: "Portable Document Format", length: 1 });
const __plugins = ["PDF Viewer", "Chrome PDF Viewer", "Chromium PDF Viewer", "Microsoft Edge PDF Viewer", "WebKit built-in PDF"].map(__plugin);
// Chrome's two PDF MIME types, both bound to the internal viewer. `navigator.mimeTypes`
// empty while `plugins` is populated is an INCOHERENCE tell (real Chrome: plugins imply
// their mimeTypes) — google's homepage reads mimeTypes.length. enabledPlugin cross-links
// back to a plugin, as in a real MimeType.
const __mimeTypes = [
  { type: "application/pdf", suffixes: "pdf", description: "Portable Document Format", enabledPlugin: __plugins[0] },
  { type: "text/pdf", suffixes: "pdf", description: "Portable Document Format", enabledPlugin: __plugins[0] },
];
const __langs = __pick("languages", ["en-US", "en"]);
const __platform = __pick("platform", "MacIntel");
const __uaPlatform = __pick("uaPlatform", "macOS");
// Mac wide-gamut/HDR displays report 30-bit color; other platforms 24. Param-driven with a
// platform-aware default so a caller can override, and a Windows/Linux profile stays honest.
const __isMac = __uaPlatform === "macOS" || /mac/i.test(String(__platform));
const __colorDepth = __pick("colorDepth", __isMac ? 30 : 24);
const __pixelDepth = __pick("pixelDepth", __colorDepth);
// The navigator's data + method IMPLEMENTATIONS. Assembled here, then hung off a real
// `Navigator.prototype` (below) so `navigator` is a prototype-backed instance with ZERO own
// properties — exactly like Chrome (a plain object literal had 26 own props + a 15-member proto,
// vs Chrome's 0 own + 84-member Navigator.prototype: a structural tell).
const __navData = {
  userAgent: __ua,
  appVersion: __ua.replace(/^Mozilla\//, ""),
  appName: "Netscape", appCodeName: "Mozilla", product: "Gecko", productSub: "20030107",
  platform: __platform, vendor: __pick("vendor", "Google Inc."), vendorSub: "",
  language: __langs[0] || "en-US", languages: __langs, onLine: true,
  // Automation tell: real Chrome exposes this as `false`, never `true`/undefined.
  webdriver: false,
  hardwareConcurrency: __pick("hardwareConcurrency", 8),
  deviceMemory: __pick("deviceMemory", ops.op_browser_device_memory(Number(__major))),
  maxTouchPoints: __pick("maxTouchPoints", 0),
  cookieEnabled: true, doNotTrack: null,
  // Fire-and-forget telemetry beacon: real Chrome exposes it, and its absence is a
  // headless tell (google's homepage reads `navigator.sendBeacon` before hydrating).
  // Anti-bot collectors (Botguard/reCAPTCHA-class) and analytics POST their COLLECTED
  // TOKEN back over sendBeacon — so a no-op that merely returns `true` fingerprints
  // fine yet never completes the exchange (the token is dropped on the floor). Actually
  // send it: a fire-and-forget POST over the tier-1 net stack (`globalThis.fetch` →
  // `op_fetch`), which shares the page cookie jar and is counted in `__pendingFetchCount`
  // so the hydration drain waits for it to land before serializing. Returns `true`
  // synchronously, per the spec (the boolean reports whether the UA QUEUED the transfer,
  // not whether it succeeded). `globalThis.fetch`/Blob/etc. are defined later in this
  // bootstrap, but this runs only at call time, by when they exist.
  sendBeacon: (url, data = undefined) => {
    try {
      if (url == null || url === "") return false;
      // Normalize the payload + its implicit content-type the way the spec's
      // `extractBody` does for the common beacon body types.
      let body = null;
      let contentType = "";
      if (data != null) {
        const B = globalThis.Blob, USP = globalThis.URLSearchParams, FD = globalThis.FormData;
        if (typeof data === "string") { body = data; contentType = "text/plain;charset=UTF-8"; }
        else if (B && data instanceof B) { body = data._s != null ? String(data._s) : ""; contentType = data.type || ""; }
        else if (USP && data instanceof USP) { body = data.toString(); contentType = "application/x-www-form-urlencoded;charset=UTF-8"; }
        else if (FD && data instanceof FD) {
          // No multipart encoder headless; serialize the fields url-encoded (Blob/File
          // parts become their string content) — enough for a token round-trip.
          const p = new USP();
          data.forEach((v, k) => p.append(k, typeof v === "string" ? v : (v && v._s != null ? String(v._s) : "")));
          body = p.toString(); contentType = "application/x-www-form-urlencoded;charset=UTF-8";
        }
        else if (data instanceof ArrayBuffer || (data && data.buffer instanceof ArrayBuffer)) {
          try { body = new globalThis.TextDecoder().decode(data instanceof ArrayBuffer ? new Uint8Array(data) : data); }
          catch (_e) { body = ""; }
        }
        else { try { body = String(data); } catch (_e) { body = ""; } }
      }
      const headers = contentType ? { "content-type": contentType } : {};
      // Direct (not deferred) call so `fetch` bumps `__pendingFetchCount` synchronously and
      // the drain can't quiesce before the beacon completes. `keepalive` mirrors the real
      // beacon flag (informational here).
      try { globalThis.fetch(String(url), { method: "POST", body, headers, keepalive: true, mode: "no-cors", credentials: "include", __beacon: true }); } catch (_e) {}
      return true;
    } catch (_e) { return true; }
  },
  plugins: __plugins, mimeTypes: __mimeTypes,
  // Real Chrome exposes navigator.pdfViewerEnabled === true (it ships the internal PDF
  // viewer); its absence is a headless tell google's homepage reads.
  pdfViewerEnabled: __pick("pdfViewerEnabled", true),
  // NetworkInformation — real Chrome exposes it; anti-bot scripts (found via the
  // `probe` example on a real Akamai sensor) read it, and its absence is a tell.
  connection: __pick("connection", { effectiveType: "4g", rtt: 50, downlink: 10, saveData: false }),
  // UA-Client-Hints high-entropy surface, consistent with the UA above.
  // A real NavigatorUAData instance (turbo-surf#164): zero own properties, brand-checked
  // prototype getters and native getHighEntropyValues/toJSON, as in Chrome 156. A
  // `userAgentData` fingerprint override supplies the backing values.
  userAgentData: (() => {
    const data = __pick("userAgentData", {
    // Rust owns the same major-seeded GREASE generation used by HTTP headers.
      brands: __brands,
      mobile: false,
      platform: __uaPlatform,
      getHighEntropyValues: async (hints) => {
        const values = {
        architecture: __pick("architecture", "arm"), bitness: "64", model: "", wow64: false,
        platform: __uaPlatform, platformVersion: __pick("platformVersion", "15.0.0"), uaFullVersion: __fullVersion,
        mobile: false,
        brands: __brands,
        fullVersionList: __fullBrands,
        formFactors: ["Desktop"],
        };
        const result = {brands:values.brands, mobile:values.mobile, platform:values.platform};
        for (const key of hints) if (Object.prototype.hasOwnProperty.call(values, key)) result[key] = values[key];
        return result;
      },
    });
    const slots = new WeakMap();
    function NavigatorUAData() { throw new TypeError("Failed to construct 'NavigatorUAData': Illegal constructor"); }
    const proto = NavigatorUAData.prototype;
    const slot = (self) => { if (!slots.has(self)) throw new TypeError("Illegal invocation"); return slots.get(self); };
    for (const name of ["brands", "mobile", "platform"]) {
      const get = Object.getOwnPropertyDescriptor({get [name]() { return slot(this)[name]; }}, name).get;
      Object.defineProperty(proto, name, { get, enumerable: true, configurable: true });
    }
    const ops2 = {
      getHighEntropyValues(hints) {
        try { return Reflect.apply(slot(this).getHighEntropyValues, data, [hints]); }
        catch (e) { return Promise.reject(e); }
      },
      toJSON() { const d = slot(this); return { brands: d.brands, mobile: d.mobile, platform: d.platform }; },
    };
    for (const name of ["getHighEntropyValues", "toJSON"])
      Object.defineProperty(proto, name, { value: ops2[name], writable: true, enumerable: true, configurable: true });
    delete proto.constructor;
    Object.defineProperty(proto, "constructor", { value: NavigatorUAData, writable: true, configurable: true });
    Object.defineProperty(proto, Symbol.toStringTag, { value: "NavigatorUAData", configurable: true });
    globalThis.NavigatorUAData = NavigatorUAData;
    const instance = Object.create(proto);
    slots.set(instance, data);
    return instance;
  })(),
  // In-memory clipboard: an app that writeText()s a value (e.g. a copy-link button)
  // and reads it back round-trips, with no OS clipboard.
  clipboard: (() => {
    let v = "";
    const ErrorType = globalThis.DOMException;
    const check = name => {if (!ops.op_permissions_policy(__document,name,"",2)) throw new ErrorType("Clipboard access is disabled by Permissions Policy","NotAllowedError");};
    return {writeText:async t => {check("clipboard-write");v=String(t == null ? "" : t);},readText:async () => {check("clipboard-read");return v;}};
  })(),
  // Descriptor conversion rejects through the returned Promise, including
  // getters and enum failures, as measured in the normal Chrome control.
  permissions: (() => {
    const defaults = { __proto__:null, geolocation:"prompt", notifications:"prompt", push:"prompt",
      "persistent-storage":"prompt", "background-sync":"granted", midi:"prompt",
      camera:"prompt", microphone:"prompt", "clipboard-read":"prompt", "clipboard-write":"granted",
      accelerometer:"granted", gyroscope:"granted", magnetometer:"granted", "background-fetch":"granted",
      "captured-surface-control":"prompt", "display-capture":"prompt", "idle-detection":"prompt",
      "local-fonts":"prompt", "payment-handler":"granted", "periodic-background-sync":"denied",
      "screen-wake-lock":"granted", "storage-access":"granted", "window-management":"prompt",
      "keyboard-lock":"granted", "pointer-lock":"granted", "local-network-access":"prompt", "loopback-network":"prompt" };
    const subtypes = {__proto__:null,push:true,midi:true,camera:true,"clipboard-read":true,"clipboard-write":true};
    const has = Object.prototype.hasOwnProperty, apply=Reflect.apply, string=String,
      ErrorType=TypeError, Exception=DOMException;
    return {
      query: async (descriptor) => {
        if (descriptor === null || descriptor === undefined ||
          (typeof descriptor !== "object" && typeof descriptor !== "function"))
          throw new ErrorType("Permission descriptor must be a dictionary");
        const rawName=descriptor.name;
        if(rawName===undefined || typeof rawName==="symbol")throw new ErrorType("Permission name is required");
        const name=string(rawName);
        if(!apply(has,defaults,[name]))throw new ErrorType("Invalid PermissionName");
        if(apply(has,subtypes,[name])) {
          const repeated=descriptor.name;
          if(repeated===undefined || typeof repeated==="symbol" || !apply(has,defaults,[string(repeated)]))
            throw new ErrorType("Invalid PermissionName");
        }
        if(name==="push" && !descriptor.userVisibleOnly)throw new Exception("Push requires userVisibleOnly", "NotSupportedError");
        // Reading subtype members runs the original dictionary conversion even
        // where this native engine supplies only the measured permission state.
        if(name==="midi")void !!descriptor.sysex;
        if(name==="camera")void !!descriptor.panTiltZoom;
        if(name==="clipboard-read" || name==="clipboard-write") {
          void !!descriptor.allowWithoutGesture; void !!descriptor.allowWithoutSanitization;
        }
        return __createPermissionStatus(name,defaults[name]);
      },
    };
  })(),
};
// Build a real `Navigator` interface: `window.Navigator` + a prototype holding every member
// Chrome exposes (getters for data props, functions for methods), then a zero-own-property
// instance. Members we implement use __navData; the rest get plausible stubs so presence/`in`/
// typeof checks + the member count match Chrome. Getters/methods are arrows (no own `prototype`)
// and get native-masked in the toString IIFE. The name list tracks branded Chrome 158
// (158.0.8127.107, macOS ARM64): 71 members + `constructor` = 72 own prototype names. Chrome 158
// dropped the 13 ad-auction / Protected-Audience Navigator members present through Chrome 156
// (adAuctionComponents, canLoadAdAuctionFencedFrame, clearOriginJoinedAdInterestGroups,
// createAuctionNonce, deprecatedReplaceInURN, deprecatedRunAdAuctionEnforcesKAnonymity,
// deprecatedURNToURL, getInterestGroupAdAuctionData, joinAdInterestGroup, leaveAdInterestGroup,
// protectedAudience, runAdAuction, updateAdInterestGroups) and added `install` (the Web Install
// API; honestly rejected here — see FN_IMPL — since surf has no embedder install service,
// turbo-surf#556). The ProtectedAudience *interface* constructor stays on the global.
(() => {
  const GET = ("appCodeName appName appVersion bluetooth clipboard connection cookieEnabled cpuPerformance " +
    "credentials deviceMemory devicePosture doNotTrack geolocation gpu " +
    "hardwareConcurrency hid ink keyboard language languages locks login managed maxTouchPoints mediaCapabilities " +
    "mediaDevices mediaSession mimeTypes onLine pdfViewerEnabled permissions platform plugins presentation product " +
    "productSub scheduling serial serviceWorker storage storageBuckets usb userActivation " +
    "userAgent userAgentData vendor vendorSub virtualKeyboard wakeLock webdriver webkitPersistentStorage " +
    "webkitTemporaryStorage windowControlsOverlay xr").split(/\s+/);
  const FN = ("canShare clearAppBadge getBattery getGamepads getInstalledRelatedApps " +
    "getUserMedia install javaEnabled registerProtocolHandler requestMIDIAccess " +
    "requestMediaKeySystemAccess sendBeacon setAppBadge share " +
    "unregisterProtocolHandler vibrate webkitGetUserMedia").split(/\s+/);
  // Plausible stubs for members we don't back with real data (presence/shape checks pass).
  const P = () => Promise.resolve();
  const REJ = () => Promise.reject(new DOMException("Not supported", "NotSupportedError"));
  const GET_STUB = {
    geolocation: { getCurrentPosition() {}, watchPosition() { return 0; }, clearWatch() {} },
    mediaDevices: { enumerateDevices: () => Promise.resolve([]), getUserMedia: REJ, getSupportedConstraints: () => ({}), addEventListener() {}, removeEventListener() {} },
    serviceWorker: { register: REJ, getRegistration: () => Promise.resolve(undefined), getRegistrations: () => Promise.resolve([]), ready: new Promise(() => {}), controller: null, addEventListener() {}, removeEventListener() {} },
    storage: { estimate: () => Promise.resolve({ quota: 0, usage: 0 }), persisted: () => Promise.resolve(false), persist: () => Promise.resolve(false) },
    credentials: { get: () => Promise.resolve(null), create: () => Promise.resolve(null), store: P, preventSilentAccess: P },
    wakeLock: { request: REJ },
    keyboard: { getLayoutMap: () => Promise.resolve(new Map()), lock: P, unlock() {} },
    mediaCapabilities: { decodingInfo: () => Promise.resolve({ supported: true, smooth: true, powerEfficient: true }), encodingInfo: () => Promise.resolve({ supported: true, smooth: true, powerEfficient: true }) },
    mediaSession: { metadata: null, playbackState: "none", setActionHandler() {}, setPositionState() {} },
    // React's scheduler probes navigator.scheduling.isInputPending — must be an object with the fn.
    scheduling: { isInputPending: () => false },
    presentation: { defaultRequest: null, receiver: null },
    webkitTemporaryStorage: { queryUsageAndQuota() {}, requestQuota() {} },
    webkitPersistentStorage: { queryUsageAndQuota() {}, requestQuota() {} },
  };
  const navProto = {};
  const def = (name, desc) => { try { Object.defineProperty(navProto, name, desc); } catch (e) {} };
  for (const name of GET) {
    const has = Object.prototype.hasOwnProperty.call(__navData, name);
    // Default an unlisted interface getter to a fresh {} (not null): real Chrome returns an object
    // for these, and `navigator.X.foo` must read `undefined` rather than throw on null. A fresh
    // object per property (not one shared ref) so `navigator.a !== navigator.b`.
    const val = has ? __navData[name] : (Object.prototype.hasOwnProperty.call(GET_STUB, name) ? GET_STUB[name] : {});
    const getter = Object.getOwnPropertyDescriptor({get [name]() {
      if (this !== navigator) throw new TypeError("Illegal invocation");
      if (name === "onLine") return ops.op_network_online();
      return val;
    }}, name).get;
    def(name, { get: getter, enumerable: true, configurable: true });
  }
  const FN_IMPL = {
    javaEnabled: () => false,
    vibrate: () => true,
    canShare: () => false,
    share: REJ,
    getBattery: () => Promise.resolve({ charging: true, chargingTime: 0, dischargingTime: Infinity, level: 1, addEventListener() {}, removeEventListener() {} }),
    getGamepads: () => [null, null, null, null],
    getInstalledRelatedApps: () => Promise.resolve([]),
    requestMIDIAccess: REJ,
    requestMediaKeySystemAccess: REJ,
    // navigator.install (Web Install API, Chrome 158 install surface, turbo-surf#556): the DOM/
    // event portion ships in turbo-dom's browser-env, but the install itself is an embedder host
    // service surf has none of — so it is honestly unsupported, rejecting rather than faking a
    // resolved install. The <install> element's own validation state (HTMLInstallElement) is
    // likewise never valid in the producer binding.
    install: () => Promise.reject(new DOMException("Web Install is not supported", "NotSupportedError")),
    getUserMedia: (_c, _ok, err) => { try { if (err) err(new DOMException("Permission denied", "NotAllowedError")); } catch (e) {} },
    webkitGetUserMedia: (_c, _ok, err) => { try { if (err) err(new DOMException("Permission denied", "NotAllowedError")); } catch (e) {} },
    setAppBadge: P, clearAppBadge: P,
    registerProtocolHandler: () => {}, unregisterProtocolHandler: () => {},
  };
  const FN_LENGTH = { getUserMedia: 3, registerProtocolHandler: 2, requestMediaKeySystemAccess: 2,
    sendBeacon: 1, unregisterProtocolHandler: 2, vibrate: 1, webkitGetUserMedia: 3 };
  for (const name of FN) {
    const impl = Object.prototype.hasOwnProperty.call(__navData, name) && typeof __navData[name] === "function"
      ? __navData[name]
      : (FN_IMPL[name] || (() => undefined));
    // One distinct function per operation (shared stubs would report each other's names) with
    // Chrome 156's arity and receiver check.
    const operation = ({[name](...args) {
      if (this !== navigator) throw new TypeError("Illegal invocation");
      return Reflect.apply(impl, this, args);
    }})[name];
    Object.defineProperty(operation, "length", { value: FN_LENGTH[name] || 0, configurable: true });
    def(name, { value: operation, writable: true, enumerable: true, configurable: true });
  }
  function Navigator() { throw new TypeError("Illegal constructor"); }
  Navigator.prototype = navProto;
  def("constructor", { value: Navigator, writable: true, configurable: true });
  Object.defineProperty(navProto, Symbol.toStringTag, { value: "Navigator", configurable: true });
  globalThis.Navigator = Navigator;
  const navigator = Object.create(navProto); // zero own properties, like Chrome
  globalThis.navigator = navigator;
})();
// `screen` — overridable as a unit; defaults to a common 1080p desktop.
{
  const __scr = __pick("screen", { width: 1920, height: 1080 });
  const __w = __scr.width || 1920, __h = __scr.height || 1080;
  // availWidth/Height default to the screen minus OS chrome (macOS menubar ≈ 25px tall, no
  // side reservation); each is independently overridable via the `screen` object or __pick.
  const __availW = __pick("availWidth", __scr.availWidth || __w);
  const __availH = __pick("availHeight", __scr.availHeight || (__h - (__isMac ? 25 : 0)));
  globalThis.screen = {
    width: __w, height: __h, availWidth: __availW, availHeight: __availH,
    // Real Chrome exposes availLeft/availTop (0 on a primary, top-left display); their
    // absence (undefined) is a headless tell.
    availLeft: __pick("availLeft", 0), availTop: __pick("availTop", 0),
    colorDepth: __colorDepth, pixelDepth: __pixelDepth,
    // ScreenOrientation is an EventTarget — apps listen for orientation changes;
    // a missing `addEventListener` throws and can trip a component during hydration.
    orientation: {
      type: "landscape-primary", angle: 0,
      addEventListener() {}, removeEventListener() {}, dispatchEvent() { return false; },
      onchange: null,
    },
  };
  globalThis.devicePixelRatio = __pick("devicePixelRatio", 2);
}
// document.fonts / FontFace: font_loading.js (turbo-surf#130).
// `window.chrome` presence (with loadTimes/csi/app, but no extension `runtime`) is
// what a plain Chrome page exposes; its absence flags a non-Chrome/headless client.
// Key insertion order matches real Chrome (`Object.keys(chrome)` = loadTimes, csi, app)
// — a reordered set is a checkable tell.
globalThis.chrome = globalThis.chrome || {
  loadTimes: function () { return {}; },
  csi: function () { return {}; },
  app: { isInstalled: false },
};
if (!globalThis.location) globalThis.location = { href: "about:blank", protocol: "about:", host: "", pathname: "blank" };
// Storage areas live in the host and are keyed by the actual Window's origin.
// Private IDs remain attached to retained Storage objects across navigation.
const __storageApply=Reflect.apply,__storageCharCode=String.prototype.charCodeAt,__storageGetters=__recordCreate(null);
const __storageWindows = new WeakMap(),__storageWindowGet=WeakMap.prototype.get.bind(__storageWindows),__storageWindowSet=WeakMap.prototype.set.bind(__storageWindows),__storageNumber=Number;
const __storageMap = receiver => {
 const id=ops.op_storage_id(receiver);
 if(!id)throw new __exceptionTypeError('Illegal invocation');
 return id;
};
const __storageString = value => {if(typeof value==='symbol')throw new __exceptionTypeError('Cannot convert a Symbol to a string');return __String(value);};
const __storageException=DOMException;
const __storageNativeCall=(id,receiver,command,key='',value='')=>{
 const result=ops.op_storage_call(id,receiver,command,key,value);
 if(result===-1)throw new __storageException('Storage quota exceeded','QuotaExceededError');
 return result;
};
const __storageCall = (receiver, command, key='', value='') => __storageNativeCall(__storageMap(receiver),receiver,command,key,value);
function Storage() {throw new __exceptionTypeError('Illegal constructor');}
const __storageMethods = {
 getItem(key){if(!arguments.length)throw new __exceptionTypeError('A key is required');return __storageCall(this,'get',__storageString(key));},
 setItem(key,value){if(arguments.length<2)throw new __exceptionTypeError('A key and value are required');__storageCall(this,'set',__storageString(key),__storageString(value));},
 removeItem(key){if(!arguments.length)throw new __exceptionTypeError('A key is required');__storageCall(this,'delete',__storageString(key));},
 clear(){__storageCall(this,'clear');},
 key(index){if(!arguments.length)throw new __exceptionTypeError('An index is required');return __storageCall(this,'keys')[__storageNumber(index)>>>0]??null;},
 get length(){return __storageCall(this,'keys').length;},
};
delete Storage.prototype.constructor;
for(const name of ['length','clear','getItem','key','removeItem','setItem']) {
 const descriptor=Object.getOwnPropertyDescriptor(__storageMethods,name);
 if(descriptor.get)descriptor.get=__G.makeNativeFunction(descriptor.get,'get '+name,0);
 if(descriptor.value)descriptor.value=__G.makeNativeFunction(descriptor.value,name,descriptor.value.length);
 Object.defineProperty(Storage.prototype,name,descriptor);
}
const __StorageImplementation=Storage;
Storage=__G.makeNativeFunction(__StorageImplementation,'Storage',0,true,true);
Storage.prototype=__StorageImplementation.prototype;
Object.defineProperty(Storage.prototype,'constructor',{value:Storage,writable:true,configurable:true});
Object.defineProperty(Storage,'prototype',{writable:false});
Object.defineProperty(Storage.prototype,Symbol.toStringTag,{value:'Storage',configurable:true});
globalThis.Storage=Storage;
const __mkStorage = id => {
 const call=(command,key='',value='')=>__storageNativeCall(id,storage,command,key,value);
 const storage=__G.makeNamedObject(Storage.prototype,function(command,key,value){
  if(command==='get')return call('get',key)??undefined;
  if(command==='has')return call('get',key)!==null;
  if(command==='keys')return call('keys');
  if(command==='descriptor'){const value=call('get',key);return value===null?undefined:{value,writable:true,enumerable:true,configurable:true};}
  if(command==='set'){call('set',key,__storageString(value));return true;}
  if(command==='delete'){call('delete',key);return true;}
  if(command==='define'){if('get'in value||'set'in value)throw new __exceptionTypeError('Storage cannot define an accessor');call('set',key,__storageString(value.value));return true;}
  throw new __exceptionTypeError('Unknown Storage property operation');
 });
 ops.op_storage_bind(storage,id);return storage;
};
ops.op_storage_factory((id,session)=>{
 let areas=__storageWindowGet(globalThis);if(!areas){areas=__recordCreate(null);__storageWindowSet(globalThis,areas);}
 const name=session?'sessionStorage':'localStorage';
 if(areas[name]?.id!==id)areas[name]={id,value:__mkStorage(id)};return areas[name].value;
});
for(const [name,session]of [['localStorage',false],['sessionStorage',true]]){
 const getter=Object.getOwnPropertyDescriptor({get [name](){
  if(ops.op_window_opaque(this))throw new DOMException('Storage is unavailable to an opaque origin','SecurityError');
  const id=ops.op_storage_area(this,session,false);
  return ops.op_storage_object(this,id,session);
 }},name).get;
 __storageGetters[name]=getter;
 Object.defineProperty(globalThis,name,{get:__G.makeNativeFunction(getter,'get '+name,0),enumerable:true,configurable:true});
}

const __storageEventRecords=__interfaceMap('StorageEvent');
const __storageEventState=event=>{const state=__storageEventRecords.get(event);if(!state)throw new __exceptionTypeError('Illegal invocation');return state;};
const __storageEventInit=__hostEvent.prototype.initEvent;
const __storageEventPhase=Object.getOwnPropertyDescriptor(__hostEvent.prototype,'eventPhase').get;
const __storageUSV=value=>{const text=__storageString(value);let result='';for(let index=0;index<text.length;index++){const unit=__storageApply(__storageCharCode,text,[index]);if(unit>=0xd800&&unit<=0xdbff){const next=__storageApply(__storageCharCode,text,[index+1]);if(next>=0xdc00&&next<=0xdfff){result+=text[index]+text[++index];}else result+='\ufffd';}else result+=unit>=0xdc00&&unit<=0xdfff?'\ufffd':text[index];}return result;};
const __storageEventValues=(key,oldValue,newValue,url,storageArea)=>{
 key=key==null?null:__storageString(key);oldValue=oldValue==null?null:__storageString(oldValue);newValue=newValue==null?null:__storageString(newValue);url=__storageUSV(url);
 if(storageArea!=null)__storageMap(storageArea);
 return {key,oldValue,newValue,url,storageArea:storageArea??null};
};
class StorageEvent extends __hostEvent {
 constructor(type,init=undefined){
  if(!arguments.length)throw new __exceptionTypeError('StorageEvent requires a type');
  type=__storageString(type);
  if(init!=null&&typeof init!=='object'&&typeof init!=='function')throw new __exceptionTypeError('Event options must be a dictionary');
  init=init??{__proto__:null};
  const bubbles=!!init.bubbles,cancelable=!!init.cancelable,composed=!!init.composed;
  let key=init.key;key=key==null?null:__storageString(key);
  let newValue=init.newValue;newValue=newValue==null?null:__storageString(newValue);
  let oldValue=init.oldValue;oldValue=oldValue==null?null:__storageString(oldValue);
  let storageArea=init.storageArea;storageArea=storageArea??null;if(storageArea!==null)__storageMap(storageArea);
  let url=init.url;url=url===undefined?'':__storageUSV(url);
  super(type,{__proto__:null,bubbles,cancelable,composed});
  __storageEventRecords.set(this,{key,oldValue,newValue,url,storageArea});
 }
 get key(){return __storageEventState(this).key;}
 get oldValue(){return __storageEventState(this).oldValue;}
 get newValue(){return __storageEventState(this).newValue;}
 get url(){return __storageEventState(this).url;}
 get storageArea(){return __storageEventState(this).storageArea;}
 initStorageEvent(type,bubbles=false,cancelable=false,key=null,oldValue=null,newValue=null,url='',storageArea=null){
  const state=__storageEventState(this);
  if(!arguments.length)throw new __exceptionTypeError('A type is required');
  type=__storageString(type);
  const values=__storageEventValues(key,oldValue,newValue,url,storageArea);
  if(__storageApply(__storageEventPhase,this,[])!==0)return;
  __storageApply(__storageEventInit,this,[type,!!bubbles,!!cancelable]);
  state.key=values.key;state.oldValue=values.oldValue;state.newValue=values.newValue;state.url=values.url;state.storageArea=values.storageArea;
 }
}
const __StorageEventImplementation=StorageEvent;
delete StorageEvent.prototype.constructor;
for(const name of ['key','oldValue','newValue','url','storageArea','initStorageEvent']){
 const descriptor=Object.getOwnPropertyDescriptor(StorageEvent.prototype,name);descriptor.enumerable=true;
 if(descriptor.get)descriptor.get=__G.makeNativeFunction(descriptor.get,'get '+name,0);
 if(descriptor.value)descriptor.value=__G.makeNativeFunction(descriptor.value,name,1);
 Object.defineProperty(StorageEvent.prototype,name,descriptor);
}
StorageEvent=__G.makeNativeFunction(__StorageEventImplementation,'StorageEvent',1,true,true);
StorageEvent.prototype=__StorageEventImplementation.prototype;
Object.setPrototypeOf(StorageEvent,__hostEvent);
Object.defineProperty(StorageEvent.prototype,'constructor',{value:StorageEvent,writable:true,configurable:true});
Object.defineProperty(StorageEvent,'prototype',{writable:false});
Object.defineProperty(StorageEvent.prototype,Symbol.toStringTag,{value:'StorageEvent',configurable:true});
globalThis.StorageEvent=StorageEvent;
ops.op_storage_events_factory((key,oldValue,newValue,url,session)=>{
 const event=new __StorageEventImplementation('storage',{__proto__:null,key,oldValue,newValue,url,storageArea:__storageApply(__storageGetters[session?'sessionStorage':'localStorage'],globalThis,[])});
 ops.op_event_trust(event,-1);ops.op_dispatch_host_event(event,globalThis);
},()=>new __StorageEventImplementation(''));

const __pageErrorApply = Reflect.apply;
const __pageErrorRead = Object.fromEntries(["error","message"].map(name=>[name,Object.getOwnPropertyDescriptor(ErrorEvent.prototype,name).get]));
const __consoleDocument = globalThis.document, __consoleWindow = globalThis;
const __consoleError = Error;
const __consoleApply = Reflect.apply;
const __consoleDescriptors = Object.getOwnPropertyDescriptors;
const __consoleKeys = Object.keys;
const __consoleString = String;
const __consoleJson = JSON.stringify;
const __consoleElement = Element;
const __consolePreview = value => {
 if(typeof value==='string')return value;
 if(value===null||typeof value!=='object')return __consoleString(value);
 try {
  const descriptors=__consoleDescriptors(value);
  return '{'+__consoleKeys(descriptors).slice(0,5).map(key=>{
   const descriptor=descriptors[key];const item=descriptor.value;
   return key+': '+(!Object.hasOwn(descriptor,'value')?'[Getter]':item===null||typeof item!=='object'?typeof item==='string'?__consoleJson(item):__consoleString(item):'Object');
  }).join(', ')+'}';
 }catch(_error){return 'Object';}
};
const __consoleLocation = () => {
 const stack=__consoleString(new __consoleError().stack||'');
 for(const line of stack.split('\n').slice(1)){
  const match=line.match(/(?:\(|at )([^()]+):(\d+):(\d+)\)?$/);
  if(match&&!match[1].includes('<')&&!match[1].includes('ext:'))return {url:match[1].trim(),lineNumber:Number(match[2])-1,columnNumber:Number(match[3])-1};
 }
 return {url:__consoleString(location.href),lineNumber:0,columnNumber:0};
};
const __consoleLog = type => (...args) => {
 const descriptors=[];
 try {
  const text=args.map(__consolePreview).join(' ');
  __print(text+'\n');
  for(const value of args) descriptors.push({id:__G.remoteHandleRetain(__consoleWindow,value),kind:value instanceof __consoleElement?'element':'value'});
  ops.op_console_message(__consoleDocument,{event:'console',type,text,args:descriptors,location:__consoleLocation(),contextId:ops.op_csp_context(__consoleWindow)});
 }catch(error){for(const descriptor of descriptors)__G.remoteHandleDispose(descriptor.id);}
};
globalThis.console = {log:__consoleLog('log'),info:__consoleLog('info'),warn:__consoleLog('warning'),error:__consoleLog('error'),debug:__consoleLog('debug'),dir:__consoleLog('dir'),trace:__consoleLog('trace'),clear:__consoleLog('clear')};

"##,
    include_str!("timer_queue.js"),
    r##"
const __timerApply = Reflect.apply;
const __timerMax = Math.max;
let __tid = 1;
// Counts timer tasks, so per-task clocks (the document timeline) hold within one task.
let __taskEpoch = 0;
// One native clock is shared by the agent's Window realms. A timer's deadline is
// its actual scheduling time plus delay; the drain advances the shared virtual
// offset to each fired deadline. This makes the env behave like
// wall-clock for SELF-RESCHEDULING timers: a `setTimeout(poll, 1000)` that reschedules
// itself fires at virtual 1000, 2000, 3000… so over the virtual budget it fires a
// browser-like number of times (~tens), not thousands. Previously `delay` was only a
// sort key, so a polling loop (analytics SDKs like PostHog do this) fired until the raw
// count cap — spinning the entire render budget and starving the real commit. Delay-0
// work (microtasks / the React scheduler) still drains promptly (it never advances the
// clock); only delayed polls are time-gated.
const __timerNow = () => ops.op_timer_clock();
// The clock a timer queued by a timer task (or its microtasks) counts its
// delay from: that task's own due time, not the host's elapsed real time, so a loaded host cannot reorder a task queued by a
// task behind a rendering frame queued earlier (turbo-surf#101). This also applies to
// the nesting clamp; timers outside tasks and real-time timers use the live clock.
let __taskBase = null, __taskBaseEpoch = -1;
// Only while the host runs a timer task (and its microtask checkpoint) in this realm; a
// rendering frame's own tasks keep the live clock.
// A realm outside its own task reads the agent's running timer task (turbo-surf#128).
const __taskClock = () => {
  if (__realWindowTimers) return __timerNow();
  if (__taskBase !== null && __taskBaseEpoch === __taskEpoch && ops.op_timer_task_active(__timerDocument)) return __taskBase;
  const base = ops.op_timer_agent_task_base();
  return base === base ? base : __timerNow();
};
const __realWindowTimers = ops.op_window_timers_realtime();
// Virtual-time ceiling, RELATIVE to the start of the current pump/drain (`__budgetBase`).
// Once the clock passes base+budget, delayed timers stop firing so a never-idle poll can't
// hold a drain open. RELATIVE (not absolute) is essential: virtual time accumulates across a
// long session (each modal transition / poll advances it), so an absolute ceiling would,
// late in a flow, refuse to fire even a brand-new short timer — e.g. a closing MUI modal's
// 195ms Fade-exit timer never fires, so the modal never unmounts and `waitFor(hidden)` /
// subsequent `[role=dialog].first()` break. Resetting the base per drain gives every
// interaction a fresh window so its transitions complete, while still capping runaway polls.
const __VIRTUAL_BUDGET_MS = 15000;
let __budgetBase = __timerNow();
__G.resetTimerBudget = () => { __budgetBase = __timerNow(); };
const __timerDocument = globalThis.document;
const __activeTimers = new Map();
const __timerGet = Map.prototype.get.bind(__activeTimers), __timerSet = Map.prototype.set.bind(__activeTimers), __timerDelete = Map.prototype.delete.bind(__activeTimers), __timerClear = Map.prototype.clear.bind(__activeTimers);
// Zero-delay tasks stay first-in first-out: one queued from a task's earlier clock never
// overtakes a zero-delay task queued before it.
let __lastTaskDue = -Infinity;
const __timerDue = (nesting, delay, rendering) => {
  if (nesting > 6) return __taskClock() + __timerMax(4, delay);
  const due = __taskClock() + delay;
  if (delay !== 0 || rendering) return due;
  return __lastTaskDue = __timerMax(due, __lastTaskDue);
};
const __createTimer = (name, repeat, handler, delay, args, rendering = false) => {
  const source=typeof handler === "function" ? null : ops.op_trusted_type_string(__timerDocument,handler,"TrustedScript","Window "+name,"Failed to execute '"+name+"' on 'Window': ");
  // Window timers take a signed32-bit delay before negative values clamp to zero.
  delay=(+delay)|0;if(delay<0)delay=0;
  // Chrome returns 0 for a string handler its CSP check rejects, without consuming an id.
  if(source!==null&&!ops.op_timer_code_allowed(__timerDocument,source))return 0;
  const id=__tid++;
  // A rendering frame is not a timer task: it neither nests nor is clamped (turbo-surf#101).
  const level=rendering?-1:ops.op_timer_nesting(__timerDocument);
  const nesting=level<7?level+1:7;
  const timer={__proto__:null,id,fn:typeof handler==="function"?handler:null,source,due:__timerDue(nesting,delay,rendering),delay,nesting,repeat,args,sequence:ops.op_task_sequence(),rendering};
  ops.op_driver_sync_changed();
  __timerSet(id,timer);__timerPush(timer);return id;
};
// A non-timer task (id 0: never cancellable, no timer id consumed) in the same
// deadline/sequence order as this agent's timers.
const __queueTimerTask = (fn, due, sequence) => {
  ops.op_driver_sync_changed();
  __timerPush({__proto__:null,id:0,fn,source:null,due,delay:0,nesting:0,repeat:false,args:[],sequence});
};
let __observedNetworkOnline=ops.op_network_online();
const __deliverNetworkState=()=>{
  const online=ops.op_network_online();
  if(online===__observedNetworkOnline)return 0;
  __observedNetworkOnline=online;
  const event=new __hostEvent(online?'online':'offline',{__proto__:null});
  ops.op_event_trust(event,-1);ops.op_dispatch_host_event(event,globalThis);
  return 1;
};
ops.op_set_host_capabilities({deliverNetworkState:__deliverNetworkState});
__G.syncNetworkState=()=>ops.op_sync_network_state();
globalThis.setTimeout=(handler,delay=0,...args)=>__createTimer("setTimeout",false,handler,delay,args);
globalThis.setInterval=(handler,delay=0,...args)=>__createTimer("setInterval",true,handler,delay,args);
globalThis.clearTimeout=(id)=>{
  // Id 0 is never a timer: it names the internal posted-message tasks.
  id=(+id)|0;if(id===0)return;__timerDelete(id);const index=__timerFindIndex(timer=>timer.id===id);if(index>=0)__timerSplice(index,1);
};
globalThis.clearInterval=globalThis.clearTimeout;
ops.op_set_host_capabilities({cancelDocumentTasks:()=>{__timerClearQueue();__timerClear();ops.op_timer_set_nesting(__timerDocument,0);}});
// The origin-relative clock combines elapsed native monotonic time with the virtual
// timer scheduler. Timers advance their scheduled delay; synchronous work consumes
// real elapsed time. Date/rAF/Event timestamps share this navigation origin.
const __hrNow = () => { try { return ops.op_now_perf(); } catch (e) { return 0; } };
const __hr0 = __hrNow();               // monotonic anchor at bootstrap
const __epoch0 = ops.op_now_epoch();      // wall epoch at bootstrap
const __perfTimeOrigin = __epoch0;
const __observed = () => (__hrNow() - __hr0) + ops.op_timer_offset();
let __perfLast = 0;
const __perfNow = () => {
  let t = __intrinsicFloor(__observed() * 10) / 10; // Chrome 100µs grid
  if (t < __perfLast) t = __perfLast;          // strictly monotonic
  __perfLast = t;
  return t;
};
// Redefine Date.now() coherently with performance.now (real epoch + real monotonic + virtual).
// The native epoch stays available to the host (cookies/TLS live in Rust, not this isolate).
const __coherentEpoch = () => Math.floor(__perfTimeOrigin + __observed());
try {
  Object.defineProperty(Date, "now", {
    value: () => __coherentEpoch(),
    configurable: true, writable: true,
  });
} catch (e) {}
// Coherence of the CONSTRUCTOR too: `new Date()` / `+new Date()` / `Date()` must read the SAME
// coherent clock as `Date.now()`, else they diverge by the accumulated virtual time after a timer
// drain (real Chrome keeps them equal — the delta is a tell). Only the zero-arg path is retimed;
// every other form (`new Date(ms)`, `new Date(y,m,d,…)`, `new Date(str)`) delegates unchanged.
// Wrap the real constructor, preserving statics, prototype identity, `instanceof`, the
// prototype.constructor back-link; the final native factory embeds the delegate.
try {
  const __RealDate = Date, __dateConstruct = Reflect.construct;
  function DateShim(...a) {
    if (!new.target) return new __RealDate(__coherentEpoch()).toString();
    // Reflect.construct with new.target so `class X extends Date {}` keeps its prototype chain
    // (`new X() instanceof X`); a plain `new __RealDate(...)` would hand back a bare Date instance
    // and break subclassing — itself a builtin-integrity tell. Zero-arg → the coherent epoch.
    return __dateConstruct(__RealDate, a.length ? a : [__coherentEpoch()], new.target);
  }
  // Real Date.prototype is non-writable; match that attribute (writable:true→false is allowed
  // even on the function's non-configurable `prototype` slot).
  Object.defineProperty(DateShim, "prototype", { value: __RealDate.prototype, writable: false });
  Object.defineProperty(__RealDate.prototype, "constructor", {
    value: DateShim, configurable: true, writable: true,
  });
  for (const name of ["now", "parse", "UTC"]) Object.defineProperty(DateShim, name,
    Object.getOwnPropertyDescriptor(__RealDate, name));
  Object.defineProperty(DateShim, "name", { value: "Date", configurable: true });
  Object.defineProperty(DateShim, "length", { value: 7, configurable: true }); // real Date.length === 7
  globalThis.Date = DateShim;
} catch (e) {}
// rAF: BATCH like a real browser (measured against Chrome). All callbacks scheduled for a frame
// fire together with the SAME fractional, origin-relative DOMHighResTimeStamp (~16.6ms cadence +
// sub-ms jitter, never before __perfNow()); a callback that re-schedules runs on the NEXT frame.
// A per-callback-incrementing clock (the naive shim) is a tell — Chrome gives every rAF in one
// frame an identical timestamp. requestAnimationFrame returns an integer id; cancelAnimationFrame
// removes only that pending callback (not clearTimeout — rAF ids are their own namespace).
let __rafClock = null, __rafId = 0, __rafScheduled = false;
const __rafRandom = Math.random, __rafRound = Math.round;
let __rafQueue = [], __frameSteps = [];
// Post-animation-frame rendering steps (resize/intersection observers.js, view transitions);
// a step may queue more, so snapshot-and-clear each frame.
let __renderingSteps = [], __viewTransitionSteps = [], __renderingSuppressed = false;
// Rendering frames are engine tasks; page replacement of setTimeout cannot stall them.
const __frameTimer = (fn, delay) => __createTimer("setTimeout", false, fn, delay, [], true);
// Web Animations frame host: the binding's handler for the next frame, the running frame's
// time and the last frame time the between-frames document timeline advances from.
let __animationFrame = null, __frameNow = null, __frameLast = null, __clockEpoch = -1, __clockTime = 0;
// A frame stage's time also stands for the rest of its task, its microtasks included.
const __frameStage = (ts) => { __frameNow = ts; __clockEpoch = __taskEpoch; __clockTime = ts; };
// A task that runs before any other due task, so a frame's stages stay contiguous while
// each still ends with its own microtask checkpoint.
const __frameTask = (fn) => {
  ops.op_driver_sync_changed();
  const id = __tid++;
  // Sequence 0 sorts before every queued task (agent sequences start at 1).
  const timer = {__proto__:null,id,fn,source:null,due:__timerNow(),delay:0,nesting:1,repeat:false,args:[],sequence:0};
  __timerSet(id,timer);__timerSplice(0,0,timer);
};
// Update-the-rendering order: queued engine steps (scroll events), then "update animations
// and send events" (update, then event dispatch, each its own task so microtask checkpoints
// separate them), then the frame's animation callbacks, which callbacks requested by those
// steps join; pending animations commit in a following task, after the callbacks' microtasks.
const __scheduleFrame = () => {
  if (__rafScheduled || __renderingSuppressed) return;
  __rafScheduled = true;
  __frameTimer(() => {
    if (__renderingSuppressed) { __rafScheduled = false; return; }
    const floor = __perfNow();
    __rafClock = __rafClock == null ? floor : __rafClock + 16.6 + (__rafRandom() * 0.8 - 0.4);
    if (__rafClock < floor) __rafClock = floor;
    const ts = __rafRound(__rafClock * 10) / 10; // one timestamp for the whole frame
    __frameLast = ts;
    __frameStage(ts);
    const steps = __frameSteps;
    __frameSteps = [];
    for (let i = 0; i < steps.length; i++) { try { steps[i](); } catch (e) {} }
    const animation = __animationFrame;
    __animationFrame = null;
    if (animation) { try { animation.update(); } catch (e) {} }
    __frameNow = null;
    const callbacks = () => {
      __frameStage(ts);
      __rafScheduled = false;
      const batch = __rafQueue;
      __rafQueue = [];
      for (let i = 0; i < batch.length; i++) { try { batch[i].fn(ts); } catch (e) {} }
      // Observer delivery (Intersection/Resize/Performance) and view-transition steps run after
      // rAF callbacks; a step may queue more, so snapshot and clear first.
      if (!__renderingSuppressed) {
        // Persistent observer delivery (resize/intersection/performance) runs every frame.
        for (let i = 0; i < __renderingSteps.length; i++) { try { __renderingSteps[i](ts); } catch (e) {} }
        // One-shot view-transition steps: snapshot and clear; a step may queue the next.
        const vt = __viewTransitionSteps;
        __viewTransitionSteps = [];
        for (let i = 0; i < vt.length; i++) { try { vt[i](ts); } catch (e) {} }
      }
      __frameNow = null;
      if (animation) __frameTask(() => { __frameStage(ts); try { animation.commit(); } catch (e) {} __frameNow = null; });
      if (__frameSteps.length || __animationFrame || __viewTransitionSteps.length) __scheduleFrame();
    };
    // Animation events dispatch in their own task so their microtasks settle first.
    if (animation) __frameTask(() => { __frameStage(ts); try { animation.dispatch(); } catch (e) {} __frameNow = null; __frameTask(callbacks); });
    else callbacks();
  }, 16);
};
// The document timeline holds one time per task (Blink's AnimationClock): a frame stage's
// time, else the last frame time advanced in whole frame intervals, so it never runs ahead
// of the next frame's time.
const __animationNow = () => {
  if (__frameNow !== null) { __clockEpoch = __taskEpoch; __clockTime = __frameNow; return __frameNow; }
  if (__clockEpoch === __taskEpoch) return __clockTime;
  const now = __perfNow();
  let time = now;
  if (__frameLast !== null) { const frames = Math.floor((now - __frameLast) / 16.666); time = frames > 0 ? __frameLast + frames * 16.666 : __frameLast; }
  __clockEpoch = __taskEpoch; __clockTime = time;
  return time;
};
if (typeof __G.installAnimationHost === "function") __G.installAnimationHost({
  now: __animationNow,
  frame(handler) { __animationFrame = handler; __scheduleFrame(); },
  task(callback) { __frameTimer(callback, 0); },
});
globalThis.requestAnimationFrame = (fn) => {
  ops.op_driver_sync_changed();
  const id = ++__rafId;
  __rafQueue[__rafQueue.length] = { id, fn };
  __scheduleFrame();
  return id;
};
ops.op_capture_frame_scheduler((step) => { __frameSteps[__frameSteps.length] = step; __scheduleFrame(); });
// The binding's view-transition rendering seam. A page here is never hidden: the
// engine has no tab or occlusion model and reports document.visibilityState "visible".
ops.op_capture_view_transition_host((command, argument) => {
  if (command === "frame") { __viewTransitionSteps[__viewTransitionSteps.length] = argument; __scheduleFrame(); }
  else if (command === "suppress") {
    __renderingSuppressed = argument === true;
    if (!__renderingSuppressed && (__rafQueue.length || __frameSteps.length || __renderingSteps.length || __viewTransitionSteps.length)) __scheduleFrame();
  } else if (command === "hidden") return false;
});
globalThis.cancelAnimationFrame = (id) => { __rafQueue = __rafQueue.filter((c) => c.id !== id); };
// Native V8 jobs share the real Promise/observer microtask checkpoint and the
// host watchdog. Their callbacks retain private realm ownership until delivery.
ops.op_install_microtask_queue(globalThis);
const __nextLocalTimer = () => {
  if (!__timers.length || ops.op_window_message_pending(__timerDocument)) return -1;
  const index=__nextTimerIndex();
  const due=__timers[index].due;
  return !__realWindowTimers && due>__timerNow() && due-__budgetBase>__VIRTUAL_BUDGET_MS ? -1 : index;
};
const __runLocalTimers = (max=100000,keepTask=false) => {
  let fired=0;
  while(fired<max){
    const index=__nextLocalTimer();if(index<0)break;
    const timer=__timers[index];
    // Every caller, including hydration and child-frame drains, obeys this policy.
    if(__realWindowTimers && timer.due>__timerNow())break;
    __timerSplice(index,1);ops.op_timer_advance(timer.due);fired++;__taskEpoch++;__taskBase=timer.rendering?null:__taskBaseFor(timer.due);__taskBaseEpoch=__taskEpoch;ops.op_timer_publish_task_base(__timerDocument,__taskBase===null?NaN:__taskBase);
    if(!timer.repeat)__timerDelete(timer.id);
    const previous=ops.op_timer_nesting(__timerDocument);
    ops.op_timer_set_nesting(__timerDocument,timer.nesting);
    try{
      try{ops.op_engine_task_scope(()=>{if(timer.fn)__timerApply(timer.fn,globalThis,timer.args);else ops.op_run_timer_code(__timerDocument,timer.source);});}catch(error){__print("timer error: "+(error&&error.stack?error.stack:error)+"\n");}
      if(timer.repeat&&__timerGet(timer.id)===timer){
        if(timer.nesting<7)timer.nesting++;
        timer.due=__timerNow()+(timer.nesting>6?__timerMax(4,timer.delay):timer.delay);timer.sequence=ops.op_task_sequence();__timerPush(timer);
      }
    }finally{if(!keepTask)ops.op_timer_set_nesting(__timerDocument,previous);}
  }
  return fired;
};
__G.runTimers = (max=100000) => {
  let fired=__G.isFrame||__G.isAuxiliary?0:ops.op_sync_network_state();
  fired+=ops.op_storage_events();
  if(fired)return fired;
  fired=ops.op_run_local_timers(__timerDocument,max);
  if(!__G.isFrame&&!__G.isAuxiliary)fired+=ops.op_run_frame_timers();
  return fired;
};
ops.op_set_host_capabilities({
  timerNextDue:()=>{const index=__nextLocalTimer();return index<0?null:[__timers[index].due,__timers[index].sequence];},
  runNextTimer:()=>__runLocalTimers(1,true),
  runLocalTimers:max=>__runLocalTimers(max)
});
// NOTE: getElementsByTagName/ClassName/Name, lastChild/previous*/nextElementSibling,
// and document.write/writeln are provided by the binding (turbo-dom-browser-env's
// browser_env.js, since turbo-test 71477ba) — real-world bundles (jQuery's load-time support probe,
// document.write-driven pages) depend on them. They live upstream, not here.
//
// Runtime document state stays outside the native node. Use the native brand
// accessor before routing a borrowed method/getter to another same-origin realm.
const __document = globalThis.document;
const __documentType = Object.getOwnPropertyDescriptor(Node.prototype, "nodeType").get;
const __documentApply = Reflect.apply;
const __DocumentMemberMap=Map,__DocumentMemberForEach=Map.prototype.forEach,__DocumentMemberGet=Map.prototype.get,__DocumentMemberSet=Map.prototype.set,__DocumentMemberDefine=Object.defineProperty;
const __newDocumentMembers=(source)=> {
  const result=new __DocumentMemberMap();
  if(source)__documentApply(__DocumentMemberForEach,source,[(value,key)=>__documentApply(__DocumentMemberSet,result,[key,value])]);
  __DocumentMemberDefine(result,"get",{__proto__:null,value:key=>__documentApply(__DocumentMemberGet,result,[key])});
  __DocumentMemberDefine(result,"set",{__proto__:null,value:(key,value)=>__documentApply(__DocumentMemberSet,result,[key,value])});
  return result;
};
const __parsedDocumentStates = __interfaceMap("Document.parsed");
const __documentRuntimeState = {__proto__:null,document: __document, window: globalThis, frame: null, referrer: ops.op_document_referrer(__document), createElement: null, readyState: "complete", currentScript: null, fonts: __document.fonts, handlers: new Map()};
const __documentState = (receiver) => {
  if (__documentApply(__documentType,receiver,[]) !== 9) throw new TypeError("Illegal invocation");
  if (receiver === __document) return __documentRuntimeState;
  if (__parsedDocumentStates.has(receiver)) return __parsedDocumentStates.get(receiver);
  return ops.op_document_runtime_state(receiver);
};
// The native accessor resolves a document through its own realm's copy of this function.
// A document of this realm that no initializer registered (the binding's inert template
// contents owner, turbo-dom#29) is an inert document like a parsed one: no window
// (defaultView null), URL about:blank, as in Chrome.
const __documentStateFor = (receiver) => {
  if (__documentApply(__documentType,receiver,[]) !== 9) throw new TypeError("Illegal invocation");
  if (receiver === __document) return __documentRuntimeState;
  if (!__parsedDocumentStates.has(receiver)) __registerInertDocument(receiver,"about:blank","text/html");
  return __parsedDocumentStates.get(receiver);
};
ops.op_set_document_runtime_state_accessor(__documentStateFor);
delete __G.documentStateFor;
const __documentFunction = (fn, name, length) => typeof __G.makeNativeFunction === "function"
  ? __G.makeNativeFunction(fn, name, length) : fn;
const __defineDocumentAccessor = (name, read, write) => {
  const getter = Object.getOwnPropertyDescriptor({get [name]() {return read(__documentState(this), this);}}, name).get;
  const descriptor = {get: __documentFunction(getter, "get " + name, 0), configurable: true, enumerable: true};
  if (write) {
    const setter = Object.getOwnPropertyDescriptor({set [name](value) {write(__documentState(this), this, value);}}, name).set;
    descriptor.set = __documentFunction(setter, "set " + name, 1);
  }
  Object.defineProperty(Document.prototype, name, descriptor);
  if (Object.hasOwn(__document, name)) delete __document[name];
};
// An opaque origin has no host, so its document.domain is empty. The binding
// derives the domain from the document URL, which a sandbox leaves intact; its
// getter still performs the brand check and the browsing-context resolution.
{
  const domain = Object.getOwnPropertyDescriptor(Document.prototype, "domain");
  const read = domain.get;
  domain.get = __documentFunction(function () {
    const value = __documentApply(read, this, []);
    return ops.op_document_origin_opaque(this) ? "" : value;
  }, "get domain", 0);
  Object.defineProperty(Document.prototype, "domain", domain);
}
const __legacyDocumentCreateEvent=__document.createEvent,__storageEventLower=String.prototype.toLowerCase;
__document.createEvent=({createEvent(type){
 __documentState(this);if(!arguments.length)throw new __exceptionTypeError('An event interface is required');
 type=__storageString(type);
 if(__documentApply(__storageEventLower,type,[])==='storageevent')return ops.op_storage_event_create(this);
 return __documentApply(__legacyDocumentCreateEvent,this,[type]);
}}).createEvent;
// Storage grants use the actual native document/context and its inherited policy.
// The default browsing profile permits unpartitioned cookies; handles expose
// separate unpartitioned DOM storage without switching the document's bucket.
const __storagePromise=Promise,__storageResolveIntrinsic=Promise.resolve,__storageRejectIntrinsic=Promise.reject,__storageAccessException=DOMException,__storageAccessApply=Reflect.apply;
const __storageResolve=value=>__storageAccessApply(__storageResolveIntrinsic,__storagePromise,[value]),__storageReject=value=>__storageAccessApply(__storageRejectIntrinsic,__storagePromise,[value]);
const __storageRealm={resolve:__storageResolve,reject:__storageReject,exception:__storageAccessException};
__documentRuntimeState.storageRealm=__storageRealm;
const __storageAccessTypes=['all','broadcastChannel','caches','cookies','createObjectURL','estimate','getDirectory','indexedDB','localStorage','locks','revokeObjectURL','sessionStorage','sharedWorker'];
const __storageRequested=types=>{for(let index=0;index<__storageAccessTypes.length;index++){if(types[__storageAccessTypes[index]])return true;}return false;};
function StorageAccessHandle(){throw new __exceptionTypeError('Illegal constructor');}
const __storageHandleMap=__interfaceMap('StorageAccessHandle');
const __storageHandleRecord=receiver=>{const value=__storageHandleMap.get(receiver);if(!value)throw new __exceptionTypeError('Illegal invocation');return value;};
for(const name of ['localStorage','sessionStorage','indexedDB','locks','caches']) {
 const getter=Object.getOwnPropertyDescriptor({get [name](){
  const state=__storageHandleRecord(this);
  if(!state.types.all&&!state.types[name])throw new __storageAccessException('Access was not requested','SecurityError');
  if(name==='indexedDB')return state.indexedDB||(state.indexedDB=__G.idbFactory(true));
  if(name!=='localStorage'&&name!=='sessionStorage')throw new __storageAccessException('This storage capability is not implemented','NotSupportedError');
  if(!state[name])state[name]=__mkStorage(ops.op_storage_area(globalThis,name==='sessionStorage',true));
  return state[name];
 }},name).get;
 Object.defineProperty(StorageAccessHandle.prototype,name,{get:__documentFunction(getter,'get '+name,0),enumerable:true,configurable:true});
}
const __StorageAccessHandleImplementation=StorageAccessHandle;
StorageAccessHandle=__G.makeNativeFunction(__StorageAccessHandleImplementation,'StorageAccessHandle',0,true,true);
StorageAccessHandle.prototype=__StorageAccessHandleImplementation.prototype;
Object.defineProperty(StorageAccessHandle.prototype,'constructor',{value:StorageAccessHandle,writable:true,configurable:true});
Object.defineProperty(StorageAccessHandle,'prototype',{writable:false});
Object.defineProperty(StorageAccessHandle.prototype,Symbol.toStringTag,{value:'StorageAccessHandle',configurable:true});
ops.op_storage_access_factory(source=>{const types={__proto__:null};for(let index=0;index<__storageAccessTypes.length;index++){const name=__storageAccessTypes[index];types[name]=source[name];}const handle=__recordCreate(StorageAccessHandle.prototype);__storageHandleMap.set(handle,{types});return handle;});
if(ops.op_is_secure_context()) {
 const __accessError=(state,name,message)=>new (state.storageRealm?.exception||__storageAccessException)(message,name);
 const __accessActive=state=>!state.inactive&&state.window&&ops.op_document_has_active_window(state.document);
 const has=function hasStorageAccess(){
  let state;try{state=__documentState(this);}catch(error){return __storageReject(error);}
  const realm=state.storageRealm||__storageRealm;
  if(!__accessActive(state))return realm.reject(__accessError(state,'InvalidStateError','Document is not fully active'));
  const native=ops.op_storage_access_state(this);
  return realm.resolve(!native.opaque&&!native.credentialless);
 };
 const request=function requestStorageAccess(options){
  let state;try{state=__documentState(this);}catch(error){return __storageReject(error);}
  const realm=state.storageRealm||__storageRealm;
  let types=null;
  try{if(arguments.length&&options!==undefined) {
   if(options!==null&&typeof options!=='object'&&typeof options!=='function')throw new __exceptionTypeError('Storage access options must be a dictionary');
   types={__proto__:null};for(let index=0;index<__storageAccessTypes.length;index++){const name=__storageAccessTypes[index];types[name]=!!options?.[name];}
  }}catch(error){return realm.reject(error);}
  if(!__accessActive(state))return realm.reject(__accessError(state,'InvalidStateError','Document is not fully active'));
  if(types&&!__storageRequested(types))return realm.reject(__accessError(state,'SecurityError','No storage access was requested'));
  const native=ops.op_storage_access_state(this);
  if(native.opaque||native.credentialless||!native.allowed)return realm.reject(__accessError(state,'NotAllowedError','Storage access is denied for this document'));
  return realm.resolve(types&&native.frame?ops.op_storage_access_handle(this,types):undefined);
 };
 for(const [name,method,length]of [['hasStorageAccess',has,0],['hasUnpartitionedCookieAccess',has,0],['requestStorageAccess',request,0]])
  Object.defineProperty(Document.prototype,name,{value:__documentFunction(method,name,length),writable:true,enumerable:true,configurable:true});
}
const __cookieAccess = () => {if (!ops.op_document_cookie_allowed(__document)) throw new DOMException("An opaque document cannot access cookies", "SecurityError");};
__documentRuntimeState.readCookie = () => {__cookieAccess();return ops.op_frame_cookie_get(__document);};
__documentRuntimeState.writeCookie = value => {__cookieAccess();return ops.op_frame_cookie_set(__document, value);};
__defineDocumentAccessor("cookie", state => state.readCookie(),
  (state, _receiver, value) => state.writeCookie(String(value)));
__G.readDocumentCookie = __documentRuntimeState.readCookie;
__G.writeDocumentCookie = __documentRuntimeState.writeCookie;
__G.setDocumentReadyState = value => {__documentRuntimeState.readyState=value;};
__G.setCurrentScript = value => {const previous=__documentRuntimeState.currentScript;__documentRuntimeState.currentScript=value;return previous;};
ops.op_set_host_capabilities({setCurrentScript:__G.setCurrentScript});
__defineDocumentAccessor("fonts", state => state.fonts);
__defineDocumentAccessor("currentScript", state => state.currentScript);
"##,
    include_str!("dialogs.js"),
    include_str!("permissions_policy.js"),
    include_str!("permission_status.js"),
    include_str!("geolocation.js"),
    include_str!("privacy_sandbox.js"),
    r##"

// Parsed HTML documents share the caller's interfaces but own an independent
// native Tree. No bootstrap, script execution, or resource loader is installed.
// Document.parseHTML/parseHTMLUnsafe are the binding's (sanitizer.js); every
// native inert document reaches this initializer for its document state.
// Host parsers reuse the native inert location slot.
const __inertLocationOwn = Object.hasOwn;
const __inertLocationDescriptor = Object.getOwnPropertyDescriptor(
  __document.implementation.createHTMLDocument(), "location") ?? {
    // Legacy bindings leave this getter to the host.
    __proto__:null,get:__documentFunction(function(){__documentState(this);return null;},"get location",0),enumerable:true,configurable:false
  };
const __registerInertDocument = (doc,documentURL,contentType) => {
  const state={__proto__:null,document:doc,window:null,frame:null,url:documentURL,inactive:true,referrer:"",readyState:"complete",currentScript:null,
    fonts:__documentRuntimeState.fonts,handlers:__newDocumentMembers(),members:__newDocumentMembers(__documentRuntimeState.members),
    readCookie:()=>"",writeCookie:()=>{},createElement:tag=>ops.op_document_create_element(doc,tag)};
  state.members.set("contentType",{value:contentType});
  state.members.set("hidden",{value:true});state.members.set("visibilityState",{value:"hidden"});
  __parsedDocumentStates.set(doc,state);
  if (!__inertLocationOwn(doc,"location"))
    __DocumentMemberDefine(doc,"location",__inertLocationDescriptor);
  return doc;
};
ops.op_set_inert_document_initializer(__registerInertDocument);

// DOMParser (Chrome 156): (TrustedHTML or DOMString) then the SupportedType
// enum are converted before the Trusted Types check. "text/html" parses as HTML, the
// XML types as an XMLDocument (turbo-dom-browser-env's XML parser, turbo-dom#186).
const __domParserInstances=new WeakSet();
const __domParserTypes=["text/html","text/xml","application/xml","application/xhtml+xml","image/svg+xml"];
const __domParserIsHTML=Function.prototype.call.bind(TrustedTypePolicyFactory.prototype.isHTML),__domParserFactory=globalThis.trustedTypes;
const __domParserString=(value,prefix)=>{
  if(typeof value==="symbol")throw new TypeError(prefix+"Cannot convert a Symbol value to a string");
  return String(value);
};
function __DOMParserImplementation(){
  if(new.target===undefined)throw new TypeError("Failed to construct 'DOMParser': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
  __domParserInstances.add(this);
}
const DOMParser=__G.makeNativeFunction(__DOMParserImplementation,"DOMParser",0,true,true,false);
const __domParserPrototype=__DOMParserImplementation.prototype;
delete __domParserPrototype.constructor;
DOMParser.prototype=__domParserPrototype;
Object.defineProperty(DOMParser,"prototype",{writable:false,enumerable:false,configurable:false});
Object.defineProperty(__domParserPrototype,"parseFromString",{value:__documentFunction(function parseFromString(input,type){
  if(!__domParserInstances.has(this))throw new TypeError("Illegal invocation");
  const prefix="Failed to execute 'parseFromString' on 'DOMParser': ";
  if(arguments.length<2)throw new TypeError(prefix+`2 arguments required, but only ${arguments.length} present.`);
  if(!__domParserIsHTML(__domParserFactory,input))input=__domParserString(input,prefix);
  type=__domParserString(type,prefix);
  if(!__domParserTypes.includes(type))throw new TypeError(prefix+`The provided value '${type}' is not a valid enum value of type SupportedType.`);
  input=ops.op_trusted_type_string(__document,input,"TrustedHTML","DOMParser parseFromString",prefix);
  if(type!=="text/html")return __registerInertDocument(ops.op_parse_xml_document(input,type),__document.URL,type);
  return __registerInertDocument(ops.op_parse_html_document(input,false),__document.URL,"text/html");
},"parseFromString",2),writable:true,enumerable:true,configurable:true});
Object.defineProperty(__domParserPrototype,"constructor",{value:DOMParser,writable:true,enumerable:false,configurable:true});
Object.defineProperty(__domParserPrototype,Symbol.toStringTag,{value:"DOMParser",configurable:true});
Object.defineProperty(globalThis,"DOMParser",{value:DOMParser,writable:true,enumerable:false,configurable:true});
const __importDocumentNode=({importNode(node,deep=false){
  __documentState(this);
  if(!arguments.length)throw new TypeError("importNode requires a node");
  __documentType.call(node);
  try{return ops.op_document_import_node(this,node,!!deep);}
  catch(error){if(/unsupported/.test(error.message))throw new DOMException(error.message,"NotSupportedError");throw error;}
}}).importNode;
Object.defineProperty(Document.prototype,"importNode",{value:__documentFunction(__importDocumentNode,"importNode",1),writable:true,configurable:true,enumerable:true});

// Browser pair iterators keep private live-collection state and inherit the
// actual V8 Iterator prototype. Their next methods are native embedder callbacks.
const __webIDLIterator = (tag, rows, resumeAfterDone = false) => {
  const TypeError=globalThis.TypeError, create=Object.create, apply=Reflect.apply, slice=Array.prototype.slice;
  const states = __interfaceMap("Iterator:"+tag);
  const prototype = create(Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]())));
  Object.defineProperty(prototype, Symbol.toStringTag, {value: tag, configurable: true});
  const next = function () {
    const state = states.get(this);
    if (!state) throw new TypeError("Illegal invocation");
    if (state.done && !resumeAfterDone) return {done: true, value: undefined};
    const values = rows(state.receiver);
    if (state.index >= values.length) {state.done = true;return {done: true, value: undefined};}
    const pair = values[state.index++];
    return {done: false, value: state.kind === "key" ? pair[0] : state.kind === "value" ? pair[1] : apply(slice,pair,[])};
  };
  Object.defineProperty(prototype, "next", {value: __G.makeNativeFunction(next, "next", 0), writable: true, enumerable: true, configurable: true});
  return (receiver, kind) => {
    rows(receiver); // validate the receiver immediately, before iteration starts
    const iterator = create(prototype);
    states.set(iterator, {receiver, kind, index: 0, done: false});
    return iterator;
  };
};
// Headers — fetch + analytics (PostHog) construct/read these; deno_core ships none.
// Case-insensitive name lookup, per the spec.
let __setHeadersGuard;
{
  const maps = __interfaceMap("Headers.map"), cookies = __interfaceMap("Headers.cookies"), guards = __interfaceMap("Headers.guard");
  const map = (receiver) => {const value = maps.get(receiver); if (!value) throw new TypeError("Illegal invocation");return value;};
  const string = value => {if(typeof value==='symbol')throw new TypeError('Cannot convert a Symbol to a string');return String(value);};
  const name = (value) => {value = string(value);if (!/^[!#$%&'*+.^_`|~0-9a-zA-Z-]+$/.test(value)) throw new TypeError("Invalid header name");return value.toLowerCase();};
  const content = (value) => {value = string(value);if (/[\r\n\0]/.test(value) || [...value].some(c=>c.charCodeAt(0)>255)) throw new TypeError("Invalid header value");return value.replace(/^[\t ]+|[\t ]+$/g, "");};
  const forbidden = key => key.startsWith('sec-')||key.startsWith('proxy-')||['accept-charset','accept-encoding','access-control-request-headers','access-control-request-method','connection','content-length','cookie','cookie2','date','dnt','expect','host','keep-alive','origin','permissions-policy','referer','set-cookie','te','trailer','transfer-encoding','upgrade','via'].includes(key);
  const safe = (key,value) => value.length<=128 && (key==='accept'?!/[\x00-\x08\x0a-\x1f\x7f"():<>?@\[\\\]{}]/.test(value):['accept-language','content-language'].includes(key)?/^[a-zA-Z0-9 *,.\-;=]*$/.test(value):key==='content-type'?!/[\x00-\x08\x0a-\x1f\x7f"():<>?@\[\\\]{}]/.test(value)&&['application/x-www-form-urlencoded','multipart/form-data','text/plain'].includes(value.split(';')[0].trim().toLowerCase()):false);
  const permitted = (receiver,key,value) => {const guard=guards.get(receiver);if(guard==='immutable')throw new TypeError('Headers are immutable');return !guard||!forbidden(key)&&(guard!=='request-no-cors'||safe(key,value));};
  __setHeadersGuard=(receiver,guard)=>{const values=map(receiver);guards.set(receiver,guard);if(guard!=='immutable')for(const [key,value]of values)if(!permitted(receiver,key,value))values.delete(key);};
  const entries = receiver => [...map(receiver)].flatMap(([key,value])=>key==="set-cookie"?cookies.get(receiver).map(value=>[key,value]):[[key,value]]).sort(([a],[b])=>a<b?-1:a>b?1:0);
  const iterate = __webIDLIterator("Headers Iterator", entries);
  globalThis.Headers = class Headers {
    constructor(init = undefined) {
      maps.set(this, new Map());
      cookies.set(this, []);
      if (init == null) return;
      if (typeof init[Symbol.iterator] === "function") {
        for (const pair of init) {const values = Array.from(pair);if(values.length!==2) throw new TypeError("Header pairs require two values");this.append(values[0], values[1]);}
      } else for (const [key,value] of Object.entries(init)) this.append(key,value);
    }
    append(key, value) {const values=map(this);if(arguments.length<2)throw new TypeError("Two arguments required");key=name(key);value=content(value);const joined=values.has(key)?values.get(key)+", "+value:value;if(!permitted(this,key,joined))return;if(key==="set-cookie")cookies.get(this).push(value);values.set(key,joined);}
    set(key, value) {const values=map(this);if(arguments.length<2)throw new TypeError("Two arguments required");key=name(key);value=content(value);if(!permitted(this,key,value))return;if(key==="set-cookie")cookies.set(this,[value]);values.set(key,value);}
    get(key) {const values=map(this);if(!arguments.length)throw new TypeError("An argument is required");return values.get(name(key)) ?? null;}
    has(key) {const values=map(this);if(!arguments.length)throw new TypeError("An argument is required");return values.has(name(key));}
    delete(key) {const values=map(this);if(!arguments.length)throw new TypeError("An argument is required");key=name(key);if(!permitted(this,key,''))return;values.delete(key);if(key==="set-cookie")cookies.set(this,[]);}
    getSetCookie() {map(this);return cookies.get(this).slice();}
    forEach(callback, thisArg = undefined) {map(this);if(typeof callback!=="function")throw new TypeError("A callback is required");for(const [key,value] of iterate(this,"entry"))callback.call(thisArg,value,key,this);}
    keys() {return iterate(this,"key");}
    values() {return iterate(this,"value");}
    entries() {return iterate(this,"entry");}
  };
  Object.defineProperty(Headers.prototype,Symbol.iterator,{value:Headers.prototype.entries,writable:true,configurable:true});
  Object.defineProperty(Headers.prototype,Symbol.toStringTag,{value:"Headers",configurable:true});
}
let __responseFromNetwork, __requestInit, __resourceResponse, __BodyParamsString;
const __blobStates = __interfaceMap("Blob");
let __utf8Decode;
const __formDataStates = __interfaceMap("FormData");
// multipart/form-data BodyInit: UTF-8, newline-normalized names and text values,
// Blink's quoted-string escapes and its random WebKitFormBoundary.
const __multipartReplace = String.prototype.replace;
const __multipartBody = entries => {
  const random = new Uint8Array(16), table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789AB";
  ops.op_random_fill(random);
  let boundary = "----WebKitFormBoundary";
  for (let index = 0; index < random.length; index++) boundary += table[random[index] & 63];
  const chunks = [];
  let size = 0;
  const push = bytes => {chunks[chunks.length] = bytes; size += bytes.length;};
  const text = value => push(ops.op_text_encode(value));
  const lines = value => __baseApply(__multipartReplace, value, [/\r\n|\r|\n/g, "\r\n"]);
  const quote = value => __baseApply(__multipartReplace, value, [/["\r\n]/g, character => character === "\"" ? "%22" : character === "\r" ? "%0D" : "%0A"]);
  for (let index = 0; index < entries.length; index++) {
    const name = entries[index][0], value = entries[index][1];
    text("--" + boundary + "\r\nContent-Disposition: form-data; name=\"" + quote(lines(name)) + "\"");
    if (typeof value === "string") { text("\r\n\r\n" + lines(value) + "\r\n"); continue; }
    const file = __fileStates.get(value), blob = __blobStates.get(value);
    text("; filename=\"" + quote(file.name) + "\"\r\nContent-Type: " + (blob.type || "application/octet-stream") + "\r\n\r\n");
    push(blob.bytes);
    text("\r\n");
  }
  text("--" + boundary + "--\r\n");
  const bytes = new Uint8Array(size);
  let at = 0;
  for (let index = 0; index < chunks.length; index++) {bytes.set(chunks[index], at); at += chunks[index].length;}
  return {bytes, type: "multipart/form-data; boundary=" + boundary};
};
const __bodyByteTag=Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get;
const __bodyByteChunk=value=>__baseApply(__bodyByteTag,value,[])==="Uint8Array";
const __fetchFailures=__interfaceMap("Fetch.failure");
const __resourceFailure=error=>__fetchFailures.get(error);
const __hostPolicyFailure=error=>__resourceFailure(error)?.hostPolicyBlocked||["Network origin blocked by host policy","Invalid host network origin policy"].some(message=>__String(error).includes(message));
const __resourceDiagnosticSource=(source,error)=>__hostPolicyFailure(error)?"blocked origin":source;
const __resourceDiagnosticError=error=>__hostPolicyFailure(error)?"Network origin blocked by host policy":error;

// Private body and interface state. Public members are receiver-checked Web-IDL
// accessors; body reads consume once and retain the identity of their stream.
{
  const responses = __interfaceMap("Response"), requests = __interfaceMap("Request");
  const state = (map, receiver) => {const value = map.get(receiver);if (!value) throw new TypeError("Illegal invocation");return value;};
  const bufferLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,"byteLength").get;
  const bufferView = ArrayBuffer.isView, Bytes = Uint8Array;
  const applyBody = Reflect.apply;
  const extractBody = raw => {
    if(raw==null)return {raw:null,type:null,sourceStream:false};
    if(__web.readable(raw)){
      if(__web.disturbed(raw)||applyBody(__ReadableLocked,raw,[]))throw new TypeError("Body stream is locked or disturbed");
      return {raw,type:null,sourceStream:true};
    }
    if(__formDataStates.has(raw)){const body=__multipartBody(__formDataStates.get(raw).entries);return {raw:body.bytes,type:body.type,sourceStream:false};}
    const blob=__blobStates.get(raw);
    if(blob)return {raw:new Bytes(blob.bytes),type:blob.type||null,sourceStream:false};
    if(bufferView(raw)){
      applyBody(bufferLength,raw.buffer,[]);
      return {raw:new Bytes(new Bytes(raw.buffer,raw.byteOffset,raw.byteLength)),type:null,sourceStream:false};
    }
    let arrayBuffer=false;
    try{applyBody(bufferLength,raw,[]);arrayBuffer=true;}catch{}
    if(arrayBuffer)return {raw:new Bytes(new Bytes(raw)),type:null,sourceStream:false};
    let params;
    try{params=applyBody(__BodyParamsString,raw,[]);}catch{}
    if(params!==undefined)return {raw:params,type:"application/x-www-form-urlencoded;charset=UTF-8",sourceStream:false};
    if(typeof raw==="symbol")throw new TypeError("Cannot convert a Symbol value to a string");
    return {raw:__String(raw),type:"text/plain;charset=UTF-8",sourceStream:false};
  };
  const bodyState = (raw,sourceStream=false) => ({raw,sourceStream,used:false,stream:null});
  const rawBytes = async raw => {
    if (raw == null) return new Uint8Array();
    if (raw instanceof ArrayBuffer) return new Uint8Array(raw.slice(0));
    if (ArrayBuffer.isView(raw)) return new Uint8Array(raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength));
    if (__web.readable(raw)) {
      const reader=applyBody(__ReadableGetReader,raw,[]), chunks=[];let size=0;
      try {while(true){const part=await reader.read();if(part.done)break;if(!__bodyByteChunk(part.value))throw new TypeError("Body stream chunks must be Uint8Array");const bytes=new Bytes(part.value);chunks.push(bytes);size+=bytes.length;}}
      finally {reader.releaseLock();}
      const bytes=new Uint8Array(size);let at=0;for(const part of chunks){bytes.set(part,at);at+=part.length;}return bytes;
    }
    return new TextEncoder().encode(String(raw));
  };
  const body = value => {
    if(value.raw==null)return null;
    if(value.stream)return value.stream;
    value.stream=__web.readable(value.raw)?value.raw:new __FetchReadable({async start(controller){try{controller.enqueue(await rawBytes(value.raw));controller.close();}catch(error){controller.error(error);}}});
    return value.stream;
  };
  // Chrome's Body consumption rejections: a locked stream first, then a used one.
  const usedBody = (value,method,kind) => {if(value.stream?.locked)return new TypeError(`Failed to execute '${method}' on '${kind}': body stream is locked`);if(value.used || value.stream && __web.disturbed(value.stream))return new TypeError(`Failed to execute '${method}' on '${kind}': body stream already read`);return null;};
  const consume = async (value,method,kind) => {const error=usedBody(value,method,kind);if(error)throw error;if(value.raw==null&&!value.stream)return new Uint8Array();value.used=true;return value.stream?rawBytes(value.stream):rawBytes(value.raw);};
  const copyBody = (value,kind) => {if(value.used || value.stream && __web.disturbed(value.stream) || value.stream?.locked)throw new TypeError(`Failed to execute 'clone' on '${kind}': ${kind} body is already used`);if(value.stream || __web.readable(value.raw)){const streams=applyBody(__ReadableTee,body(value),[]);value.stream=streams[0];value.raw=streams[0];return streams[1];}return value.raw;};
  const transferBody = value => {
    if(value.raw==null)return null;
    if(value.used||value.stream&&(__web.disturbed(value.stream)||applyBody(__ReadableLocked,value.stream,[])))throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a Request object that has already been used.");
    const transferred=applyBody(__ReadablePipeThrough,body(value),[new __BodyTransform()]);
    value.used=true;
    return transferred;
  };
  const addContentType = (headers, extracted) => {
    if(!headers.has("content-type")&&extracted.type)headers.set("content-type",extracted.type);
  };
  const bodyMethods = (map,kind) => ({
    async arrayBuffer(){const bytes=await consume(state(map,this).body,"arrayBuffer",kind);return bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength);},
    async bytes(){return consume(state(map,this).body,"bytes",kind);},
    async text(){return __utf8Decode(await consume(state(map,this).body,"text",kind));},
    async json(){return JSON.parse(__utf8Decode(await consume(state(map,this).body,"json",kind)));},
    async blob(){const value=state(map,this);return new Blob([await consume(value.body,"blob",kind)],{type:value.headers.get("content-type") || ""});},
    textStream(){const value=state(map,this).body,error=usedBody(value,"textStream",kind);if(error)throw error;const stream=body(value);value.used=true;const decoder=new TextDecoder(),reader=stream?.getReader();let released=false;const release=()=>{if(reader&&!released){released=true;reader.releaseLock();}};return new __FetchReadable({async pull(controller){try{if(reader){while(true){const part=await reader.read();if(part.done)break;const text=decoder.decode(part.value,{stream:true});if(text){controller.enqueue(text);return;}}}const rest=decoder.decode();if(rest)controller.enqueue(rest);controller.close();release();}catch(error){controller.error(error);release();}},async cancel(reason){try{if(reader)await reader.cancel(reason);}finally{release();}}},{highWaterMark:0});},
    async formData(){
      const value=state(map,this),body=value.body;
      const error=usedBody(body,"formData",kind);if(error)throw error;
      const type=value.headers.get("content-type")||"",essence=__formBody.essence(type),empty=body.raw==null&&!body.stream;
      const done=rows=>__aliasFormData(__makeFormDataRecord(rows));
      if(essence==="application/x-www-form-urlencoded")return done(empty?[]:__formBody.urlencoded(await consume(body,"formData",kind)));
      const boundary=essence==="multipart/form-data"?__formBody.boundaryOf(type):null;
      if(empty||boundary==="")throw new TypeError("Invalid MIME type");
      const bytes=await consume(body,"formData",kind),rows=boundary===null?null:__formBody.multipart(bytes,boundary);
      if(!rows)throw new TypeError("Failed to fetch");
      return done(rows);
    }
  });
  const project = (ctor,map,fields) => {
    for(const field of fields)Object.defineProperty(ctor.prototype,field,{get:({["get "+field](){return state(map,this)[field];}})["get "+field],enumerable:true,configurable:true});
    // Getter functions are extracted from descriptors, preserving nonconstructibility.
    Object.defineProperty(ctor.prototype,"body",{get:Object.getOwnPropertyDescriptor({get body(){return body(state(map,this).body);}},"body").get,enumerable:true,configurable:true});
    Object.defineProperty(ctor.prototype,"bodyUsed",{get:Object.getOwnPropertyDescriptor({get bodyUsed(){const value=state(map,this).body;return value.used||!!(value.stream&&__web.disturbed(value.stream));}},"bodyUsed").get,enumerable:true,configurable:true});
    for(const [name,method] of Object.entries(bodyMethods(map,ctor.name)))Object.defineProperty(ctor.prototype,name,{value:method,writable:true,enumerable:true,configurable:true});
  };
  globalThis.Response = class Response {
    constructor(raw=null, init=undefined){init=init||{};const status=init.status==null?200:Number(init.status);if(!Number.isInteger(status)||status<200||status>599)throw new RangeError("Invalid response status");if(raw!=null&&[204,205,304].includes(status))throw new TypeError("Null body status cannot have a body");const headers=new Headers(init.headers),statusText=String(init.statusText||"");if(/[\r\n]/.test(statusText))throw new TypeError("Invalid status text");const extracted=extractBody(raw);addContentType(headers,extracted);responses.set(this,{body:bodyState(extracted.raw,extracted.sourceStream),status,statusText,headers,ok:status>=200&&status<300,type:"default",url:"",redirected:false});}
    static json(data,init=undefined){const text=JSON.stringify(data);if(text===undefined)throw new TypeError("JSON data is not serializable");const headers=new Headers(init?.headers);if(!headers.has("content-type"))headers.set("content-type","application/json");return new Response(text,{...init,headers});}
    static error(){const response=new Response();Object.assign(state(responses,response),{status:0,statusText:"",ok:false,type:"error"});return response;}
    static redirect(url,status=302){const absolute=new URL(String(url),location.href);if(![301,302,303,307,308].includes(Number(status)))throw new RangeError("Invalid redirect status");return new Response(null,{status:Number(status),headers:{location:absolute.href}});}
    clone(){const value=state(responses,this),copied=copyBody(value.body,"Response");const clone=new Response([204,205,304].includes(value.status)?null:copied,{status:value.status||200,statusText:value.statusText,headers:value.headers});if([204,205,304].includes(value.status))state(responses,clone).body=bodyState(copied);Object.assign(state(responses,clone),{status:value.status,ok:value.ok,type:value.type,url:value.url,redirected:value.redirected});if(value.type!=="default")__setHeadersGuard(clone.headers,"immutable");return clone;}
  };
  project(Response,responses,["status","statusText","headers","ok","type","url","redirected"]);
  globalThis.Request = class Request {
    constructor(input,init=undefined){if(!arguments.length)throw new TypeError("Request requires an input");init=init||{};const previous=requests.get(input),integrity=init.integrity,signal=__web.dependent(init.signal===undefined?previous?.signal??null:init.signal),absolute=new URL(previous?previous.url:String(input),__baseApply(__baseURI,__document,[]));if(absolute.username||absolute.password)throw new TypeError("Request URL cannot include credentials");const requested=String(init.method||previous?.method||"GET");if(!/^[!#$%&'*+.^_`|~0-9a-zA-Z-]+$/.test(requested)||["CONNECT","TRACE","TRACK"].includes(requested.toUpperCase()))throw new TypeError("Invalid request method");const method=["DELETE","GET","HEAD","OPTIONS","POST","PUT"].includes(requested.toUpperCase())?requested.toUpperCase():requested;const supplied=init.body!=null,extracted=supplied?extractBody(init.body):{raw:previous?.body.raw??null,type:null,sourceStream:previous?.body.sourceStream??false};if(extracted.raw!=null&&["GET","HEAD"].includes(method))throw new TypeError("GET and HEAD cannot have bodies");if(init.duplex!==undefined&&__String(init.duplex)!=="half")throw new TypeError("Invalid request duplex");if(supplied&&extracted.sourceStream&&init.duplex===undefined)throw new TypeError("Stream requests require duplex");const headers=new Headers(init.headers||previous?.headers);addContentType(headers,extracted);const mode=init.mode||previous?.mode||"cors",credentials=init.credentials||previous?.credentials||"same-origin",cache=init.cache||previous?.cache||"default",redirect=init.redirect||previous?.redirect||"follow";if(!["cors","no-cors","same-origin"].includes(mode)||!["omit","same-origin","include"].includes(credentials)||!["default","no-store","reload","no-cache","force-cache","only-if-cached"].includes(cache)||!["follow","error","manual"].includes(redirect)||cache==="only-if-cached"&&mode!=="same-origin")throw new TypeError("Invalid request option");if(mode==="no-cors"&&!["GET","HEAD","POST"].includes(method))throw new TypeError("Invalid no-cors request method");__setHeadersGuard(headers,mode==="no-cors"?"request-no-cors":"request");
      const referrerPolicy=__String(init.referrerPolicy??previous?.referrerPolicy??"");
      if(!["","no-referrer","no-referrer-when-downgrade","same-origin","origin","strict-origin","origin-when-cross-origin","strict-origin-when-cross-origin","unsafe-url"].includes(referrerPolicy))throw new TypeError("Invalid referrer policy");
      let referrer=__String(init.referrer??previous?.referrer??"about:client");
      if(referrer!==""&&referrer!=="about:client"){
        const referrerUrl=new URL(referrer,ops.op_document_request_url());
        const documentUrl=new URL(ops.op_document_request_url());
        referrer=referrerUrl.origin===documentUrl.origin?referrerUrl.href:"about:client";
      }
      const keepalive=!!(init.keepalive??previous?.keepalive);
      if(extracted.sourceStream&&(keepalive||mode==="no-cors"))throw new TypeError("Invalid stream request options");
      const raw=supplied?extracted.raw:previous?transferBody(previous.body):null;
      requests.set(this,{url:absolute.href,method,headers,body:bodyState(raw,extracted.sourceStream),mode,credentials,cache,redirect,referrer,referrerPolicy,integrity:__String(integrity!==undefined?integrity:previous?.integrity??""),keepalive,signal,destination:"",duplex:"half",targetAddressSpace:init.targetAddressSpace??previous?.targetAddressSpace??"unknown",isHistoryNavigation:false,isReloadNavigation:false});}
    clone(){const value=state(requests,this),clone=new Request(value.url,{...value,body:copyBody(value.body,"Request")});state(requests,clone).body.sourceStream=value.body.sourceStream;return clone;}
  };
  project(Request,requests,["url","method","headers","mode","credentials","cache","redirect","referrer","referrerPolicy","integrity","keepalive","signal","destination","duplex","targetAddressSpace","isHistoryNavigation","isReloadNavigation"]);
  const __NetworkResponse=Response,__NetworkHeaders=Headers;
  __responseFromNetwork=(raw,options)=>{const filtered=options.type==="opaque"||options.type==="opaqueredirect";const response=new __NetworkResponse(filtered||[204,205,304].includes(options.status)?null:raw,{...options,status:filtered?200:options.status});if(!filtered&&[204,205,304].includes(options.status))state(responses,response).body=bodyState(raw);Object.assign(state(responses,response),filtered?{status:0,statusText:"",ok:false,url:options.type==="opaqueredirect"?options.url:"",redirected:false,type:options.type,headers:new __NetworkHeaders()}:{url:options.url,redirected:options.redirected,type:options.type||"basic"});const item=state(responses,response);__setHeadersGuard(item.headers,"immutable");item.resource=options.resource;return response;};
  __resourceResponse=response=>{const item=state(responses,response);if(!item.resource)throw new TypeError("Not a network response");return item.resource;};
  __requestInit = value => {const item=requests.get(value);return item?{...item,body:item.body.raw,bodyIsStream:item.body.sourceStream}:value;};
}
__web = __webFactory(__core, __G.makeNativeFunction, __boundary);
__G.pendingNativeTimeouts = () => __web.hasPendingTimeouts() ? "1" : "0";
const __FetchReadable=ReadableStream;
const __FetchPromise=Promise,__FetchPromiseRace=Promise.race.bind(Promise),__FetchThen=Function.prototype.call.bind(Promise.prototype.then);
const __ReadableGetReader=ReadableStream.prototype.getReader,__ReadableTee=ReadableStream.prototype.tee;
const __ReadablePipeThrough=ReadableStream.prototype.pipeThrough,__BodyTransform=TransformStream;
const __ReadableLocked=Object.getOwnPropertyDescriptor(ReadableStream.prototype,"locked").get;
// fetch over the tier-1 net stack → a real Response (with real headers, so RSC
// client navigation that reads `res.headers.get('content-type')` works).
"##,
    include_str!("compression_dictionary_fetch.js"),
    r##"
const __fetchFromSource = async (url, init, referrerSource) => {
  const source = ops.op_document_request_source(__document);
  const cookieSite = ops.op_document_cookie_site(__document);
  // Marshal the request (method/headers/body) to the op — a Request object carries them
  // on itself; an init object carries them as fields. Headers may be a Headers instance,
  // an array of pairs, or a plain object.
  const req = (url && typeof url === "object") ? url : null;
  const o = { ...(__requestInit(req) || {}), ...(init || {}) };
  let hdrs = o.headers;
  if (hdrs && typeof hdrs.forEach === "function" && !Array.isArray(hdrs)) {
    const obj = {__proto__:null}; hdrs.forEach((v, k) => { obj[k] = v; }); hdrs = obj;
  } else if (Array.isArray(hdrs)) {
    const obj = {__proto__:null}; for (const [k, v] of hdrs) obj[k] = v; hdrs = obj;
  }
  __rejectManualDictionaryHeader(hdrs);
  const signal=o.signal??null;
  const isAborted=()=>signal!==null&&__baseApply(__AbortSignalAborted,signal,[]);
  const abortReason=()=>__baseApply(__AbortSignalReason,signal,[]);
  if(isAborted())throw abortReason();
  const requestTarget=o.url || __String(url);
  const directive=o.destination==="script"?"script-src-elem":o.destination==="style"?"style-src-elem":o.destination==="image"?"img-src":o.destination==="font"?"font-src":o.destination==="iframe"?"frame-src":"connect-src";
  if(!ops.op_csp_request(__document,requestTarget,directive,o.nonce||""))throw new __exceptionTypeError("Failed to fetch");
  const cancelId=ops.op_fetch_prepare(__document);
  const transport={controller:null,done:false,uploadReader:null};
  let uploadPump=null,uploadError=null,notifyAbort;
  const abortNotice=signal?new __FetchPromise(resolve=>{notifyAbort=resolve;}):null;
  const finish=()=>{if(transport.done)return;transport.done=true;if(signal)__baseApply(__AbortRemove,signal,["abort",onAbort]);};
  const onAbort=()=>{const reason=abortReason();notifyAbort?.(reason);ops.op_fetch_abort(cancelId);if(transport.uploadReader)transport.uploadReader.cancel(reason).catch(()=>{});if(transport.controller)transport.controller.error(reason);finish();};
  if(signal)__baseApply(__AbortAdd,signal,["abort",onAbort,{once:true}]);
  let body = o.body == null ? o._body : o.body,bodyBytes;
  try {
    if(o.bodyIsStream&&new URL(requestTarget).protocol==="http:"){
      const error=new __exceptionTypeError("Streaming requests require HTTP/2 or HTTP/3");
      if(body&&__web.readable(body))body.cancel(error).catch(()=>{});
      throw error;
    }
    if(body!=null&&typeof body!=="string"){
      if(body instanceof ArrayBuffer)bodyBytes=Array.from(new Uint8Array(body));
      else if(ArrayBuffer.isView(body))bodyBytes=Array.from(new Uint8Array(body.buffer,body.byteOffset,body.byteLength));
      else if(typeof body.arrayBuffer==="function")bodyBytes=Array.from(new Uint8Array(await body.arrayBuffer()));
      else if(__web.readable(body)&&o.bodyIsStream){
        const reader=__baseApply(__ReadableGetReader,body,[]);transport.uploadReader=reader;
        ops.op_fetch_upload_start(cancelId);
        uploadPump=(async()=>{try{for(;;){const part=await reader.read();if(isAborted())throw abortReason();if(part.done)break;if(!__bodyByteChunk(part.value))throw new __exceptionTypeError("Request stream chunks must be Uint8Array");for(let at=0;at<part.value.byteLength;at+=65536){const chunk=new Uint8Array(part.value.buffer,part.value.byteOffset+at,Math.min(65536,part.value.byteLength-at));await ops.op_fetch_upload_write(cancelId,chunk);}}ops.op_fetch_upload_finish(cancelId);}catch(error){uploadError=error;ops.op_fetch_cancel(cancelId);}finally{reader.releaseLock();transport.uploadReader=null;}})();
        body=undefined;
      }else if(__web.readable(body)){
        const reader=__baseApply(__ReadableGetReader,body,[]),chunks=[];let size=0;
        try{for(;;){const part=await reader.read();if(isAborted())throw abortReason();if(part.done)break;if(!__bodyByteChunk(part.value))throw new __exceptionTypeError("Request stream chunks must be Uint8Array");const chunk=new Uint8Array(part.value);chunks.push(chunk);size+=chunk.length;}const bytes=new Uint8Array(size);let at=0;for(const part of chunks){bytes.set(part,at);at+=part.length;}bodyBytes=Array.from(bytes);}finally{reader.releaseLock();}
      }else body=__String(body);
      if(bodyBytes)body=undefined;
    }
    if(isAborted())throw abortReason();
  }catch(error){ops.op_fetch_cancel(cancelId);finish();throw error;}
  // Next.js App Router CLIENT navigation (`router.push`/`replace`, e.g. the post-login
  // redirect) fetches the target route's RSC flight with an `RSC` header — a PREFETCH
  // adds `Next-Router-Prefetch`. We don't do in-place RSC soft-nav (it never completes
  // headlessly, so `location`/`history` never advance and a `waitForURL` hangs). Record
  // the navigation target on `__G.rscNav`; the live-session driver re-loads that route as
  // a fresh page (the browser hard-nav equivalent), following the redirect chain hop by
  // hop. Prefetches are ignored.
  try {
    const lc = {};
    for (const k in (hdrs || {})) lc[k.toLowerCase()] = hdrs[k];
    if (lc.rsc && !lc["next-router-prefetch"]) {
      const u = new URL(String((url && url.url) || url), globalThis.location.href);
      if (u.pathname !== globalThis.location.pathname) {
        // Keep the app's own query (e.g. the off-cycle termination flow passes the selected
        // employee as `?employeeIds=`) but drop Next's internal `_rsc` cache-buster — a hard
        // reload carrying `_rsc` returns a flight payload, not HTML.
        u.searchParams.delete("_rsc");
        __G.rscNav = u.pathname + u.search + u.hash;
        ops.op_driver_sync_changed();
      }
    }
  } catch (_e) {}
  const initJson = __stringify({ __proto__:null, method: o.method, headers: hdrs || undefined, author_header_order:o.author_header_order, body, body_bytes:bodyBytes, upload:!!uploadPump, cancel_id:cancelId, stream:!o.destination, cache:o.cache, host_route_fetch:__intrinsicHasOwn(o,"hostRouteFetch")&&o.hostRouteFetch===true,
    referrer:o.referrer,referrerPolicy:o.referrerPolicy,
    mode: o.mode, credentials: o.credentials, redirect:o.redirect, integrity:o.integrity, destination: o.destination, source, referrer_source:referrerSource,
    opaque_origin: ops.op_window_opaque(__document), ...cookieSite, initiator:o.initiator, keepalive:o.keepalive===true?true:undefined, beacon:o.beacon===true?true:undefined,
    blob_key: __String(requestTarget).startsWith("blob:") ? ops.op_blob_url_key(__document) : undefined, csp:ops.op_csp_context(__document), nonce:o.nonce });
  // Count in-flight fetches so the hydration/interaction drain doesn't quiesce while a
  // request is outstanding — otherwise a save POST resolves AFTER the drain gives up
  // (the DOM looks "stable" while waiting) and its success re-render (modal close,
  // redirect) is lost.
  __pendingFetchCount++;
  let r;
  try {
    const request=__boundary.invoke(() => ops.op_fetch(__String(requestTarget), initJson));
    // An event stream (#144) must not hold the page's event loop open.
    if(o.unref)__core.unrefOpPromise(request);
    r = await (abortNotice?__FetchPromiseRace([request,__FetchThen(abortNotice,reason=>{throw reason;})]):request);
  } catch(error) {ops.op_fetch_cancel(cancelId);finish();throw error;} finally {
    __pendingFetchCount = __pendingFetchCount > 0 ? __pendingFetchCount - 1 : 0;
  }
  if(uploadPump){
    if((r.aborted||!r.status||isAborted())&&transport.uploadReader)await transport.uploadReader.cancel(isAborted()?abortReason():new __exceptionTypeError("Failed to fetch")).catch(()=>{});
    await uploadPump;
    if(uploadError&&!isAborted()){ops.op_fetch_cancel(cancelId);finish();throw new __exceptionTypeError("Failed to fetch");}
  }
  if(r.aborted||isAborted()){ops.op_fetch_cancel(cancelId);finish();throw isAborted()?abortReason():new DOMException("The operation was aborted","AbortError");}
  if (!r.status) {ops.op_fetch_cancel(cancelId);finish();const error=new __exceptionTypeError("Failed to fetch");__fetchFailures.set(error,{policyBlocked:r.policy_blocked,hostPolicyBlocked:r.host_policy_blocked,integrityBlocked:r.integrity_blocked,started:!r.policy_blocked,crossOrigin:r.cross_origin,responseReceived:r.response_received});throw error;}
  const crossOrigin = r.cross_origin;
  const responseType = o.redirect==="manual"&&[301,302,303,307,308].includes(r.status)?"opaqueredirect":crossOrigin && (o.mode || "cors") === "no-cors" && !o.destination ? "opaque" : crossOrigin && (o.mode || "cors") === "cors" ? "cors" : "basic";
  const headers = (r.headers || []).filter(([name]) => !["set-cookie", "set-cookie2"].includes(name.toLowerCase()));
  if (r.content_type && !headers.some(([name]) => name.toLowerCase() === "content-type")) headers.push(["content-type",r.content_type]);
  let payload=new Uint8Array(r.body_bytes||[]);
  if(r.stream_id){
    if(responseType==="opaque"||responseType==="opaqueredirect"){
      payload=null;
      (async()=>{try{for(;;){const part=await ops.op_fetch_read(r.stream_id);if(part.done||part.aborted||part.error)break;}}catch{}finally{finish();}})();
    }
    else if([204,205,304].includes(r.status)){ops.op_fetch_cancel(cancelId);finish();payload=new __FetchReadable({type:"bytes",start(controller){controller.close();}});}
    else {
      payload=new __FetchReadable({type:"bytes",start(controller){transport.controller=controller;},async pull(controller){
        try{const read=ops.op_fetch_read(r.stream_id);if(o.unref)__core.unrefOpPromise(read);const part=await read;if(transport.done)return;if(part.aborted||isAborted())throw isAborted()?abortReason():new DOMException("The operation was aborted","AbortError");if(part.error)throw new __exceptionTypeError(part.error);if(part.done){controller.close();finish();}else controller.enqueue(new Uint8Array(part.bytes));}catch(error){controller.error(error);ops.op_fetch_cancel(cancelId);finish();}
      },cancel(){ops.op_fetch_cancel(cancelId);finish();}},{highWaterMark:0});
      ops.op_fetch_watch_body(payload,cancelId);
    }
  }else finish();
  return __responseFromNetwork(payload, {
    status: r.status, statusText:r.status_text, headers, type: responseType, url: r.final_url || __String((url && url.url) || url), redirected: r.redirected,
    resource:{url:r.final_url,status:r.status,ok:r.ok,nosniff:r.nosniff,contentType:r.content_type,headers:r.headers,text:r.body,mutedErrors:!!r.script_errors_muted,originClean:!crossOrigin||o.mode==="cors"},
  });
};
const __FetchRequest=Request;
const __AbortSignalAborted=Object.getOwnPropertyDescriptor(AbortSignal.prototype,"aborted").get;
const __AbortSignalReason=Object.getOwnPropertyDescriptor(AbortSignal.prototype,"reason").get;
const __AbortAdd=EventTarget.prototype.addEventListener,__AbortRemove=EventTarget.prototype.removeEventListener;
__G.shimRouteFetch = (input, init) => {
  const request = new __FetchRequest(input, init);
  return __fetchFromSource(request, {...__requestInit(request), destination:"", hostRouteFetch:true}, ops.op_document_request_url());
};
globalThis.fetch = async (input, init = undefined) => {
  const request = new __FetchRequest(input, init);
  // `navigator.sendBeacon` tags its fetch init with `__beacon`; read it off the
  // raw init before Request normalization drops it (#584), then thread the
  // marker to the net-capture context (keepalive already rides on the Request).
  return __fetchFromSource(request, {...__requestInit(request), destination:"", hostRouteFetch:false, beacon:init&&init.__beacon===true?true:undefined}, ops.op_document_request_url());
};
// V8 clones preserve cycles and built-in types. Supported native keys use a
// private host serializer; no page hook receives their material.
// ArrayBuffer ownership transfers are validated and detached by the native bridge.
{
  const clone=ops.op_surf_structured_clone, owner=globalThis;
  const push=Array.prototype.push, apply=Reflect.apply, iterator=Symbol.iterator, setPrototype=Object.setPrototypeOf;
  const objectLike=value=>value!==null&&(typeof value==="object"||typeof value==="function");
  const cloneContext="Failed to execute 'structuredClone' on 'Window': ";
  const transferContext=cloneContext+"Failed to read the 'transfer' property from 'StructuredSerializeOptions': ";
  const sequence=value=>{
    if(!objectLike(value))throw new __exceptionTypeError(transferContext+"The provided value cannot be converted to a sequence.");
    const method=value[iterator];
    if(typeof method!=="function")throw new __exceptionTypeError(transferContext+"The object must have a callable @@iterator property.");
    const source=apply(method,value,[]);
    if(!objectLike(source))throw new __exceptionTypeError("Invalid transfer iterator");
    const next=source.next;
    if(typeof next!=="function")throw new __exceptionTypeError("Invalid transfer iterator next");
    const result=[];setPrototype(result,null);
    for(;;){
      const step=apply(next,source,[]);
      if(!objectLike(step))throw new __exceptionTypeError("Invalid transfer iterator result");
      if(step.done)return result;
      const entry=step.value;
      if(!objectLike(entry))throw new __exceptionTypeError(transferContext+"Failed to convert value to 'object'.");
      apply(push,result,[entry]);
    }
  };
  globalThis.structuredClone=__documentFunction(({structuredClone(value, options=undefined){
    if(!arguments.length)throw new __exceptionTypeError("A value is required");
    const receiver=this==null?owner:this;
    if(!ops.op_surf_is_window(receiver))throw new __exceptionTypeError("Illegal invocation");
    if(options!=null && !objectLike(options))throw new __exceptionTypeError(cloneContext+"The provided value is not of type 'StructuredSerializeOptions'.");
    const transfer=options?.transfer;
    return clone(value,receiver,transfer===undefined?undefined:sequence(transfer),cloneContext);
  }}).structuredClone,"structuredClone",1);
}
// NOTE: getComputedStyle is provided by the binding's browser_env.js (a jsdom-style
// getComputedStyle the Playwright shim's cssValue/visibility reads). Do NOT redefine
// IT here — ENV_BOOTSTRAP runs AFTER the binding, so an override would clobber the
// real one and break the shim.
//
// Supported viewport and host-preference queries use the same private native
// owner-window evaluator as CSS @media; guest dimension shadows cannot change
// these results. Other legacy media features retain the bounded evaluator below.
{
  const __mediaWindow = globalThis, __mediaTypeError=TypeError, __mediaDOMException=DOMException;
  const apply = Reflect.apply, slice = Array.prototype.slice, __mediaLists = [], __MediaEvent = Event;
  // The rendering update's resize steps, then media query evaluation (HTML "update the
  // rendering"): a window whose viewport changed since the last update gets `resize`, then
  // every watched list that flipped fires `change`, including native appearance changes.
  let __mediaSize = null;
  const __viewportSize = () => {
    try { return [ops.op_live_frame_dimension(globalThis, false, true), ops.op_live_frame_dimension(globalThis, true, true)]; }
    catch { return null; }
  };
  __renderingSteps.push(() => {
    const size = __viewportSize();
    if (!size) return;
    const changed = __mediaSize !== null && (size[0] !== __mediaSize[0] || size[1] !== __mediaSize[1]);
    __mediaSize = size;
    if (changed) {
      try { globalThis.dispatchEvent(new __MediaEvent("resize")); } catch (e) {}
    }
    const lists = apply(slice, __mediaLists, []);
    for (let i = 0; i < lists.length; i++) {
      const list = lists[i];
      if (ops.op_window_media_state(list.owner) !== 2) continue;
      const now = list.matches();
      if (!list.flip(now)) continue;
      let event;
      try { event = new MediaQueryListEvent("change", { media: list.mql.media, matches: now }); }
      catch { event = new __MediaEvent("change"); Object.defineProperties(event, { media: { value: list.mql.media }, matches: { value: now } }); }
      const listeners = apply(slice, list.listeners, []);
      for (let i = 0; i < listeners.length; i++) { try { apply(listeners[i], list.mql, [event]); } catch (e) { ops.op_report_exception(__document, e); } }
    }
  });
  const __mqLen = (tok, basis) => {
    // A CSS length in a media feature → px. Supports px and em/rem (16px root).
    const m = String(tok).match(/([\d.]+)\s*(px|r?em)?/);
    if (!m) return NaN;
    const n = parseFloat(m[1]);
    return m[2] === "em" || m[2] === "rem" ? n * 16 : n;
  };
  const __mqClause = (clause) => {
    if (clause.indexOf("print") >= 0) return false;
    const w = typeof globalThis.innerWidth === "number" ? globalThis.innerWidth : 1280;
    const h = typeof globalThis.innerHeight === "number" ? globalThis.innerHeight : 800;
    let ok = true;
    for (const feat of clause.split(/\band\b/)) {
      let m;
      if ((m = feat.match(/min-width\s*:\s*([^)]+)/)) && w < __mqLen(m[1])) ok = false;
      if ((m = feat.match(/max-width\s*:\s*([^)]+)/)) && w > __mqLen(m[1])) ok = false;
      if ((m = feat.match(/min-height\s*:\s*([^)]+)/)) && h < __mqLen(m[1])) ok = false;
      if ((m = feat.match(/max-height\s*:\s*([^)]+)/)) && h > __mqLen(m[1])) ok = false;
      // Desktop defaults: light scheme, landscape, fine pointer + hover available.
      if (/prefers-color-scheme\s*:\s*dark/.test(feat)) ok = false;
      if (/orientation\s*:\s*portrait/.test(feat) && w >= h) ok = false;
      if (/orientation\s*:\s*landscape/.test(feat) && w < h) ok = false;
      if (/hover\s*:\s*none/.test(feat)) ok = false;
      if (/pointer\s*:\s*coarse/.test(feat)) ok = false;
      if (/any-pointer\s*:\s*coarse/.test(feat)) ok = false;
      // Accessibility features all default OFF in a stock Chrome, so their "active"
      // queries must NOT match (a true here reads as a non-default a11y env — a tell).
      if (/prefers-reduced-motion\s*:\s*reduce/.test(feat)) ok = false;
      if (/prefers-reduced-transparency\s*:\s*reduce/.test(feat)) ok = false;
      if (/prefers-reduced-data\s*:\s*reduce/.test(feat)) ok = false;
      if (/prefers-contrast\s*:\s*(more|less|custom)/.test(feat)) ok = false;
      if (/forced-colors\s*:\s*active/.test(feat)) ok = false;
      if (/inverted-colors\s*:\s*inverted/.test(feat)) ok = false;
    }
    return ok;
  };
  const __evalMedia = (q, owner) => {
    if (/(?:forced-colors|prefers-contrast|prefers-color-scheme|prefers-reduced-motion|prefers-reduced-transparency|(?:any-)?pointer|(?:any-)?hover|\b(?:min-|max-)?(?:width|height)\b|aspect-ratio|orientation)/i.test(String(q || ""))) return ops.op_live_media_match(owner, String(q || ""));
    const query = String(q || "").toLowerCase().trim();
    if (!query || query === "all") return true;
    return query.split(",").some((c) => __mqClause(c.trim()));
  };
  globalThis.matchMedia = ({ matchMedia(q) {
    const owner=this==null?__mediaWindow:this;
    if(!ops.op_surf_is_window(owner))throw new __mediaTypeError("Illegal invocation");
    if(!ops.op_windows_same_origin(owner))throw new __mediaDOMException("Cross-origin Window access","SecurityError");
    const media = String(q == null ? "" : q);
    if(ops.op_window_media_state(owner)===0)return null;
    const listeners = [];
    let handler = null, slot = null, watched = false, last = false;
    const matches = () => ops.op_window_media_state(owner)===2 && __evalMedia(media, owner);
    // A list with a listener joins its window's rendering update (turbo-dom#287 semantics):
    // after the window's `resize`, each list whose `matches` flipped fires `change`.
    const watch = () => {
      if (watched) return;
      watched = true;
      last = matches();
      __mediaLists.push({ __proto__: null, owner, mql, matches, flip(now) { if (now === last) return false; last = now; return true; }, listeners });
    };
    const add = (fn) => { if (typeof fn === "function" && !listeners.includes(fn)) { listeners.push(fn); watch(); } };
    const remove = (fn) => { const i = listeners.indexOf(fn); if (i >= 0) listeners.splice(i, 1); };
    const mql = {
      media,
      get onchange() { return handler; },
      set onchange(fn) {
        handler = typeof fn === "function" ? fn : null;
        // An event handler keeps the listener position of its first assignment.
        if (handler && !slot) { slot = (event) => handler && apply(handler, mql, [event]); listeners.push(slot); watch(); }
      },
      addListener(fn) { add(fn); },
      removeListener(fn) { remove(fn); },
      addEventListener(type, fn) { if (String(type) === "change") add(fn); },
      removeEventListener(type, fn) { if (String(type) === "change") remove(fn); },
      dispatchEvent() { return false; },
    };
    Object.defineProperty(mql, "matches", { get: matches, enumerable: true });
    return mql;
  } }).matchMedia;
}
// FormData — auth/login SDKs (PropelAuth) build credential payloads with it; deno_core
// ships none. A spec-shaped impl over an entry list (append keeps duplicates; set
// replaces; field values stringified, File/Blob passed through).
const __formDataTypeError=TypeError, __formDataApply=Reflect.apply, __formDataFreeze=Object.freeze;
const __formDataSplice=Array.prototype.splice;
const __readFormData=receiver=>{const record=__formDataStates.get(receiver);if(!record)throw new __formDataTypeError("Illegal invocation");return record.entries;};
const __formDataIterator=__webIDLIterator("FormData Iterator",__readFormData,true);
const __formDataValue=(value,filename,hasFilename)=>{
  const blob=__blobStates.get(value),file=__fileStates.get(value);
  if(!blob){if(hasFilename)throw new __formDataTypeError("The third FormData argument requires a Blob");return __fileUSV(value);}
  const provided=hasFilename&&filename!==undefined;
  if(file&&!provided)return value;
  return __createPrivateFile(blob,provided?__fileUSV(filename):"blob",file?file.lastModified:__fileNow());
};
if (typeof globalThis.FormData === "undefined") {
  globalThis.FormData = class FormData {
    constructor(form=undefined,submitter=undefined) {
      const rows=ops.op_form_data_entries(form,submitter,__document);
      try {
        const record=__makeFormDataRecord(rows);__formDataStates.set(this,record);
        if(form!==undefined&&!ops.op_form_data_event(form,__aliasFormData(record)))throw new __formDataTypeError("Native formdata event dispatch failed");
      } finally { ops.op_form_data_finish(form); }
    }
    append(name,value,filename=undefined){const rows=__readFormData(this);if(arguments.length<2)throw new __formDataTypeError("FormData.append requires two arguments");name=__fileUSV(name);value=__formDataValue(value,filename,arguments.length>2);rows[rows.length]=[name,value];}
    set(name,value,filename=undefined){const rows=__readFormData(this);if(arguments.length<2)throw new __formDataTypeError("FormData.set requires two arguments");name=__fileUSV(name);value=__formDataValue(value,filename,arguments.length>2);let first=-1;for(let i=0;i<rows.length;i++)if(rows[i][0]===name){if(first<0){first=i;rows[i]=[name,value];}else{__formDataApply(__formDataSplice,rows,[i,1]);i--;}}if(first<0)rows[rows.length]=[name,value];}
    get(name){const rows=__readFormData(this);if(arguments.length<1)throw new __formDataTypeError("FormData.get requires an argument");name=__fileUSV(name);for(let i=0;i<rows.length;i++)if(rows[i][0]===name)return rows[i][1];return null;}
    getAll(name){const rows=__readFormData(this);if(arguments.length<1)throw new __formDataTypeError("FormData.getAll requires an argument");name=__fileUSV(name);const out=[];for(let i=0;i<rows.length;i++)if(rows[i][0]===name)out[out.length]=rows[i][1];return out;}
    has(name){const rows=__readFormData(this);if(arguments.length<1)throw new __formDataTypeError("FormData.has requires an argument");name=__fileUSV(name);for(let i=0;i<rows.length;i++)if(rows[i][0]===name)return true;return false;}
    delete(name){const rows=__readFormData(this);if(arguments.length<1)throw new __formDataTypeError("FormData.delete requires an argument");name=__fileUSV(name);for(let i=rows.length-1;i>=0;i--)if(rows[i][0]===name)__formDataApply(__formDataSplice,rows,[i,1]);}
    forEach(callback,thisArg=undefined){const rows=__readFormData(this);if(typeof callback!=="function")throw new __formDataTypeError("FormData.forEach requires a function");for(let i=0;i<rows.length;i++)__formDataApply(callback,thisArg,[rows[i][1],rows[i][0],this]);}
    keys(){return __formDataIterator(this,"key");}
    values(){return __formDataIterator(this,"value");}
    entries(){return __formDataIterator(this,"entry");}
    [Symbol.iterator](){return __formDataIterator(this,"entry");}
  };
  Object.defineProperty(FormData.prototype,Symbol.toStringTag,{value:"FormData",configurable:true});
  for(const key of ["append","set","get","getAll","has","delete","forEach","keys","values","entries"])Object.defineProperty(FormData.prototype,key,{...Object.getOwnPropertyDescriptor(FormData.prototype,key),enumerable:true});
  const descriptors=Object.getOwnPropertyDescriptors(FormData.prototype);
  for(const key of ["constructor","append","delete","get","getAll","has","set","entries","forEach","keys","values"])delete FormData.prototype[key];
  for(const key of ["append","delete","get","getAll","has","set","entries","forEach","keys","values","constructor"])Object.defineProperty(FormData.prototype,key,descriptors[key]);
  delete FormData.prototype[Symbol.iterator];
  Object.defineProperty(FormData.prototype,Symbol.iterator,{value:FormData.prototype.entries,writable:true,configurable:true});
}
const __capturedFormDataPrototype=globalThis.FormData.prototype;
const __makeFormDataRecord=rows=>{const entries=[];for(let i=0;i<rows.length;i++)entries[entries.length]=[__fileUSV(rows[i][0]),__formDataValue(rows[i][1],undefined,false)];return {entries};};
const __aliasFormData=record=>{const wrapper=__recordCreate(__capturedFormDataPrototype);__formDataStates.set(wrapper,record);return wrapper;};
// Body#formData() as Blink parses it (body.cc, multipart_parser.cc): the MIME
// essence picks the parser; a multipart type with no valid boundary rejects
// "Invalid MIME type" before the body is read; a body that does not parse
// rejects "Failed to fetch". Bytes are decoded here, so page-patched
// TextDecoder, URLSearchParams or FormData methods never see the parse.
const __formBody = (() => {
  const fromCode = String.fromCharCode, lower = String.prototype.toLowerCase, apply = Reflect.apply;
  const own = Object.hasOwn;
  // UTF-8 per the Encoding Standard: maximal subparts become U+FFFD, or fail when fatal.
  const utf8 = (bytes, start, end, fatal) => {
    let text = "", index = start;
    while (index < end) {
      const lead = bytes[index++];
      if (lead < 0x80) { text += fromCode(lead); continue; }
      let need = 0, point = 0, low = 0x80, high = 0xbf;
      if (lead >= 0xc2 && lead <= 0xdf) { need = 1; point = lead & 0x1f; }
      else if (lead >= 0xe0 && lead <= 0xef) { need = 2; point = lead & 0x0f; if (lead === 0xe0) low = 0xa0; if (lead === 0xed) high = 0x9f; }
      else if (lead >= 0xf0 && lead <= 0xf4) { need = 3; point = lead & 0x07; if (lead === 0xf0) low = 0x90; if (lead === 0xf4) high = 0x8f; }
      else { if (fatal) return null; text += "�"; continue; }
      let bad = false;
      for (let seen = 0; seen < need; seen++) {
        const next = bytes[index];
        if (index >= end || next < low || next > high) { bad = true; break; }
        low = 0x80; high = 0xbf; point = point << 6 | next & 0x3f; index++;
      }
      if (bad) { if (fatal) return null; text += "�"; continue; }
      if (point > 0xffff) { point -= 0x10000; text += fromCode(0xd800 + (point >> 10), 0xdc00 + (point & 0x3ff)); }
      else text += fromCode(point);
    }
    return text;
  };
  const isWhite = code => code === 0x20 || code === 0x09;
  const tokenChar = code => code > 0x20 && code < 0x7f && "()<>@,;:\\\"/[]?={}".indexOf(fromCode(code)) < 0;
  // A header value's `token *( ";" name "=" ( token / quoted-string ) )`, whitespace
  // allowed around each symbol; a comma ends the value. Null when malformed.
  const parameters = (text, at) => {
    const values = { __proto__: null }, length = text.length;
    const skip = () => { while (at < length && isWhite(text.charCodeAt(at))) at++; };
    const token = () => { const start = at; while (at < length && tokenChar(text.charCodeAt(at))) at++; return text.slice(start, at); };
    for (;;) {
      skip();
      if (at >= length || text[at] === ",") return values;
      if (text[at] !== ";") return null;
      at++; skip();
      const name = apply(lower, token(), []);
      if (!name) return null;
      skip();
      if (text[at] !== "=") return null;
      at++; skip();
      let value = "";
      if (text[at] === "\"") {
        at++;
        for (;;) {
          if (at >= length) return null;
          const character = text[at++];
          if (character === "\"") break;
          if (character === "\\") { if (at >= length) return null; value += text[at++]; } else value += character;
        }
      } else if (!(value = token())) return null;
      values[name] = value;
    }
  };
  // `type/subtype` (or a lone token for Content-Disposition) and its parameters.
  const headerValue = (text, slash) => {
    let at = 0;
    while (at < text.length && isWhite(text.charCodeAt(at))) at++;
    const start = at;
    while (at < text.length && tokenChar(text.charCodeAt(at))) at++;
    if (at === start) return null;
    if (slash) {
      if (text[at] !== "/") return null;
      const sub = ++at;
      while (at < text.length && tokenChar(text.charCodeAt(at))) at++;
      if (at === sub) return null;
    }
    const params = parameters(text, at);
    return params && { type: text.slice(start, at), params };
  };
  // The MIME type essence the parser choice reads: lowercased, up to ";", "," or whitespace.
  const essence = type => {
    let at = 0;
    while (at < type.length && (isWhite(type.charCodeAt(at)) || type[at] === "\r" || type[at] === "\n")) at++;
    let end = at;
    while (end < type.length && ";, \t\r\n".indexOf(type[end]) < 0) end++;
    return apply(lower, type.slice(at, end), []);
  };
  const boundaryOf = type => {
    const parsed = headerValue(type, true);
    return parsed && own(parsed.params, "boundary") ? parsed.params.boundary : "";
  };
  const find = (bytes, needle, from) => {
    const last = bytes.length - needle.length;
    outer: for (let index = from; index <= last; index++) {
      for (let offset = 0; offset < needle.length; offset++) if (bytes[index + offset] !== needle[offset]) continue outer;
      return index;
    }
    return -1;
  };
  const ascii = text => { const out = []; for (let index = 0; index < text.length; index++) out[index] = text.charCodeAt(index) & 0xff; return out; };
  // Part headers: CRLF or LF lines, folded continuations, first occurrence wins.
  const partHeaders = text => {
    const lines = [], headers = { __proto__: null };
    let start = 0;
    for (let index = 0; index <= text.length; index++) {
      if (index < text.length && text[index] !== "\n") continue;
      let line = text.slice(start, index);
      if (line.length && line[line.length - 1] === "\r") line = line.slice(0, -1);
      start = index + 1;
      if (lines.length && line.length && isWhite(line.charCodeAt(0))) lines[lines.length - 1] += " " + line;
      else lines[lines.length] = line;
    }
    for (let index = 0; index < lines.length; index++) {
      const line = lines[index], colon = line.indexOf(":");
      if (colon < 0) continue;
      let name = line.slice(0, colon), value = line.slice(colon + 1);
      let from = 0, to = name.length;
      while (from < to && isWhite(name.charCodeAt(from))) from++;
      while (to > from && isWhite(name.charCodeAt(to - 1))) to--;
      name = apply(lower, name.slice(from, to), []);
      from = 0; to = value.length;
      while (from < to && isWhite(value.charCodeAt(from))) from++;
      while (to > from && isWhite(value.charCodeAt(to - 1))) to--;
      if (name && !own(headers, name)) headers[name] = value.slice(from, to);
    }
    return headers;
  };
  // One part into a [name, value] row, or null when it does not form an entry.
  const part = (bytes, headerStart, headerEnd, bodyStart, bodyEnd, now) => {
    const text = utf8(bytes, headerStart, headerEnd, true);
    if (text === null) return null;
    const headers = partHeaders(text);
    if (!own(headers, "content-disposition")) return null;
    const disposition = headerValue(headers["content-disposition"], false);
    if (!disposition || disposition.type !== "form-data" || !own(disposition.params, "name")) return null;
    const name = disposition.params.name;
    if (!own(disposition.params, "filename")) {
      const value = utf8(bytes, bodyStart, bodyEnd, true);
      return value === null ? null : [name, value];
    }
    const type = own(headers, "content-type") ? headers["content-type"] : "text/plain";
    const blob = { bytes: bytes.slice(bodyStart, bodyEnd), type };
    return [name, __createPrivateFile(blob, disposition.params.filename, now)];
  };
  const multipart = (bytes, boundary) => {
    const dash = ascii("--" + boundary), delimiter = ascii("\r\n--" + boundary), rows = [];
    let at = find(bytes, dash, 0) === 0 ? dash.length : find(bytes, delimiter, 0);
    if (at < 0) return null;
    if (at !== dash.length) at += delimiter.length;
    const now = __fileNow();
    for (;;) {
      if (bytes[at] === 0x2d && bytes[at + 1] === 0x2d) {
        at += 2;
        while (at < bytes.length && isWhite(bytes[at])) at++;
        return at === bytes.length || bytes[at] === 0x0d && bytes[at + 1] === 0x0a ? rows : null;
      }
      while (at < bytes.length && isWhite(bytes[at])) at++;
      if (bytes[at] !== 0x0d || bytes[at + 1] !== 0x0a) return null;
      at += 2;
      let headerEnd, bodyStart;
      if (bytes[at] === 0x0d && bytes[at + 1] === 0x0a) { headerEnd = at; bodyStart = at + 2; }
      else {
        headerEnd = find(bytes, [0x0d, 0x0a, 0x0d, 0x0a], at);
        if (headerEnd < 0) return null;
        bodyStart = headerEnd + 4;
      }
      const bodyEnd = find(bytes, delimiter, bodyStart);
      if (bodyEnd < 0) return null;
      const row = part(bytes, at, headerEnd, bodyStart, bodyEnd, now);
      if (!row) return null;
      rows[rows.length] = row;
      at = bodyEnd + delimiter.length;
    }
  };
  // application/x-www-form-urlencoded parsing over bytes (URL Standard).
  const hex = code => code >= 0x30 && code <= 0x39 ? code - 0x30 : (code | 0x20) >= 0x61 && (code | 0x20) <= 0x66 ? (code | 0x20) - 0x57 : -1;
  const decodeComponent = (bytes, start, end) => {
    const out = [];
    for (let index = start; index < end; index++) {
      const code = bytes[index];
      if (code === 0x2b) out[out.length] = 0x20;
      else if (code === 0x25 && index + 2 < end && hex(bytes[index + 1]) >= 0 && hex(bytes[index + 2]) >= 0) {
        out[out.length] = hex(bytes[index + 1]) * 16 + hex(bytes[index + 2]);
        index += 2;
      } else out[out.length] = code;
    }
    return utf8(out, 0, out.length, false);
  };
  const urlencoded = bytes => {
    const rows = [];
    let start = 0;
    for (let index = 0; index <= bytes.length; index++) {
      if (index < bytes.length && bytes[index] !== 0x26) continue;
      if (index > start) {
        let equals = start;
        while (equals < index && bytes[equals] !== 0x3d) equals++;
        rows[rows.length] = [decodeComponent(bytes, start, equals), equals < index ? decodeComponent(bytes, equals + 1, index) : ""];
      }
      start = index + 1;
    }
    return rows;
  };
  return { essence, boundaryOf, multipart, urlencoded };
})();
// Blob / File / FileReader — analytics + upload code (PostHog, file inputs) reference
// these during hydration; deno_core ships none ("File is not defined" aborts PostHog
// init). Private byte buffers preserve binary Blob/File parts and authentic brands
// across same-origin realms; BodyInit reads this native private state directly.
let __readBlobBytes = null;
if (typeof globalThis.Blob === "undefined") {
  const blobs = __blobStates;
  const blobBuffer = ArrayBuffer, blobView = ArrayBuffer.isView, blobBytes = Uint8Array;
  const blobEncode = ops.op_text_encode;
  const blobString = String, blobApply = Reflect.apply, blobSet = Uint8Array.prototype.set;
  const blobLower = String.prototype.toLowerCase, blobIterator = Symbol.iterator;
  const read = receiver => {const value=blobs.get(receiver);if(!value)throw new TypeError("Illegal invocation");return value;};
  __readBlobBytes = receiver => read(receiver).bytes;
  globalThis.Blob = class Blob {
    constructor(parts = [], options = {}) {
      if(parts==null || typeof parts[blobIterator]!=="function")throw new TypeError("Blob parts must be iterable");
      const chunks=[];let size=0;
      for(const part of parts){let bytes;if(blobs.has(part))bytes=read(part).bytes;else if(part instanceof blobBuffer)bytes=new blobBytes(part);else if(blobView(part))bytes=new blobBytes(part.buffer,part.byteOffset,part.byteLength);else bytes=blobEncode(blobString(part));chunks[chunks.length]=bytes;size+=bytes.length;}
      const bytes=new blobBytes(size);let at=0;for(let i=0;i<chunks.length;i++){const chunk=chunks[i];blobApply(blobSet,bytes,[chunk,at]);at+=chunk.length;}
      const type=blobString(options.type||"");blobs.set(this,{bytes,type:/[^\x20-\x7E]/.test(type)?"":blobApply(blobLower,type,[])});
    }
    get size(){return read(this).bytes.length;}
    get type(){return read(this).type;}
    async arrayBuffer(){return read(this).bytes.slice().buffer;}
    slice(start=0,end=undefined,type=""){const value=read(this),size=value.bytes.length;start=Number(start)||0;end=end===undefined?size:Number(end)||0;start=start<0?Math.max(size+start,0):Math.min(start,size);end=end<0?Math.max(size+end,0):Math.min(end,size);return new Blob([value.bytes.slice(start,Math.max(start,end))],{type});}
    stream(){const bytes=read(this).bytes.slice();return new ReadableStream({start(controller){controller.enqueue(bytes);controller.close();}});}
    async text(){return __utf8Decode(read(this).bytes);}
    async bytes(){return read(this).bytes.slice();}
  };
  for(const name of ["size","type","arrayBuffer","slice","stream","text","bytes"])Object.defineProperty(Blob.prototype,name,{...Object.getOwnPropertyDescriptor(Blob.prototype,name),enumerable:true});
  const constructor=Object.getOwnPropertyDescriptor(Blob.prototype,"constructor");delete Blob.prototype.constructor;Object.defineProperty(Blob.prototype,"constructor",constructor);
  Object.defineProperty(Blob.prototype,Symbol.toStringTag,{value:"Blob",configurable:true});
}
const __fileStates=__interfaceMap("File");
const __fileTypeError=TypeError, __fileNumber=Number, __fileTrunc=Math.trunc;
const __fileDate=Date, __fileNow=Date.now, __fileBigInt=BigInt, __fileInt64=BigInt.asIntN, __fileBytes=Uint8Array;
const __fileApply=Reflect.apply, __fileToWellFormed=String.prototype.toWellFormed;
const __fileUSV=value=>{if(typeof value==="symbol")throw new __fileTypeError("Cannot convert a Symbol value to a string");return __fileApply(__fileToWellFormed,__String(value),[]);};
const __readFile=receiver=>{const record=__fileStates.get(receiver);if(!record)throw new __fileTypeError("Illegal invocation");return record;};
if (typeof globalThis.File === "undefined") {
  globalThis.File = class File extends globalThis.Blob {
    constructor(parts, name, opts = {}) {
      if(arguments.length<2)throw new __fileTypeError("File requires two arguments");
      opts=opts==null?{}:opts;
      const filename=__fileUSV(name), modified=opts.lastModified;
      const number=modified===undefined?__fileNow():+modified;
      const lastModified=number!==number||number===Infinity||number===-Infinity?0:__fileNumber(__fileInt64(64,__fileBigInt(__fileTrunc(number))));
      super(parts, opts);
      __fileStates.set(this,{name:filename,lastModified});
    }
    get name(){return __readFile(this).name;}
    get lastModified(){return __readFile(this).lastModified;}
    get lastModifiedDate(){return new __fileDate(__readFile(this).lastModified);}
    get webkitRelativePath(){__readFile(this);return "";}
  };
  for(const key of ["name","lastModified","lastModifiedDate","webkitRelativePath"])Object.defineProperty(File.prototype,key,{...Object.getOwnPropertyDescriptor(File.prototype,key),enumerable:true});
  const constructor=Object.getOwnPropertyDescriptor(File.prototype,"constructor");delete File.prototype.constructor;Object.defineProperty(File.prototype,"constructor",constructor);
  Object.defineProperty(File.prototype,Symbol.toStringTag,{value:"File",configurable:true});
}
const __capturedFile=globalThis.File, __capturedFilePrototype=__capturedFile.prototype;
const __cloneBlob=globalThis.Blob;
ops.op_set_host_capabilities({restoreBlob:(bytes,type,name,lastModified)=>name===null?new __cloneBlob([bytes],{type}):__createPrivateFile({bytes,type},name,lastModified)});
const __createPrivateFile=(blob,name,lastModified)=>{const file=__recordCreate(__capturedFilePrototype);__blobStates.set(file,{bytes:blob.bytes,type:blob.type});__fileStates.set(file,{name,lastModified});return file;};
const __snapshotFormValue=value=>{
  const file=__fileStates.get(value);
  if(file)return __formDataFreeze({kind:"file",value,name:file.name});
  const form=__formDataStates.get(value);
  if(!form)return null;
  const rows=[];for(let i=0;i<form.entries.length;i++){const entry=form.entries[i];rows[rows.length]=__formDataFreeze([entry[0],entry[1]]);}
  return __formDataFreeze({kind:"formdata",entries:__formDataFreeze(rows)});
};
ops.op_set_host_capabilities({
  snapshotFormValue:__snapshotFormValue,
  createSubmissionFormData:(rows,charsetIndices,encoding)=>{
    const record=__makeFormDataRecord(rows);
    for(let i=0;i<charsetIndices.length;i++){const index=charsetIndices[i];if(index>=0&&index<record.entries.length)record.entries[index][1]=encoding;}
    return __aliasFormData(record);
  },
  snapshotFormFileName:receiver=>{const file=__fileStates.get(receiver);return file&&__blobStates.has(receiver)?file.name:null;},
  createEmptyFormFile:()=>__createPrivateFile({bytes:new __fileBytes(),type:"application/octet-stream"},"",__fileNow()),
  snapshotFormFile:receiver=>{const file=__fileStates.get(receiver),blob=__blobStates.get(receiver);return file&&blob?{name:file.name,lastModified:file.lastModified,type:blob.type,bytes:new __fileBytes(blob.bytes)}:null;}
});
// The canonical binding owns native custom-element construction, registry state
// and lifecycle reactions in every Window realm.
// (CSSStyleSheet, document.adoptedStyleSheets, and the HTML*Element constructor
// family are all provided by the turbo-dom-browser-env binding.)
// MessagePort / MessageChannel — real classes (not object-literal stubs), so `port instanceof
// MessagePort` holds and `port.addEventListener('message', fn)` works, not just `onmessage=`
// (Chrome shape; the object-literal stub was a brand/instanceof tell). React 18's scheduler
// drains its queue by posting to a MessagePort and running the peer's onmessage; google's SERP/
// homepage use the same `new MessageChannel; port1.onmessage=…; port2.postMessage(0)` next-tick
// idiom — delivery routes through the virtual timer queue (setTimeout 0) so the hydration/
// interaction pump drains it. Setting `onmessage` implies `start()` (Chrome); the addEventListener
// path queues until start().
// MessageEvent — a REAL constructor (the binding ships only a hollow `function(){}`
// stub, so `new MessageEvent('message',{data}).data` was undefined). Our postMessage / port /
// BroadcastChannel dispatch build events via this so `ev instanceof MessageEvent` holds and the
// event carries data/origin/source/ports like Chrome. Defined before the ports that use it.
const __messageEventState = __interfaceMap("MessageEvent");
// Assigned by user_activation.js: snapshot construction and the UserActivation brand.
let __userActivationSnapshot = null, __userActivationBrand = null;
const __messageState = event => {
  const state = __messageEventState.get(event);
  if (!state) throw new TypeError("Illegal invocation");
  return state;
};
const __messageString = value => {
  if (typeof value === "symbol") throw new TypeError("Cannot convert a Symbol to a string");
  return String(value);
};
globalThis.MessageEvent = class MessageEvent extends Event {
  constructor(type, init = undefined) {
    if (!arguments.length) throw new TypeError("MessageEvent requires a type");
    super(type, init);
    init = init || {};
    __messageEventState.set(this, {
      data: init.data === undefined ? null : init.data,
      origin: init.origin === undefined ? "" : __messageString(init.origin),
      lastEventId: init.lastEventId === undefined ? "" : __messageString(init.lastEventId),
      source: init.source == null ? null : init.source,
      ports: Object.freeze(init.ports === undefined ? [] : Array.from(init.ports)),
      userActivation: null,
    });
    const userActivation = init.userActivation;
    if (userActivation !== undefined && userActivation !== null) {
      if (!__userActivationBrand(userActivation))
        throw new TypeError("Failed to construct 'MessageEvent': Failed to read the 'userActivation' property from 'MessageEventInit': Failed to convert value to 'UserActivation'.");
      __messageEventState.get(this).userActivation = userActivation;
    }
  }
  get data() { return __messageState(this).data; }
  get origin() { return __messageState(this).origin; }
  get lastEventId() { return __messageState(this).lastEventId; }
  get source() { return __messageState(this).source; }
  get ports() { return __messageState(this).ports; }
  get userActivation() { return __messageState(this).userActivation; }
  initMessageEvent(type, bubbles = false, cancelable = false, data = null, origin = "", lastEventId = "", source = null, ports = []) {
    const state = __messageState(this);
    if (!arguments.length) throw new TypeError("A type is required");
    if (this.eventPhase !== Event.NONE) return;
    Event.prototype.initEvent.call(this, type, bubbles, cancelable);
    state.data = data; state.origin = __messageString(origin); state.lastEventId = __messageString(lastEventId);
    state.source = source; state.ports = Object.freeze(Array.from(ports));
  }
};
for (const name of ["data", "origin", "lastEventId", "source", "ports", "userActivation", "initMessageEvent"]) {
  const descriptor = Object.getOwnPropertyDescriptor(MessageEvent.prototype, name);
  Object.defineProperty(MessageEvent.prototype, name, {...descriptor, enumerable: true});
}
Object.defineProperty(MessageEvent.prototype, Symbol.toStringTag, {value: "MessageEvent", configurable: true});
const __errorEventState = __interfaceMap("ErrorEvent");
const __errorEventRecord = event => {
  const state = __errorEventState.get(event);
  if (!state) throw new TypeError("Illegal invocation");
  return state;
};
globalThis.ErrorEvent = class ErrorEvent extends Event {
  constructor(type, init = undefined) {
    if (!arguments.length) throw new TypeError("ErrorEvent requires a type");
    super(type, init);
    init = init || {};
    __errorEventState.set(this, {
      message: init.message === undefined ? "" : __messageString(init.message),
      filename: init.filename === undefined ? "" : __messageString(init.filename),
      lineno: init.lineno === undefined ? 0 : (+init.lineno) >>> 0,
      colno: init.colno === undefined ? 0 : (+init.colno) >>> 0,
      error: init.error === undefined ? null : init.error,
    });
  }
  get message() {return __errorEventRecord(this).message;}
  get filename() {return __errorEventRecord(this).filename;}
  get lineno() {return __errorEventRecord(this).lineno;}
  get colno() {return __errorEventRecord(this).colno;}
  get error() {return __errorEventRecord(this).error;}
};
for (const name of ["message", "filename", "lineno", "colno", "error"]) {
  const descriptor = Object.getOwnPropertyDescriptor(ErrorEvent.prototype, name);
  Object.defineProperty(ErrorEvent.prototype, name, {...descriptor, enumerable:true});
}
Object.defineProperty(ErrorEvent.prototype, Symbol.toStringTag, {value:"ErrorEvent", configurable:true});
globalThis.addEventListener("error", event => {
  if (!event.isTrusted) return;
  // Classic reporters use this runtime's event; native listener exceptions keep
  // the producer's captured event brand and require its original accessors.
  const record = __errorEventState.get(event);
  const error = record ? record.error : __pageErrorApply(__pageErrorRead.error,event,[]);
  const message = record ? record.message : __pageErrorApply(__pageErrorRead.message,event,[]);
  ops.op_page_diagnostic(__document,{event:"pageerror",name:String(error?.name || "Error"),message:String(error?.message || message),stack:String(error?.stack || "")});
});
// PromiseRejectionEvent and the Window promise-rejection tracker (turbo-surf#103).
// deno_core's V8 reject callback hands over unhandled rejections after the microtask
// checkpoint; like Chrome, each report is a task queued behind the timers already
// due, and a handler attached after the report queues rejectionhandled.
const __rejectionEventState = __interfaceMap("PromiseRejectionEvent");
const __rejectionEventRecord = event => {
  const state = __rejectionEventState.get(event);
  if (!state) throw new TypeError("Illegal invocation");
  return state;
};
globalThis.PromiseRejectionEvent = class PromiseRejectionEvent extends Event {
  constructor(type, init) {
    if (arguments.length < 2) throw new TypeError("Failed to construct 'PromiseRejectionEvent': 2 arguments required, but only " + arguments.length + " present.");
    if (init === null || (typeof init !== "object" && typeof init !== "function")) throw new TypeError("Failed to construct 'PromiseRejectionEvent': The provided value is not of type 'PromiseRejectionEventInit'.");
    const promise = init.promise;
    if (promise === undefined) throw new TypeError("Failed to construct 'PromiseRejectionEvent': Failed to read the 'promise' property from 'PromiseRejectionEventInit': Required member is undefined.");
    super(type, init);
    __rejectionEventState.set(this, {promise, reason: init.reason});
  }
  get promise() {return __rejectionEventRecord(this).promise;}
  get reason() {return __rejectionEventRecord(this).reason;}
};
for (const name of ["promise", "reason"]) {
  const descriptor = Object.getOwnPropertyDescriptor(PromiseRejectionEvent.prototype, name);
  Object.defineProperty(PromiseRejectionEvent.prototype, name, {...descriptor, enumerable:true});
}
Object.defineProperty(PromiseRejectionEvent.prototype, Symbol.toStringTag, {value:"PromiseRejectionEvent", configurable:true});
{
  const hostRejectionEvent = PromiseRejectionEvent;
  const hostConsole = globalThis.console;
  const consoleError = hostConsole && hostConsole.error;
  // Reported, not-canceled rejections that may still be handled (Chrome's outstanding set).
  const outstanding = new WeakSet();
  // Drained by deno_core but not yet dispatched: a handler attached meanwhile cancels it.
  const queued = new WeakSet();
  const handledBeforeReport = new WeakSet();
  // Captured natives: this realm's handlers run AFTER page JS, which may have replaced
  // WeakSet.prototype.{add,has,delete} with throwers (turbo-surf#87 / turbo-dom#172).
  const weakSetAdd = WeakSet.prototype.add, weakSetHas = WeakSet.prototype.has, weakSetDelete = WeakSet.prototype.delete;
  const wsAdd = (set, value) => __intrinsicApply(weakSetAdd, set, [value]);
  const wsHas = (set, value) => __intrinsicApply(weakSetHas, set, [value]);
  const wsDelete = (set, value) => __intrinsicApply(weakSetDelete, set, [value]);
  const fire = (type, promise, reason, cancelable) => {
    // A null-prototype init: page getters on Object.prototype never run here.
    const event = new hostRejectionEvent(type, {__proto__: null, promise, reason, cancelable, bubbles: false, composed: false});
    ops.op_event_trust(event, -1);
    ops.op_dispatch_host_event(event, globalThis);
    return event;
  };
  const task = fn => __queueTimerTask(fn, __timerDue(0, 0, false), ops.op_task_sequence());
  const realm = {
    __proto__: null,
    unhandled(promise, reason) {
      wsAdd(queued, promise);
      task(() => {
        wsDelete(queued, promise);
        if (wsHas(handledBeforeReport, promise)) {
          wsDelete(handledBeforeReport, promise);
          return;
        }
        const event = fire("unhandledrejection", promise, reason, true);
        // HTML: the promise joins the outstanding set either way (a later handler
        // still queues rejectionhandled, as in Chrome 156); preventDefault() only
        // suppresses the console report.
        wsAdd(outstanding, promise);
        if (event.defaultPrevented) return;
        if (typeof consoleError === "function") {
          try { Reflect.apply(consoleError, hostConsole, ["Uncaught (in promise)", reason]); } catch (_error) {}
        }
      });
    },
    handled(promise, reason) {
      if (wsHas(queued, promise)) {
        wsAdd(handledBeforeReport, promise);
        return;
      }
      if (!wsHas(outstanding, promise)) return;
      wsDelete(outstanding, promise);
      task(() => fire("rejectionhandled", promise, reason, false));
    },
  };
  // deno_core's tracker is isolate-wide and frame contexts share this private core;
  // the host routes each report to the realm that created the promise.
  // Only the main realm installs the shared handlers: a frame-realm closure held by
  // the core would keep a retired frame alive.
  ops.op_register_rejection_realm(realm);
  if (!__G.isFrame && !__G.isAuxiliary) {
    // Routed reports are handled here (the event, never a fatal event-loop error);
    // one no realm takes keeps deno_core's default reporting.
    __core.setUnhandledPromiseRejectionHandler((promise, reason) => ops.op_route_promise_rejection(promise, reason, false));
    __core.setHandledPromiseRejectionHandler((promise, reason) => ops.op_route_promise_rejection(promise, reason, true));
  }
}
"##,
    include_str!("message_ports.js"),
    r##"
const __streamTransferFactory =
"##,
    include_str!("stream_transfers.js"),
    r##"
{
  const apply=Reflect.apply, get=Object.getOwnPropertyDescriptor;
  const channel=MessageChannel, cp=channel.prototype;
  const first=get(cp,"port1").get, second=get(cp,"port2").get;
  const close=MessagePort.prototype.close;
  const start=MessagePort.prototype.start, listen=EventTarget.prototype.addEventListener;
  const data=get(MessageEvent.prototype,"data").get;
  const api=__web.transferBackend(), Exception=DOMException;
  api.channel=()=>{const pair=new channel();return [apply(first,pair,[]),apply(second,pair,[])];};
  // Internal chunks skip the public method: their errors carry the stream context.
  api.post=(port,value)=>ops.op_port_post_message(port,value,undefined,false,false);
  api.close=port=>apply(close,port,[]);
  api.listen=(port,receive,error)=>{
    apply(listen,port,["message",event=>receive(apply(data,event,[]))]);
    apply(listen,port,["messageerror",()=>error(new Exception("Stream chunk could not be cloned","DataCloneError"))]);
    apply(start,port,[]);
  };
  const bridge=__streamTransferFactory(api);
  const validate=bridge.validate, prepare=bridge.prepare, commit=bridge.commit;
  const abandon=bridge.abandon, restore=bridge.restore;
  ops.op_stream_transfer_install((mode,a,b,c)=>{
    if(mode===0)return validate(a);
    if(mode===1)return prepare(a);
    if(mode===2)return commit(a,b);
    if(mode===3)return restore(a,b,c);
    if(mode===4)return abandon(a);
  });
}

// window.postMessage — deliver a `message` event to THIS realm's window listeners
// (async, via the timer queue so the hydration/interaction drain processes it). Real
// same-window `postMessage(msg)` fires `message` handlers with `{data, origin, source}`
// where `origin` is the sender's (i.e. our) origin. This is load-bearing for the
// reCAPTCHA/BotGuard host protocol: after the VM installs the grecaptcha API it drives
// its own scheduler by posting to the window and running work in the `message` handler —
// a bare `postMessage(...)` call (window.postMessage) with no shim throws
// "postMessage is not a function" and aborts the VM before any token path runs. The
// binding supplies window `addEventListener`/`dispatchEvent`; we only add the
// poster. MessageEvent is a bare stub here, so build a plain event carrying the fields
// collectors read (data/origin/source/ports).
const __postingWindow=globalThis, __postingException=DOMException;
// The native entry (op_window_post_message_entry) captures the incumbent window
// before this validation becomes the topmost frame (turbo-surf#90).
const __windowPostMessageImpl = ({postMessage(incumbent, count, message, targetOrigin, transfer) {
  if (count === 0) throw new __exceptionTypeError("A message is required");
  if (targetOrigin === undefined) targetOrigin = "/";
  const receiver=this==null?__postingWindow:this;
  if(!ops.op_surf_is_window(receiver))throw new __exceptionTypeError("Illegal invocation");
  let includeActivation=false, fromOptions=false;
  if(targetOrigin===null || typeof targetOrigin==="object") {
    fromOptions=true;
    const options=targetOrigin||{};
    includeActivation=!!options.includeUserActivation;
    const origin=options.targetOrigin;
    targetOrigin=origin===undefined?"/":origin;
    transfer=options.transfer;
  }
  if(typeof targetOrigin==="symbol")throw new __exceptionTypeError("Cannot convert a Symbol to a string");
  targetOrigin=__String(targetOrigin);
  const transferList=transfer===undefined?undefined:__portTransferSequence(transfer,
    "Failed to execute 'postMessage' on 'Window': "+(fromOptions?"Failed to read the 'transfer' property from 'StructuredSerializeOptions': ":""));
  if(targetOrigin!=="*" && targetOrigin!=="/") {
    try {ops.op_surf_url_parse(targetOrigin,"");}
    catch(_){throw new __postingException("Invalid target origin","SyntaxError");}
  }
  ops.op_window_post_message(incumbent, receiver, message, targetOrigin, transferList, includeActivation);
}}).postMessage;
globalThis.postMessage = ops.op_window_post_message_entry(__windowPostMessageImpl);
const __windowPostMessageNative=globalThis.postMessage, __windowPostingApply=Reflect.apply;
ops.op_set_host_capabilities({postWindowMessage:(target,message,origin,transfer)=>__windowPostingApply(__windowPostMessageNative,target,[message,origin,transfer])});
"##,
    include_str!("security_policy_event.js"),
    r##"
const __windowViews = __interfaceMap("Window.view");
__G.windowView = (target) => {
  if (target==null)return null;
  if (ops.op_native_window_proxy()) return target;
  if (ops.op_windows_same_origin(target)) return target;
  if (__windowViews.has(target)) return __windowViews.get(target);
  const deny = () => { throw new DOMException("Blocked a frame with a different origin", "SecurityError"); };
  const allowed = Object.create(null);
  const view = new Proxy(allowed, {
    get(_object, name) {
      if (name === Symbol.toStringTag) return "Window";
      if (name === "window" || name === "self" || name === "frames") return view;
      if (name === "postMessage") return allowed.postMessage;
      if (name === "parent") return __G.windowView(ops.op_window_parent(target));
      if (name === "top") return __G.windowView(ops.op_window_top(target));
      if (name === "closed") return !ops.op_window_active(target);
      if (name === "blur" || name === "focus" || name === "close") return allowed[name];
      return deny();
    },
    set() { return deny(); },
    getPrototypeOf() { return null; },
    ownKeys() { return ["window", "self", "frames", "parent", "top", "postMessage", "closed", "blur", "focus", "close"]; },
  });
  // Natively entered too: views are shared across realms, so a JS wrapper here
  // would make the realm that built the view the incumbent (turbo-surf#90).
  allowed.postMessage = ops.op_window_post_message_entry(function (incumbent, count, message, targetOrigin, transfer) {
    return __windowPostingApply(__windowPostMessageImpl, target, [incumbent, count, message, targetOrigin, transfer]);
  });
  for (const name of ["blur", "focus", "close"]) allowed[name] = () => {};
  __windowViews.set(target, view);
  return view;
};
const __hostMessageEvent=globalThis.MessageEvent;
// A posted-message task keeps its posting time and agent-wide order (`due`,
// `sequence`) and consumes no timer id.
const __deliverWindowMessage = (message, sender, origin, ports, failed, activation, due, sequence) => {
  "use strict";
  const source = __G.windowView(sender);
  __queueTimerTask(() => {
    const event = __hostPortMessage(failed ? "messageerror" : "message", message, ports, source, origin, activation);
    ops.op_event_trust(event, -1);
    ops.op_dispatch_host_event(event, globalThis);
  }, due, sequence);
};
ops.op_set_host_capabilities({deliverWindowMessage:__deliverWindowMessage});
// window `on*` event-handler slots default to `null` in a real browser (never
// undefined). The reCAPTCHA VM reads `window.onmessage` while wiring its postMessage
// handshake; an undefined read (vs null) is both a functional gap and a headless tell.
for (const __on of ["onmessage", "onerror", "onmessageerror", "ononline", "onoffline", "onpopstate", "onhashchange", "onbeforeunload", "onunload", "onload"]) {
  try { if (globalThis[__on] === undefined) globalThis[__on] = null; } catch (_e) {}
}
// document.contentType — the binding (turbo-dom-browser-env dom_implementation.js)
// returns "text/html" for a plain HTML document. Wrap its getter so a blob/data
// iframe with a text/plain response reports "text/plain" (Chrome's text viewer),
// while every other document keeps the binding's answer.
try {
  const nativeContentType = Object.getOwnPropertyDescriptor(Document.prototype, "contentType")?.get;
  if (nativeContentType) {
    Object.defineProperty(Document.prototype, "contentType", { configurable: true, enumerable: true,
      get: __documentFunction(function () {
        if (this === __document && __documentRuntimeState && __documentRuntimeState.contentType) {
          return __documentRuntimeState.contentType;
        }
        return nativeContentType.call(this);
      }, "get contentType", 0),
    });
  }
} catch (_e) {}
// User Timing stores real entries; navigation records only phases this runtime observes.
const __performanceEntries = __interfaceMap("PerformanceEntry");
const __performanceTimeline = [];
// Each hard navigation owns its identifier; timeline entries retain that identity.
// Chromium's navigation generator initializes the same public range, 100..10000.
const __navigationRandom = new Uint32Array(1);
do { ops.op_random_fill(new Uint8Array(__navigationRandom.buffer)); } while (__navigationRandom[0] >= 4294967296 - 4294967296 % 9901);
const __navigationId = 100 + __navigationRandom[0] % 9901;
const __performanceFields = ['navigationStart','unloadEventStart','unloadEventEnd','redirectStart','redirectEnd','fetchStart','domainLookupStart','domainLookupEnd','connectStart','secureConnectionStart','connectEnd','requestStart','responseStart','responseEnd','domLoading','domInteractive','domContentLoadedEventStart','domContentLoadedEventEnd','domComplete','loadEventStart','loadEventEnd'];
const __navigationPhases = Object.fromEntries(__performanceFields.map(name=>[name,0]));
__navigationPhases.navigationStart=Math.floor(__perfTimeOrigin);
__navigationPhases.domLoading=Math.floor(__perfTimeOrigin+__perfNow());
const __performanceString = value => {if(typeof value==='symbol')throw new TypeError('Cannot convert a Symbol to a string');return String(value);};
const __performanceNumber = value => {const n=Number(value);if(!Number.isFinite(n)||n<0)throw new TypeError('A nonnegative finite timestamp is required');return n;};
const __entryState = receiver => {const state=__performanceEntries.get(receiver);if(!state)throw new TypeError('Illegal invocation');return state;};
const __performanceOwner=globalThis;
// Serialization errors carry the calling operation's Chrome prefix (turbo-surf#78).
// performance.mark() builds its entry through the PerformanceMark constructor, so it
// lends that construction its own prefix, taken before any guest conversion runs.
let __performanceMarkPrefix = null;
const __performanceDetail = (detail, prefix) => detail===undefined?null:ops.op_surf_structured_clone(detail,__performanceOwner,undefined,prefix);
globalThis.PerformanceEntry = class PerformanceEntry {
  constructor(){throw new TypeError('Illegal constructor');}
  get name(){return __entryState(this).name;}
  get entryType(){return __entryState(this).entryType;}
  get startTime(){return __entryState(this).startTime;}
  get duration(){return __entryState(this).duration;}
  get navigationId(){return __entryState(this).navigationId;}
  toJSON(){const state=__entryState(this);const result={name:state.name,entryType:state.entryType,startTime:state.startTime,duration:state.duration,navigationId:state.navigationId};if(state.entryType==='navigation')Object.assign(result,__navigationRelative());return result;}
};
globalThis.PerformanceMark = class PerformanceMark {
  constructor(name,options=undefined){const detailPrefix=__performanceMarkPrefix??"Failed to construct 'PerformanceMark': ";__performanceMarkPrefix=null;if(!arguments.length)throw new TypeError('A mark name is required');name=__performanceString(name);if(__performanceFields.includes(name))throw new DOMException('Reserved timing name','SyntaxError');if(options!=null&&typeof options!=='object'&&typeof options!=='function')throw new TypeError('Mark options must be a dictionary');options=options||{};__performanceEntries.set(this,{name,navigationId:__navigationId,entryType:'mark',startTime:options.startTime===undefined?__perfNow():__performanceNumber(options.startTime),duration:0,detail:__performanceDetail(options.detail,detailPrefix)});}
  get detail(){const state=__entryState(this);if(state.entryType!=='mark')throw new TypeError('Illegal invocation');return state.detail;}
};
globalThis.PerformanceMeasure = class PerformanceMeasure {
  constructor(){throw new TypeError('Illegal constructor');}
  get detail(){const state=__entryState(this);if(state.entryType!=='measure')throw new TypeError('Illegal invocation');return state.detail;}
};
globalThis.PerformanceNavigationTiming = class PerformanceNavigationTiming {constructor(){throw new TypeError('Illegal constructor');}};
for(const name of ['PerformanceMark','PerformanceMeasure','PerformanceNavigationTiming']){Object.setPrototypeOf(globalThis[name].prototype,PerformanceEntry.prototype);Object.setPrototypeOf(globalThis[name],PerformanceEntry);}
for(const name of ['PerformanceEntry','PerformanceMark','PerformanceMeasure','PerformanceNavigationTiming']){
  const proto=globalThis[name].prototype;Object.defineProperty(proto,Symbol.toStringTag,{value:name,configurable:true});
  for(const key of Object.getOwnPropertyNames(proto)){if(key==='constructor')continue;const d=Object.getOwnPropertyDescriptor(proto,key);Object.defineProperty(proto,key,{...d,enumerable:true});}
}
const __navigationRelative = () => {const relative={};for(let index=0;index<__performanceFields.length;index++){const name=__performanceFields[index];if(name==='navigationStart'||name==='domLoading')continue;__intrinsicDefine(relative,name,{__proto__:null,value:__navigationPhases[name]?__intrinsicMax(0,__navigationPhases[name]-__navigationPhases.navigationStart):0,writable:true,enumerable:true,configurable:true});}return relative;};
const __navigationEntry=Object.create(PerformanceNavigationTiming.prototype);
__performanceEntries.set(__navigationEntry,{name:location.href,navigationId:__navigationId,entryType:'navigation',startTime:0,duration:0});
for(const name of __performanceFields.filter(name=>name!=='navigationStart'&&name!=='domLoading'))Object.defineProperty(PerformanceNavigationTiming.prototype,name,{get(){if(this!==__navigationEntry)throw new TypeError('Illegal invocation');return __navigationRelative()[name];},enumerable:true,configurable:true});
for(const [name,value]of Object.entries({type:'navigate',redirectCount:0}))Object.defineProperty(PerformanceNavigationTiming.prototype,name,{get(){if(this!==__navigationEntry)throw new TypeError('Illegal invocation');return value;},enumerable:true,configurable:true});
__performanceTimeline.push(__navigationEntry);
__G.performancePhase = name => {if(__listIncludes(__performanceFields,name)){__navigationPhases[name]=__intrinsicFloor(__perfTimeOrigin+__perfNow());if(name==='loadEventEnd')__entryState(__navigationEntry).duration=__navigationRelative().loadEventEnd;}};
const __latestMark = value => {
  if(typeof value==='number')return __performanceNumber(value);
  const name=__performanceString(value);
  if(__performanceFields.includes(name)){if(name==='navigationStart')return 0;if(!__navigationPhases[name])throw new DOMException('Timing phase has not occurred','InvalidAccessError');return __navigationPhases[name]-__navigationPhases.navigationStart;}
  for(let i=__performanceTimeline.length-1;i>=0;i--){const entry=__performanceTimeline[i];if(entry.entryType==='mark'&&entry.name===name)return entry.startTime;}
  throw new DOMException('The mark does not exist','SyntaxError');
};
const __clearPerformanceEntries = (type,name) => {for(let i=__performanceTimeline.length-1;i>=0;i--)if(__performanceTimeline[i].entryType===type&&(name===undefined||__performanceTimeline[i].name===name))__performanceTimeline.splice(i,1);};
const __eventCountsData=__interfaceMap("EventCounts");
globalThis.EventCounts=class EventCounts {
  constructor(){throw new TypeError('Illegal constructor');}
  get size(){return __counts(this).size;}
  entries(){return __counts(this).entries();}
  keys(){return __counts(this).keys();}
  values(){return __counts(this).values();}
  get(key){if(!arguments.length)throw new TypeError('A key is required');return __counts(this).get(__performanceString(key));}
  has(key){if(!arguments.length)throw new TypeError('A key is required');return __counts(this).has(__performanceString(key));}
  forEach(callback,thisArg=undefined){const data=__counts(this);if(typeof callback!=='function')throw new TypeError('A callback is required');data.forEach((value,key)=>callback.call(thisArg,value,key,this));}
  [Symbol.iterator](){return this.entries();}
};
const __counts=receiver=>{const data=__eventCountsData.get(receiver);if(!data)throw new TypeError('Illegal invocation');return data;};
Object.defineProperty(EventCounts.prototype,Symbol.toStringTag,{value:'EventCounts',configurable:true});
for(const key of Reflect.ownKeys(EventCounts.prototype)){if(key==='constructor'||key===Symbol.toStringTag)continue;const descriptor=Object.getOwnPropertyDescriptor(EventCounts.prototype,key);Object.defineProperty(EventCounts.prototype,key,{...descriptor,enumerable:true});}
const __eventCounts=Object.create(EventCounts.prototype);
__eventCountsData.set(__eventCounts,new Map(['auxclick','beforeinput','click','compositionend','compositionstart','compositionupdate','contextmenu','dblclick','dragend','dragenter','dragleave','dragover','dragstart','drop','gotpointercapture','input','keydown','keypress','keyup','lostpointercapture','mousedown','mouseenter','mouseleave','mouseout','mouseover','mouseup','pointercancel','pointerdown','pointerenter','pointerleave','pointerout','pointerover','pointerup','touchcancel','touchend','touchstart'].map(name=>[name,0])));
let __resourceTimingBufferSize=250,__resourceBufferFullHandler=null;
{
  const P=globalThis.performance||(globalThis.performance={});
  Object.defineProperties(P,{now:{value:__perfNow,configurable:true,writable:true},timeOrigin:{value:__perfTimeOrigin,configurable:true,enumerable:true},eventCounts:{value:__eventCounts,configurable:true,enumerable:true},interactionCount:{value:0,configurable:true,enumerable:true},onresourcetimingbufferfull:{get(){return __resourceBufferFullHandler;},set(value){__resourceBufferFullHandler=typeof value==='function'?value:null;},configurable:true,enumerable:true}});
  P.mark=function(name,options=undefined){if(!arguments.length)throw new TypeError('A mark name is required');__performanceMarkPrefix="Failed to execute 'mark' on 'Performance': ";let entry;try{entry=new PerformanceMark(name,options);}finally{__performanceMarkPrefix=null;}__performanceTimeline.push(entry);return entry;};
  P.measure=function(name,startOrOptions=undefined,endMark=undefined){
    if(!arguments.length)throw new TypeError('A measure name is required');name=__performanceString(name);
    let start=0,end=__perfNow(),detail=null;
    const options=startOrOptions&&typeof startOrOptions==='object'?startOrOptions:null;
    if(options&&['start','end','duration','detail'].some(key=>options[key]!==undefined)){
      const hasStart=options.start!==undefined,hasEnd=options.end!==undefined,hasDuration=options.duration!==undefined;
      if(endMark!==undefined||(!hasStart&&!hasEnd)||(hasStart&&hasEnd&&hasDuration))throw new TypeError('Invalid measure options');
      if(hasStart)start=__latestMark(options.start);if(hasEnd)end=__latestMark(options.end);
      if(hasDuration){const duration=__performanceNumber(options.duration);if(hasStart)end=start+duration;else start=end-duration;}
      detail=__performanceDetail(options.detail,"Failed to execute 'measure' on 'Performance': ");
    }else{if(startOrOptions!==undefined&&!options)start=__latestMark(__performanceString(startOrOptions));if(endMark!==undefined)end=__latestMark(__performanceString(endMark));}
    const entry=Object.create(PerformanceMeasure.prototype);__performanceEntries.set(entry,{name,navigationId:__navigationId,entryType:'measure',startTime:start,duration:end-start,detail});__performanceTimeline.push(entry);return entry;
  };
  P.clearMarks=function(name=undefined){__clearPerformanceEntries('mark',name===undefined?undefined:__performanceString(name));};
  P.clearMeasures=function(name=undefined){__clearPerformanceEntries('measure',name===undefined?undefined:__performanceString(name));};
  P.getEntries=function(){return __performanceTimeline.slice().sort((a,b)=>a.startTime-b.startTime);};
  P.getEntriesByType=function(type){if(!arguments.length)throw new TypeError('An entry type is required');type=__performanceString(type);return P.getEntries().filter(entry=>entry.entryType===type);};
  P.getEntriesByName=function(name,type=undefined){if(!arguments.length)throw new TypeError('An entry name is required');name=__performanceString(name);if(type!==undefined)type=__performanceString(type);return P.getEntries().filter(entry=>entry.name===name&&(type===undefined||entry.entryType===type));};
  P.clearResourceTimings=function(){__clearPerformanceEntries('resource');};
  P.setResourceTimingBufferSize=function(size){if(!arguments.length)throw new TypeError('A buffer size is required');__resourceTimingBufferSize=Number(size)>>>0;};
  P.toJSON=function(){return {timeOrigin:__perfTimeOrigin};};
  const timing={};for(const name of __performanceFields)Object.defineProperty(timing,name,{get(){return __navigationPhases[name];},enumerable:true,configurable:true});timing.toJSON=function(){return Object.fromEntries(__performanceFields.map(name=>[name,__navigationPhases[name]]));};
  Object.defineProperty(P,'timing',{value:timing,configurable:true,enumerable:true});
  const navigation={type:0,redirectCount:0};for(const [name,value]of Object.entries({TYPE_NAVIGATE:0,TYPE_RELOAD:1,TYPE_BACK_FORWARD:2,TYPE_RESERVED:255}))Object.defineProperty(navigation,name,{value,enumerable:true});navigation.toJSON=function(){return {type:this.type,redirectCount:this.redirectCount};};
  Object.defineProperty(P,'navigation',{value:navigation,configurable:true,enumerable:true});
  Object.defineProperty(P,'memory',{get(){return ops.op_heap_statistics();},configurable:true,enumerable:true});
  __G.recordResourceTiming=(name,initiatorType,startTime,endTime,encodedSize=0)=>{
    const count=__performanceTimeline.filter(entry=>entry.entryType==='resource').length;
    if(count>=__resourceTimingBufferSize){if(__resourceBufferFullHandler)__resourceBufferFullHandler.call(P,new __hostEvent('resourcetimingbufferfull'));return;}
    const entry=Object.create(PerformanceEntry.prototype);__performanceEntries.set(entry,{name:String(name),navigationId:__navigationId,entryType:'resource',startTime,duration:Math.max(0,endTime-startTime)});Object.defineProperties(entry,{initiatorType:{value:String(initiatorType),enumerable:true},encodedBodySize:{value:encodedSize,enumerable:true},decodedBodySize:{value:encodedSize,enumerable:true}});__performanceTimeline.push(entry);
  };
}
// A quirks document scrolls through its body unless that body is itself a
// scroll container (CSSOM View), decided by the native layout. Like the Window
// offsets, this getter never throws: a document native layout rejects keeps the
// body, whose overflow then remains unproven.
__defineDocumentAccessor("scrollingElement", state => {
  const document = state.document;
  if (document.compatMode !== "BackCompat") return document.documentElement;
  const body = document.body;
  try {
    return body !== null && ops.op_live_scroll_container(body) ? null : body;
  } catch {
    return body;
  }
});
// window.scheduler — the Prioritized Task Scheduling API (Chrome). google's homepage reads
// window.scheduler; deno_core doesn't ship it. postTask runs the callback through the virtual
// timer queue (honoring `delay`) and resolves with its result; yield() defers to a macrotask.
if (typeof globalThis.scheduler === "undefined") {
  globalThis.scheduler = {
    postTask(cb, opts) {
      return new Promise((resolve, reject) => {
        const delay = (opts && +opts.delay) || 0;
        setTimeout(() => { try { resolve(typeof cb === "function" ? cb() : undefined); } catch (e) { reject(e); } }, delay);
      });
    },
    yield() { return new Promise((r) => setTimeout(r, 0)); },
  };
}
// Notification API: real Chrome exposes `Notification` with a `permission` static ("default"
// until granted). Missing `Notification`/`permission` is a headless tell google's homepage reads.
if (typeof globalThis.Notification === "undefined") {
  const N = function Notification() {};
  N.permission = "default";
  N.maxActions = 2;
  N.requestPermission = function (cb) { if (typeof cb === "function") cb("default"); return Promise.resolve("default"); };
  globalThis.Notification = N;
} else if (globalThis.Notification.permission === undefined) {
  try { globalThis.Notification.permission = "default"; } catch (e) {}
}
// CSS feature detection uses private native syntax and selector validation.
if (typeof globalThis.CSS === "undefined") {
  const cssString = String, cssTypeError = TypeError;
  const cssEscape = (value) => {
    const s = String(value);
    let out = "";
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c === 0) { out += "�"; continue; }
      // control chars, or a leading digit (or a digit right after a leading '-') → hex escape
      if ((c >= 0x1 && c <= 0x1f) || c === 0x7f ||
          (i === 0 && c >= 0x30 && c <= 0x39) ||
          (i === 1 && c >= 0x30 && c <= 0x39 && s.charCodeAt(0) === 0x2d)) {
        out += "\\" + c.toString(16) + " "; continue;
      }
      // a lone leading '-'
      if (i === 0 && c === 0x2d && s.length === 1) { out += "\\-"; continue; }
      // ident-safe: alphanumerics, '-', '_', and non-ASCII pass through unescaped
      if (c >= 0x80 || c === 0x2d || c === 0x5f ||
          (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a)) {
        out += s[i]; continue;
      }
      out += "\\" + s[i]; // everything else is backslash-escaped
    }
    return out;
  };
  // Route to the turbo-dom engine's grammar (__tsNs.cssSupports / cssSupportsProperty,
  // turbo-dom#322), which accepts every Chrome 156 property/value Lightning CSS does not
  // (turbo-surf#163). The engine coerces its arguments with a captured `String` primordial
  // (turbo-dom#370), so a page that replaces `globalThis.String` cannot poison the answer.
  const cssSupportsCondition = __G.cssSupports, cssSupportsProperty = __G.cssSupportsProperty;
  globalThis.CSS = {
    supports(condition) {
      if (!arguments.length) throw new cssTypeError("Failed to execute 'supports' on 'CSS': 1 argument required, but only 0 present.");
      const text = value => { if (typeof value === "symbol") throw new cssTypeError("Cannot convert a Symbol value to a string"); return cssString(value); };
      const source = text(condition);
      return arguments.length > 1
        ? cssSupportsProperty(source, text(arguments[1]))
        : cssSupportsCondition(source);
    },
    escape: cssEscape,
  };
  // CSS Typed OM numeric factories (CSS.px() …) come from the binding; Chrome's namespace
  // lists its operations in code-unit order.
  const factories = __G.typedOmFactories?.();
  if (factories) {
    const members = [["escape", globalThis.CSS.escape], ["supports", globalThis.CSS.supports], ...factories].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    const namespace = {};
    for (const [name, value] of members) Object.defineProperty(namespace, name, { value, writable: true, enumerable: true, configurable: true });
    Object.defineProperty(namespace, Symbol.toStringTag, { value: "CSS", configurable: true });
    Object.defineProperty(globalThis, "CSS", { value: namespace, writable: true, enumerable: false, configurable: true });
  }
}
// Encoding/crypto/base64 web globals deno_core doesn't ship but app bundles use.
// Keep SDK codecs; older bindings need the host fallback.
// WHATWG encodings use a native incremental decoder, including BOM/fatal state.
if (typeof globalThis.TextEncoder === "undefined" || typeof globalThis.TextDecoder === "undefined") {
 const legacyCodecs=[];
 const encoders=new WeakSet(),decoders=new WeakMap();
 const record=receiver=>{const value=decoders.get(receiver);if(!value)throw new TypeError("Illegal invocation");return value;};
 const cleanup=typeof FinalizationRegistry==="function"?new FinalizationRegistry(id=>ops.op_text_decoder_drop(id)):null;
 const text=value=>{if(typeof value==="symbol")throw new TypeError("A Symbol cannot be converted to a string");return String(value);};
 if(typeof globalThis.TextEncoder === "undefined") {
 globalThis.TextEncoder=class TextEncoder {
  constructor(){encoders.add(this);}
  get encoding(){if(!encoders.has(this))throw new TypeError("Illegal invocation");return "utf-8";}
  encode(input=""){if(!encoders.has(this))throw new TypeError("Illegal invocation");return ops.op_text_encode(text(input));}
  encodeInto(input,destination){if(!encoders.has(this))throw new TypeError("Illegal invocation");if(arguments.length<2)throw new TypeError("Two arguments required");const getter=Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype),Symbol.toStringTag).get;if(getter.call(destination)!=="Uint8Array")throw new TypeError("Destination must be a Uint8Array");input=text(input);let read=0,written=0;for(const char of input){const bytes=ops.op_text_encode(char);if(written+bytes.length>destination.length)break;destination.set(bytes,written);written+=bytes.length;read+=char.length;}return {read,written};}
 };
 legacyCodecs.push([TextEncoder,"TextEncoder"]);
 }
 if(typeof globalThis.TextDecoder === "undefined") {
 globalThis.TextDecoder=class TextDecoder {
  constructor(label="utf-8",options={}){const value=ops.op_text_decoder_new(text(label),!!options.fatal,!!options.ignoreBOM);Object.assign(value,{fatal:!!options.fatal,ignoreBOM:!!options.ignoreBOM});decoders.set(this,value);cleanup?.register(this,value.id);}
  get encoding(){return record(this).encoding;}
  get fatal(){return record(this).fatal;}
  get ignoreBOM(){return record(this).ignoreBOM;}
  decode(input=undefined,options={}){const value=record(this);let bytes;if(input===undefined)bytes=new Uint8Array();else if(ArrayBuffer.isView(input))bytes=new Uint8Array(input.buffer,input.byteOffset,input.byteLength);else if(input instanceof ArrayBuffer || typeof SharedArrayBuffer==="function"&&input instanceof SharedArrayBuffer)bytes=new Uint8Array(input);else throw new TypeError("Input must be a BufferSource");return ops.op_text_decode(value.id,bytes,!!options.stream);}
 };
 legacyCodecs.push([TextDecoder,"TextDecoder"]);
 }
 for(const [ctor,name] of legacyCodecs)Object.defineProperty(ctor.prototype,Symbol.toStringTag,{value:name,configurable:true});
}
// Bootstrap-captured UTF-8 decode for Blob#text and the Body readers: a
// page-patched TextDecoder never sees their bytes.
{const decoder=new TextDecoder(),decode=TextDecoder.prototype.decode,apply=Reflect.apply;__utf8Decode=bytes=>apply(decode,decoder,[bytes]);}
"##,
    include_str!("blob_text_stream.js"),
    include_str!("observable.js"),
    r##"
// The host installs native WebCrypto after the DOM environment is initialized.
// Channels in a realm deliver asynchronously through native EventTarget dispatch.
if (typeof globalThis.BroadcastChannel === "undefined") {
  const channels = new Map(), records = __interfaceMap("BroadcastChannel");
  const schedule = globalThis.setTimeout, clone = globalThis.structuredClone;
  const Message = globalThis.MessageEvent, dispatch = EventTarget.prototype.dispatchEvent;
  const listen = EventTarget.prototype.addEventListener, unlisten = EventTarget.prototype.removeEventListener;
  const record = channel => { const value=records.get(channel); if(!value)throw new TypeError("Illegal invocation");return value; };
  globalThis.BroadcastChannel = class BroadcastChannel extends EventTarget {
    constructor(name) {
      if (!arguments.length) throw new TypeError("A channel name is required");
      super(); name=__messageString(name);
      records.set(this,{name,closed:false,onmessage:null,onmessageerror:null});
      if(!channels.has(name))channels.set(name,new Set());channels.get(name).add(this);
    }
    get name(){return record(this).name;}
    get onmessage(){return record(this).onmessage;}
    set onmessage(value){const state=record(this);if(state.onmessage)unlisten.call(this,"message",state.onmessage);state.onmessage=typeof value==="function"?value:null;if(state.onmessage)listen.call(this,"message",state.onmessage);}
    get onmessageerror(){return record(this).onmessageerror;}
    set onmessageerror(value){const state=record(this);if(state.onmessageerror)unlisten.call(this,"messageerror",state.onmessageerror);state.onmessageerror=typeof value==="function"?value:null;if(state.onmessageerror)listen.call(this,"messageerror",state.onmessageerror);}
    postMessage(data) {
      const state=record(this);if(state.closed)throw new DOMException("Channel is closed","InvalidStateError");
      if(!arguments.length)throw new TypeError("A message is required");
      const snapshot=clone(data);
      for(const channel of channels.get(state.name)||[])if(channel!==this)schedule(()=>{
        if(!record(channel).closed)dispatch.call(channel,new Message("message",{data:clone(snapshot),origin:location.origin}));
      },0);
    }
    close(){const state=record(this);state.closed=true;channels.get(state.name)?.delete(this);}
  };
  Object.defineProperty(BroadcastChannel.prototype,Symbol.toStringTag,{value:"BroadcastChannel",configurable:true});
  for(const name of ["name","onmessage","onmessageerror","postMessage","close"]){const descriptor=Object.getOwnPropertyDescriptor(BroadcastChannel.prototype,name);Object.defineProperty(BroadcastChannel.prototype,name,{...descriptor,enumerable:true});}
}
if (typeof globalThis.btoa === "undefined") {
  const __B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  globalThis.btoa = (s) => {
    s = String(s); let out = "";
    for (let i = 0; i < s.length; i += 3) {
      const a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2);
      const n = (a << 16) | ((isNaN(b) ? 0 : b) << 8) | (isNaN(c) ? 0 : c);
      out += __B64[(n >> 18) & 63] + __B64[(n >> 12) & 63] + (isNaN(b) ? "=" : __B64[(n >> 6) & 63]) + (isNaN(c) ? "=" : __B64[n & 63]);
    }
    return out;
  };
  const atobString = String, atobReplace = String.prototype.replace, atobIndex = String.prototype.indexOf;
  const atobApply = Reflect.apply, atobChar = String.fromCharCode;
  globalThis.atob = (s) => {
    s = atobApply(atobReplace, atobString(s), [/=+$/, ""]); let out = "";
    for (let i = 0, bits = 0, val = 0; i < s.length; i++) {
      val = (val << 6) | atobApply(atobIndex, __B64, [s[i]]); bits += 6;
      if (bits >= 8) { bits -= 8; out += atobChar((val >> bits) & 0xff); }
    }
    return out;
  };
}
// Abort primitives come from the canonical private EventTarget implementation.
// ReadableStream — the RSC client reads the flight payload as a stream. A queue-backed
// impl supporting start/pull/cancel + getReader().read() {value,done}.
//
// CRITICAL for streaming producers (Next's RSC flight): the controller is filled
// ASYNCHRONOUSLY — `enqueue` is called as `__next_f` rows arrive and `close` fires on
// DOMContentLoaded, both LATER than the first `read()`. So a `read()` that finds the
// queue empty-but-open must NOT report EOF — it must PARK until the next enqueue/close.
// (Returning {done:true} there truncates the flight payload mid-stream → React keeps
// retrying the desynced reader → the render never converges.) Parked reads are held in
// `_waiters` and settled by enqueue/close/error.
if (typeof globalThis.ReadableStream === "undefined") {
  globalThis.ReadableStream = class ReadableStream {
    constructor(source = {}, _strategy) {
      this._q = [];
      this._closed = false;
      this._err = null;
      this._source = source || {};
      this._locked = false;
      this._waiters = []; // pending {resolve,reject} for reads that outran the producer
      const settleNext = () => {
        if (!this._waiters.length) return false;
        if (this._q.length) { this._waiters.shift().resolve({ value: this._q.shift(), done: false }); return true; }
        if (this._err) { this._waiters.shift().reject(this._err); return true; }
        if (this._closed) { this._waiters.shift().resolve({ value: undefined, done: true }); return true; }
        return false;
      };
      const drain = () => { while (settleNext()) {} };
      const c = {
        enqueue: (chunk) => { this._q.push(chunk); drain(); },
        close: () => { this._closed = true; drain(); },
        error: (e) => { this._err = e; this._closed = true; drain(); },
        get desiredSize() { return 1; },
      };
      this._ctrl = c;
      try { if (typeof this._source.start === "function") this._source.start(c); } catch (e) { this._err = e; }
    }
    get locked() { return this._locked; }
    getReader() {
      const self = this;
      if (self._locked) throw new TypeError("Stream is locked");
      self._locked = true;
      const pump = async () => {
        if (!self._q.length && !self._closed && typeof self._source.pull === "function") {
          await self._source.pull(self._ctrl);
        }
      };
      return {
        async read() {
          await pump();
          if (self._q.length) return { value: self._q.shift(), done: false };
          if (self._err) throw self._err;
          if (self._closed) return { value: undefined, done: true };
          // Empty but still open: park until enqueue/close/error settles us.
          return new Promise((resolve, reject) => self._waiters.push({ resolve, reject }));
        },
        releaseLock() { self._locked = false; },
        async cancel(r) { self._closed = true; if (typeof self._source.cancel === "function") await self._source.cancel(r); },
      };
    }
    async cancel(r) { this._closed = true; if (typeof this._source.cancel === "function") await this._source.cancel(r); }
    pipeThrough(t) { return t && t.readable ? t.readable : this; }
    pipeTo() { return Promise.resolve(); }
    tee() {
      const reader = this.getReader(), controllers = [], canceled = [false,false], reasons = [];
      let reading = false;
      const pull = async () => {
        if (reading) return; reading = true;
        try {const part = await reader.read();for(let i=0;i<2;i++)if(!canceled[i]){if(part.done)controllers[i].close();else controllers[i].enqueue(part.value instanceof Uint8Array ? part.value.slice() : part.value);}}
        catch(error){for(let i=0;i<2;i++)if(!canceled[i])controllers[i].error(error);}
        finally {reading = false;}
      };
      return [0,1].map(index => new ReadableStream({start(controller){controllers[index]=controller;},pull,cancel(reason){canceled[index]=true;reasons[index]=reason;if(canceled.every(Boolean))return reader.cancel(reasons);}}));
    }
  };
}
"##,
    include_str!("idle_callback.js"),
    r##"
// WHATWG URL + URLSearchParams — deno_core ships neither, but app bundles (Next.js,
// the PropelAuth SDK, …) use `new URL(...)` while hydrating, so without these the
// page crashes with "URL is not defined" before rendering. Native parsing handles
// Unicode hosts, dot segments and default-port normalization.
const __urlParamStates = __interfaceMap("URLSearchParams"), __urlParamOwners = __interfaceMap("URLSearchParams.owner");
const __urlPairs = receiver => {const pairs=__urlParamStates.get(receiver);if(!pairs)throw new TypeError("Illegal invocation");return pairs;};
const __urlParamsChanged = receiver => {const owner=__urlParamOwners.get(receiver);if(owner)owner();};
const __urlIterate = __webIDLIterator("URLSearchParams Iterator", __urlPairs);
if (typeof globalThis.URLSearchParams === "undefined") {
  globalThis.URLSearchParams = class URLSearchParams {
    constructor(init = "") {
      let pairs=[];
      if(init instanceof URLSearchParams)pairs=__urlPairs(init).map(pair=>pair.slice());
      else if(init != null && typeof init === "object") {
        if(typeof init[Symbol.iterator] === "function") for(const pair of init){const values=Array.from(pair);if(values.length!==2)throw new TypeError("Search parameter pairs require two values");pairs.push(values.map(__String));}
        else pairs=Object.entries(init).map(([key,value])=>[key,__String(value)]);
      } else pairs=ops.op_url_params_parse(__String(init).replace(/^\?/,""));
      __urlParamStates.set(this,pairs);
    }
    append(key,value) {if(arguments.length<2)throw new TypeError("Two arguments required");__urlPairs(this).push([__String(key),__String(value)]);__urlParamsChanged(this);}
    delete(key,value = undefined) {if(!arguments.length)throw new TypeError("An argument required");key=__String(key);__urlParamStates.set(this,__urlPairs(this).filter(pair=>pair[0]!==key||(value!==undefined&&pair[1]!==__String(value))));__urlParamsChanged(this);}
    get(key) {if(!arguments.length)throw new TypeError("An argument required");return __urlPairs(this).find(pair=>pair[0]===__String(key))?.[1]??null;}
    getAll(key) {if(!arguments.length)throw new TypeError("An argument required");return __urlPairs(this).filter(pair=>pair[0]===__String(key)).map(pair=>pair[1]);}
    has(key,value = undefined) {if(!arguments.length)throw new TypeError("An argument required");return __urlPairs(this).some(pair=>pair[0]===__String(key)&&(value===undefined||pair[1]===__String(value)));}
    set(key,value) {if(arguments.length<2)throw new TypeError("Two arguments required");key=__String(key);value=__String(value);let found=false;const pairs=[];for(const pair of __urlPairs(this)){if(pair[0]!==key)pairs.push(pair);else if(!found){pairs.push([key,value]);found=true;}}if(!found)pairs.push([key,value]);__urlParamStates.set(this,pairs);__urlParamsChanged(this);}
    sort() {__urlPairs(this).sort((a,b)=>a[0]<b[0]?-1:a[0]>b[0]?1:0);__urlParamsChanged(this);}
    forEach(callback,thisArg = undefined) {if(typeof callback!=="function")throw new TypeError("A callback required");for(let index=0;index<__urlPairs(this).length;index++){const pair=__urlPairs(this)[index];callback.call(thisArg,pair[1],pair[0],this);}}
    keys() {return __urlIterate(this,"key");}
    values() {return __urlIterate(this,"value");}
    entries() {return __urlIterate(this,"entry");}
    get size() {return __urlPairs(this).length;}
    toString() {return ops.op_url_params_serialize(JSON.stringify(__urlPairs(this)));}
  };
  Object.defineProperty(URLSearchParams.prototype,Symbol.iterator,{value:URLSearchParams.prototype.entries,writable:true,configurable:true});
  Object.defineProperty(URLSearchParams.prototype,Symbol.toStringTag,{value:"URLSearchParams",configurable:true});
}
if (typeof globalThis.URL === "undefined") {
  const NativeURLSearchParams = globalThis.URLSearchParams;
  const states = __interfaceMap("URL");
  const state = (receiver) => { const value = states.get(receiver); if (!value) throw new TypeError("Illegal invocation"); return value; };
  const parse = (input, base = "") => ops.op_surf_url_parse(__String(input), base);
  const update = (receiver, key, value) => {
    const current = state(receiver);
    current.parts = parse(ops.op_url_update(receiver.href, key, __String(value)));
    // URL.searchParams keeps its identity across URL mutations.
    const replacement = new NativeURLSearchParams(current.parts.search);
    __urlParamStates.set(current.params,__urlPairs(replacement));
  };
  globalThis.URL = class URL {
    constructor(url, base = undefined) {
      if (!arguments.length) throw new TypeError("URL requires an input");
      const parts = parse(url, base === undefined ? "" : __String(base));
      const params=new NativeURLSearchParams(parts.search),current={parts,params};
      states.set(this,current);
      __urlParamOwners.set(params,()=>{current.parts=parse(ops.op_url_update(current.parts.href,"search",params.toString()));});
    }
    get href() {return state(this).parts.href;}
    set href(value) { const current = state(this), parts = parse(value); current.parts = parts; __urlParamStates.set(current.params,__urlPairs(new NativeURLSearchParams(parts.search))); }
    get origin() { return state(this).parts.origin; }
    get searchParams() { return state(this).params; }
    get search() {return state(this).parts.search;}
    set search(value) { update(this, "search", value); }
    toString() { return this.href; }
    toJSON() { return this.href; }
    static canParse(url, base = undefined) { if (!arguments.length) throw new TypeError("URL requires an input"); try { new URL(url, base); return true; } catch { return false; } }
    static parse(url, base = undefined) { if (!arguments.length) throw new TypeError("URL requires an input"); try { return new URL(url, base); } catch { return null; } }
  };
  for (const key of ["protocol", "username", "password", "host", "hostname", "port", "pathname", "hash"]) {
    const descriptor = Object.getOwnPropertyDescriptor({get [key]() {return state(this).parts[key];}}, key);
    descriptor.set = Object.getOwnPropertyDescriptor({set [key](value) {update(this, key, value);}}, key).set;
    descriptor.enumerable = true;
    Object.defineProperty(URL.prototype, key, descriptor);
  }
  Object.defineProperty(URL.prototype, Symbol.toStringTag, {value: "URL", configurable: true});
}
__BodyParamsString=URLSearchParams.prototype.toString;
"##,
    include_str!("event_handler_attributes.js"),
    include_str!("xhr.js"),
    include_str!("file_reader.js"),
    include_str!("websocket.js"),
    include_str!("websocket_stream.js"),
    include_str!("event_source.js"),
    include_str!("web_transport.js"),
    include_str!("storage_apis.js"),
    r##"
// Object-URL registry + download capture. The common client-side export pattern is
// `URL.createObjectURL(blob)` → set it on a `<a download href=…>` → `link.click()`. A real
// createObjectURL (keyed store) lets us recover the blob bytes when the anchor is clicked,
// and a wrapped HTMLAnchorElement.prototype.click records {filename, content} so the shim
// can resolve `page.waitForEvent('download')` + `download.path()`. Runs after browser_env
// installed the anchor prototype (ENV_BOOTSTRAP runs last).
(() => {
  const blobByteArray = Array.from;
  const downloadSplice = Array.prototype.splice, downloadPush = Array.prototype.push;
  const downloadSetPrototype = Object.setPrototypeOf;
  // The native store keys each URL by the creating document's storage key
  // (blob_urls.rs); revocation and reads stay within that key.
  const overload = "Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.";
  const blobType = Object.getOwnPropertyDescriptor(Blob.prototype, "type").get;
  globalThis.URL.createObjectURL = __documentFunction(function createObjectURL(obj) {
    let bytes;
    try { bytes = __readBlobBytes(obj); } catch { throw new __exceptionTypeError(overload); }
    return ops.op_blob_url_create(__document, bytes, __baseApply(blobType, obj, []));
  }, "createObjectURL", 1);
  globalThis.URL.revokeObjectURL = __documentFunction(function revokeObjectURL(url) {
    if (!arguments.length) throw new __exceptionTypeError("Failed to execute 'revokeObjectURL' on 'URL': 1 argument required, but only 0 present.");
    ops.op_blob_url_revoke(__document, __String(url));
  }, "revokeObjectURL", 1);
  __G.readBlobUrl = (url) => {
    const bytes = ops.op_blob_url_read(__document, url);
    return bytes == null ? null : blobByteArray(bytes);
  };
  __G.downloads = __G.downloads || [];
  let downloadQueuedBytes = 0;
  __G.takeDownloads = () => {
    downloadQueuedBytes = 0;
    return downloadSetPrototype(__baseApply(downloadSplice, __G.downloads, [0]), null);
  };
  const captureAnchor = (n, dl) => {
    const href = (n.getAttribute("href") || n.href || "");
    if (__G.downloadByteLimit !== undefined && __G.downloads.length >= 64) return false;
    const available = __G.downloadByteBudget === undefined ? 0xFFFFFFFF : __G.downloadByteBudget - downloadQueuedBytes;
    const remaining = available > 0 ? available : 0;
    const limit = __G.downloadByteLimit ?? 0xFFFFFFFF;
    const download = ops.op_blob_url_download(__document, __String(href), limit < remaining ? limit : remaining);
    if (!download) return false;
    downloadQueuedBytes += download.bytes.length;
    __baseApply(downloadPush, __G.downloads, [{ __proto__: null, filename: dl || "download", url: __String(href), bodyBytes: downloadSetPrototype(download.bytes, null), mime: download.mime, error: download.error }]);
    return true;
  };
  const record = (el) => {
    try {
      let n = el;
      while (n && n.nodeType === 1) {
        if (n.tagName === "A" && n.getAttribute) {
          let dl = n.getAttribute("download");
          if (dl == null && n.download) dl = n.download;
          if (dl != null) {
            return captureAnchor(n, dl);
          }
        }
        n = n.parentElement;
      }
    } catch (_e) {}
    return false;
  };
  // A download's default action runs after all cancellation handlers. The same
  // event can reach both the element and document listeners; distinct clicks
  // still represent distinct downloads, even when their URL is identical.
  const events = new WeakSet(), eventHas = WeakSet.prototype.has, eventAdd = WeakSet.prototype.add;
  const eventCanceled = Object.getOwnPropertyDescriptor(Event.prototype, "defaultPrevented").get;
  const eventTarget = Object.getOwnPropertyDescriptor(Event.prototype, "target").get;
  const queueDownload = queueMicrotask;
  const finish = (event) => {
    if (!event || __baseApply(eventHas, events, [event])) return;
    __baseApply(eventAdd, events, [event]);
    if (!__baseApply(eventCanceled, event, [])) record(__baseApply(eventTarget, event, []));
  };
  const capture = (event) => queueDownload(() => finish(event));
  const add = EventTarget.prototype.addEventListener;
  const remove = EventTarget.prototype.removeEventListener;
  add.call(document, "click", capture, true);
  const proto = globalThis.HTMLElement && globalThis.HTMLElement.prototype;
  if (proto && typeof proto.click === "function") {
    const orig = proto.click;
    const namespace = Object.getOwnPropertyDescriptor(Element.prototype, "namespaceURI").get;
    const click = function () {
      if (namespace.call(this) !== "http://www.w3.org/1999/xhtml") throw new TypeError("Illegal invocation");
      let dispatched;
      const observe = (event) => { dispatched = event; };
      add.call(this, "click", observe, true);
      try {
        const result = orig.call(this);
        finish(dispatched);
        return result;
      } finally { remove.call(this, "click", observe, true); }
    };
    Object.defineProperty(proto, "click", {value: __documentFunction(click, "click", 0),
      writable: true, enumerable: true, configurable: true});
    const anchor = globalThis.HTMLAnchorElement && globalThis.HTMLAnchorElement.prototype;
    if (anchor) delete anchor.click;
  }
})();

"##,
    include_str!("window_location.js"),
    include_str!("indexeddb.js"),
    r##"

// Document metadata is live and owned by Document.prototype; native body/head
// accessors keep their original tree callbacks. location remains an own property
// as in HTML documents, while inherited metadata checks the actual receiver.
__defineDocumentAccessor("referrer", state => state.referrer);
__defineDocumentAccessor("URL", state => state.inactive ? state.url : state.frame ? state.frame.location : state.window.location.href);
__defineDocumentAccessor("documentURI", state => state.inactive ? state.url : state.frame ? state.frame.location : state.window.location.href);
"##,
    include_str!("document_base.js"),
    include_str!("iframe_permissions_policy.js"),
    r##"
(() => {
  const d = globalThis.document;
  if (!d) return;
  try { if (typeof d.hasFocus !== "function") d.hasFocus = () => true; } catch (_) {}
  try { if (typeof d.open !== "function") d.open = () => d; } catch (_) {}
  try { if (typeof d.close !== "function") d.close = () => {}; } catch (_) {}
})();

"##,
    include_str!("dom_traversal.js"),
    r##"
// Viewport / screen globals — no real rendering surface here, but analytics and
// responsive code read them (PostHog `.split`/`.height` on undefined throws → loops
// forever). Sensible desktop defaults.
(() => {
  const set = (k, v) => {
    if (typeof globalThis[k] === "undefined") {
      try { globalThis[k] = v; } catch (_e) {}
    }
  };
  // Window/viewport geometry, kept physically coherent with the screen:
  //   screen.height >= availHeight >= outerHeight >= innerHeight   (the window fits ON the
  // screen; the viewport fits IN the window under the tab strip + omnibox). Widths are equal
  // (Chrome has no left/right window chrome; the scrollbar lives inside inner). A window taller
  // than its screen — or equal inner/outer height — is impossible and a tell. `screen` was set
  // earlier in this bootstrap, so derive the defaults from it and clamp to fit.
  const __chromeH = 88; // ~40px tab strip + ~48px toolbar (no bookmarks bar)
  const __scr = globalThis.screen || {};
  const __availW = typeof __scr.availWidth === "number" ? __scr.availWidth : 1920;
  const __availH = typeof __scr.availHeight === "number" ? __scr.availHeight : 1055;
  // Outer window: default to the available screen area (a maximized-ish window), never larger.
  const __ow = Math.min(__pick("outerWidth", Math.min(1280, __availW)), __availW);
  const __oh = Math.min(__pick("outerHeight", Math.min(800 + __chromeH, __availH)), __availH);
  // Inner viewport: window minus chrome (height) and equal width; never larger than the window.
  const __iw = Math.min(__pick("innerWidth", __ow), __ow);
  const __ih = Math.min(__pick("innerHeight", Math.max(__oh - __chromeH, 0)), __oh);
  set("innerWidth", __iw);
  set("innerHeight", __ih);
  set("outerWidth", __ow);
  set("outerHeight", __oh);
  set("devicePixelRatio", 1);
  set("screenX", 0);
  set("screenY", 0);
  set("scrollX", 0);
  set("scrollY", 0);
  set("pageXOffset", 0);
  set("pageYOffset", 0);
  set("scroll", () => {});
  set("scrollTo", () => {});
  set("scrollBy", () => {});
  set("screen", {
    width: 1280, height: 800, availWidth: 1280, availHeight: 800,
    colorDepth: __colorDepth, pixelDepth: __pixelDepth,
    orientation: { type: "landscape-primary", angle: 0, addEventListener() {}, removeEventListener() {} },
  });
  // visualViewport tracks the layout viewport (unpinched) — must equal innerWidth/innerHeight,
  // else `visualViewport.width !== innerWidth` is an incoherence tell. Derive from the values
  // set just above rather than repeating a stale 1280x800.
  set("visualViewport", {
    width: __iw, height: __ih, scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0,
    addEventListener() {}, removeEventListener() {}, dispatchEvent() { return false; },
  });
})();
"##,
    include_str!("window_viewport.js"),
    r##"

// `Node.prototype.replaceChild(new, old)` — jQuery's `replaceWith`/`domManip` call
// it; the DOM binding omits it. All wrapped elements share one template prototype,
// so define `replaceChild` there (from the `insertBefore` + `removeChild` the
// binding does provide). Guard against polluting `Object.prototype`.
(() => {
  var d = globalThis.document;
  if (!d || typeof d.createElement !== "function") return;
  var probe = d.createElement("div");
  if (!probe || typeof probe.insertBefore !== "function") return;
  var proto = Object.getPrototypeOf(probe);
  if (!proto || proto === Object.prototype) return;
  if (typeof proto.replaceChild !== "function") {
    proto.replaceChild = function (newChild, oldChild) {
      this.insertBefore(newChild, oldChild);
      this.removeChild(oldChild);
      return oldChild;
    };
  }
})();

// DOM interface constructors — React / emotion / many bundles do
// `x instanceof HTMLElement` (etc.) at load. If the constructor global is
// undefined, `instanceof` throws ("Right-hand side of 'instanceof' is not an
// object") and aborts the ENTIRE script bundle (Nike's whole React app failed this
// way). Define them (only if absent) with a duck-typed `Symbol.hasInstance` so the
// checks resolve correctly against our wrapped nodes by `nodeType`, rather than
// throwing.
(() => {
  var def = function (k, pred) {
    if (typeof globalThis[k] !== "undefined") return;
    var C = function () {};
    try { Object.defineProperty(C, Symbol.hasInstance, { value: pred, configurable: true }); } catch (_e) {}
    try { globalThis[k] = C; } catch (_e) {}
  };
  var nodeAt = function (t) { return function (x) { return !!x && x.nodeType === t; }; };
  var element = nodeAt(1);
  def("EventTarget", function (x) { return !!x && typeof x.addEventListener === "function"; });
  def("Node", function (x) { return !!x && typeof x.nodeType === "number"; });
  def("Element", element);
  def("CharacterData", function (x) { return !!x && (x.nodeType === 3 || x.nodeType === 8); });
  def("Text", nodeAt(3));
  def("Comment", nodeAt(8));
  def("Document", nodeAt(9));
  def("DocumentFragment", nodeAt(11));
  def("Window", function (x) { return x === globalThis; });
  def("Event", function (x) { return !!x && typeof x.type === "string" && ("target" in x || "bubbles" in x); });
  // Every concrete HTML*Element frameworks branch on is just an Element here.
  [
    "HTMLElement", "HTMLUnknownElement", "HTMLDivElement", "HTMLSpanElement",
    "HTMLAnchorElement", "HTMLInputElement", "HTMLButtonElement", "HTMLImageElement",
    "HTMLIFrameElement", "HTMLCanvasElement", "HTMLFormElement", "HTMLScriptElement",
    "HTMLStyleElement", "HTMLLinkElement", "HTMLTemplateElement", "HTMLTextAreaElement",
    "HTMLSelectElement", "HTMLOptionElement", "HTMLUListElement", "HTMLOListElement",
    "HTMLLIElement", "HTMLHeadingElement", "HTMLParagraphElement", "HTMLTableElement",
    "HTMLTableRowElement", "HTMLTableCellElement", "HTMLLabelElement", "HTMLPreElement",
    "SVGElement", "SVGSVGElement",
  ].forEach(function (k) { def(k, element); });
})();

// `import.meta` shim. A turbopack/webpack DEV runtime injects scripts that read
// `import.meta.url` (and friends), but the pump first compiles ordinary scripts as
// classic V8 scripts, which reject `import.meta` with a SyntaxError ("Cannot use
// 'import.meta' outside a module"), which aborted the whole chunk. There's no module
// record to attach a real `import.meta` to, so expose a stand-in global the script
// rewrite below maps `import.meta` onto. `url` is the page URL; `env` is empty (no
// build-time define table headless); `resolve` echoes the spec back as an absolute URL.
__G.importMeta = {
  get url() { return (globalThis.location && globalThis.location.href) || ""; },
  env: {},
  resolve(spec) { try { return new globalThis.URL(spec, globalThis.location.href).href; } catch (_e) { return String(spec); } },
};

// --- hydration pump: the browser's script-loading model -----------------------
// Real SPAs (Next.js/webpack) don't ship their code inline — they BOOT a tiny
// runtime that injects more <script src> chunks at runtime and waits for each
// chunk's `onload` before continuing (webpack's `__webpack_require__.e`). A node
// DOM that merely *appends* the <script> node never runs it, so the loader
// promise hangs and the app never mounts. So: execute each <script> element once
// (inline → host compilation; external → fetch then host compilation), and fire
// load/error so the loader resolves. `__G.hydrate()` drives this to quiescence.
const __resourceJSONParse = JSON.parse;
const __resourceThen = Function.prototype.call.bind(Promise.prototype.then);
// Parse order, including parser scripts inside declarative shadow roots.
const __initialResourceScripts = ops.op_parser_scripts(__document);
let __replacingDocumentContent = false;
let __replacementParserPreparations = new WeakMap();
const __replacementParserDelete = Function.prototype.call.bind(WeakMap.prototype.delete);
__G.dispatchAnchorDefault = (_node, event) => ops.op_auxiliary_anchor_default(event);
ops.op_set_host_capabilities({replaceDocumentContent:html=>{
  let scripts;
  __resourceDocumentGeneration++;
  __resources=new __resourceMapConstructor();
  __replacementParserPreparations=new __resourceMapConstructor();
  __resourcePromises=new __resourceSetConstructor();
  __orderedDynamicScripts=__initialDynamicScriptGate;
  __replacingDocumentContent=true;
  try{
    scripts=ops.op_replace_document_content(__document,html);
    __resetParserResourceGates(scripts);
    // Native replacement bypasses the guest insertion delegates.
    ops.op_frame_host_helper(__document,"syncFrameConnections",[__document]);
  }
  finally{__replacingDocumentContent=false;}
  __initialResourceScripts.length=0;
  for(let index=0;index<scripts.length;index++)__initialResourceScripts[index]=scripts[index];
  __resourceMutationEpoch++;
  __resetFontReadiness();
}});
const __initialDynamicScriptGate = Promise.resolve();
const __resourceMapConstructor = WeakMap, __resourceSetConstructor = Set;
let __orderedDynamicScripts = __initialDynamicScriptGate;
let __resources = new __resourceMapConstructor();
let __resourcePromises = new __resourceSetConstructor();
let __resourceDocumentGeneration = 0;
const __resourceSheetConstructor = CSSStyleSheet;
const __resourceSheetRules = ops.op_interface_record_get(document).cssHost.readRules;
// Image load state is published to the binding's HTMLImageElement.prototype accessors
// (complete/naturalWidth/naturalHeight/currentSrc); page JS cannot reach this record.
const __imageHost = ops.op_interface_record_get(document).imageHost;
__G.screenshotImageMetadata = () => ops.op_screenshot_image_metadata(__document, false);
__G.clearScreenshotImageMetadata = () => ops.op_screenshot_image_metadata(__document, true);
// width/height/x/y read the rendered box from surf's native live layout (turbo-dom#26):
// null while the image is not being rendered; a layout this snapshot cannot supply reads
// as not rendered (the attribute / natural size) rather than throwing from an IDL getter.
__imageHost.setLayoutQuery(image=>{try{return ops.op_live_image_box(image);}catch(_){return null;}});
const __resourceStyleRequests = new WeakMap();
const __resourceCSSHosts = new WeakMap();
const __resourceCompatMode=Object.getOwnPropertyDescriptor(Document.prototype,"compatMode").get;
const __resourceAttribute=Element.prototype.getAttribute;
const __resourceTagName=Object.getOwnPropertyDescriptor(Element.prototype,"tagName").get;
const __resourceLocalName=Object.getOwnPropertyDescriptor(Element.prototype,"localName").get;
const __resourceIndexOf=Function.prototype.call.bind(Array.prototype.indexOf);
const __resourceListLength=Object.getOwnPropertyDescriptor(NodeList.prototype,"length").get;
const __resourceListItem=NodeList.prototype.item;
const __resourceListApply=Reflect.apply;
const __resourceScriptAsync=Object.getOwnPropertyDescriptor(HTMLScriptElement.prototype,"async").get;
const __resourceText=Object.getOwnPropertyDescriptor(Node.prototype,"textContent").get;
const __resourceNativeOwner=Function.prototype.call.bind(Object.getOwnPropertyDescriptor(Node.prototype,"ownerDocument").get);
const __resourceNativeBase=Function.prototype.call.bind(Object.getOwnPropertyDescriptor(Node.prototype,"baseURI").get);
const __resourceDocumentQuery=Document.prototype.querySelectorAll;
const __resourceCompare=Node.prototype.compareDocumentPosition;
"##,
    include_str!("parser_resource_gates.js"),
    r##"
let __resourceMutationEpoch = 0;
const __resourceBaseURL=Object.getOwnPropertyDescriptor(Node.prototype,"baseURI").get;
const __documentURL=Object.getOwnPropertyDescriptor(Document.prototype,"URL").get;
const __documentFirstElementChild=Object.getOwnPropertyDescriptor(Document.prototype,"firstElementChild").get;
const __elementFirstElementChild=Object.getOwnPropertyDescriptor(Element.prototype,"firstElementChild").get;
const __elementNextElementSibling=Object.getOwnPropertyDescriptor(Element.prototype,"nextElementSibling").get;
"##,
    include_str!("compression_dictionary.js"),
    include_str!("canvas_snapshot.js"),
    r##"
function __cssHost(doc) {let host=__intrinsicApply(__intrinsicWeakGet,__resourceCSSHosts,[doc]);if(!host){host=ops.op_interface_record_get(doc).cssHost;__intrinsicApply(__intrinsicWeakSet,__resourceCSSHosts,[doc,host]);}return host;}
function __cssOriginClean(response) {return response.originClean===true;}
function __validSheetResponse(response, doc, clean) {const mime=(response.contentType||"").split(";")[0].trim().toLowerCase();if (mime==="text/css") return true; if ((response.url||"").startsWith("blob:")) return false; return !response.nosniff && (__resourceCompatMode.call(doc)==="BackCompat" && clean || __cssHost(doc).looksLikeCSS(response.text));}
function __fireResourceEvent(el, kind, win = globalThis) {
  let ev;
  try { ev = new __hostEvent(kind); } catch (_) { ev = {type:kind}; }
  try { ops.op_dispatch_host_event(ev, el); } catch (_) {}
}
function __trackResource(promise) {
  const promises=__resourcePromises;
  __intrinsicApply(__intrinsicSetAdd, promises, [promise]);
  __promiseFinally(promise, () => __intrinsicApply(__intrinsicSetDelete, promises, [promise]));
  return promise;
}
function __resourceNow() { return __perfNow(); }
function __recordResource(win, url, kind, start) {
  // `win` is this realm's own window (each frame runs its own bootstrap).
  const ns = __G;
  if (ns && typeof ns.recordResourceTiming === "function") ns.recordResourceTiming(url, kind, start, __resourceNow(win));
}
async function __loadSheetImports(sheet, source, win, depth = 0) {
  if (!sheet || depth >= 16) return;
  const request=__intrinsicApply(__intrinsicWeakGet,__resourceStyleRequests,[sheet])||{mode:"no-cors",credentials:"include",document:__document};
  const rules=__resourceSheetRules(sheet);
  for(let index=0;index<rules.length;index++) {
    const rule=rules[index];
    const info=__cssHost(request.document).readRule(rule);
    if (info.type !== 3 || !info.href) continue;
    const url = new URL(info.href, source).href;
    const start = __resourceNow(win);
    let recorded = false;
    try {
      const response = __resourceResponse(await __fetchFromSource(url, {destination:"style",mode:"no-cors",credentials:request.credentials}, source));
      if (!response.ok || !__validSheetResponse(response,request.document,__cssOriginClean(response,request.document.URL,"no-cors"))) { __recordResource(win, url, "css", start); recorded=true; continue; }
      const text = response.text;
      __recordResource(win, url, "css", start);recorded=true;
      const child = new __resourceSheetConstructor();
      __cssHost(request.document).attachImport(rule,child,response.url||url,text,request.originClean!==false && __cssOriginClean(response,request.document.URL,"no-cors"));
      __resourceStyleRequests.set(child,{...request,originClean:request.originClean!==false&&__cssOriginClean(response,request.document.URL,"no-cors")});
      await __loadSheetImports(child, url, win, depth + 1);
    } catch (_) { if(!recorded)__recordResource(win, url, "css", start); }
  }
}
function __imageSource(src, source) {try{return new URL(src,source).href;}catch(_){return src;}}
// The source an <img> loads: turbo-dom-browser-env's selection (turbo-dom#71: <picture>
// sources by media and type, srcset x / w descriptors against sizes, for this window's
// viewport and devicePixelRatio) as {url (absolute), density}; and the name live layout keys
// the box's image by (src, else the first srcset candidate, as turbo-dom-layout names it).
function __imageChoice(el, win) {
  const src = __resourceAttribute.call(el, "src") || "";
  const srcset = __resourceAttribute.call(el, "srcset") || "";
  const key = src.trim() ? src : srcset.split(",")[0].trim().split(/\s+/)[0];
  const chosen = __imageHost.selectSource(el, {viewportWidth: Number(win.innerWidth) || 0,
    viewportHeight: Number(win.innerHeight) || 0, devicePixelRatio: Number(win.devicePixelRatio) || 1});
  return chosen === null ? { url: "", density: 1, key } : { url: chosen.url, density: chosen.density, key };
}
function __imageLoaded(el, choice, result, url) {
  const loaded = !!(result && result.ok);
  // A density-selected image reports (and lays out at) the binding's density-corrected size.
  const size = loaded ? __imageHost.naturalSize(result.width, result.height, choice.density) : null;
  const width = size ? size.naturalWidth : 0, height = size ? size.naturalHeight : 0;
  ops.op_live_image_loaded(el,choice.key,width,height,loaded&&result.ratio>0?result.ratio:0);
  __imageHost.setState(el,loaded?{complete:true,naturalWidth:width,naturalHeight:height,currentSrc:result.url}:{complete:true,naturalWidth:0,naturalHeight:0,currentSrc:url});
  return loaded;
}
// `parser`: a document-scan (parser) image, whose broken data: source is already
// complete at the first script read; a script-set one stays pending until its error.
// `restart`: a relevant mutation (HTML "update the image data": a src/srcset/sizes set, a
// <picture> source change), which reloads and fires load again even when the selected
// source is unchanged (turbo-surf#49); an insertion keeps an unchanged selection's load.
function __loadImage(el, win = globalThis, parser = false, restart = false) {
  const choice = __imageChoice(el, win), src = choice.url;
  const selection = src + "\n" + choice.density;
  const previous = __resources.get(el);
  if (previous && previous.src === selection && !restart) return previous.promise;
  const state = {src:selection,promise:null};
  __resources.set(el,state);
  if (!src) {__imageHost.setState(el,null);return state.promise=Promise.resolve();}
  const doc = __resourceNativeOwner(el);
  const source = __resourceNativeBase(el);
  const parserGate = __parserElementResourceGate(el);
  const currentSrc = __imageSource(src,source);
  // turbo-surf#38: a data: image is decoded synchronously, as Chrome loads it the moment
  // its source is set; its load/error event still fires as a later task.
  const data = /^data:/i.test(currentSrc);
  const decoded = data && ops.op_csp_request(doc,currentSrc,"img-src","") ? ops.op_decode_data_image(currentSrc) : null;
  if (!parserGate && (decoded && decoded.ok || data && parser)) __imageLoaded(el,choice,decoded,currentSrc);
  else __imageHost.setState(el,{complete:false,naturalWidth:0,naturalHeight:0,currentSrc});
  state.promise = __trackResource((async () => {
    let result = decoded;
    let assetToken = 0;
    const url = new URL(src, source).href, start = __resourceNow(win);
    try {
      await 0;
      if (!data && ops.op_csp_request(doc,url,"img-src","")) {
        assetToken = ops.op_begin_image_asset(el,choice.key,url);
        result = await ops.op_load_image(url, source,ops.op_csp_context(doc),JSON.stringify({...ops.op_document_cookie_site(doc),opaque_origin:ops.op_window_opaque(doc),blob_key:url.startsWith("blob:")?ops.op_blob_url_key(doc):undefined}),assetToken);
      }
    } catch (_) {}
    __recordResource(win, url, "img", start);
    if (parserGate) await parserGate;
    if (__resources.get(el) !== state) { ops.op_discard_image_asset(doc,assetToken); return; }
    const loaded = __imageLoaded(el,choice,result,url);
    ops.op_commit_image_asset(el,assetToken);
    __fireResourceEvent(el, loaded ? "load" : "error", win);
  })());
  return state.promise;
}
// The binding owns HTMLImageElement entirely (turbo-dom#23): the prototype's reflected
// src, decode() settling with imageHost, and the native Image() factory. Loads start
// from the document's mutation consumer below (a src/srcset record on any <img> this
// document owns, connected or not, and images inserted into its trees), and from
// loadDocumentResources for parser images, so no image carries own properties.
__G.loadDocumentResources = function(doc = __document, win = globalThis, before = null, onlyStyle = null) {
  if(doc!==__document || __intrinsicApply(__documentType,doc,[])!==9)throw new TypeError("Resource loading requires the owning native Document");
  if(!onlyStyle)__discoverDictionaries();
  const styles=__list();
  // The query is already in document order. Avoid a whole-tree position walk
  // for each parser resource, unless a resource hook changed that order.
  const epoch=__resourceMutationEpoch;
  const elements={__proto__:null,length:0};
  if(onlyStyle){elements[0]=onlyStyle;elements.length=1;}
  else{
    const selected=__resourceListApply(__resourceDocumentQuery,doc,[before?"link,img,style,script":"link,img,style"]);
    elements.length=__resourceListApply(__resourceListLength,selected,[]);
    for(let index=0;index<elements.length;index++)elements[index]=__resourceListApply(__resourceListItem,selected,[index]);
  }
  const cutoff=before?__resourceIndexOf(elements,before):-1;
  for (let index=0;index<elements.length;index++) {
    const el=elements[index];
    if(before){
      if(cutoff>=0&&epoch===__resourceMutationEpoch){if(index>=cutoff)break;}
      else if((__intrinsicApply(__resourceCompare,el,[before])&4)===0)continue;
    }
    const tag=__intrinsicApply(__resourceTagName,el,[]);
    if(tag==="SCRIPT"||__intrinsicApply(__resourceLocalName,el,[])==="script")continue;
    if (tag==="IMG") {__loadImage(el,win,true);continue;}
    if(tag==="STYLE"){
      const source=__intrinsicApply(__resourceText,el,[]);let state=__intrinsicApply(__intrinsicWeakGet,__resources,[el]);
      if(state&&state.src===source){__listPush(styles,state.promise);continue;}
      const sheet=__cssHost(doc).sheet(el);if(!sheet)continue;
      state={__proto__:null,src:source,promise:null};__intrinsicApply(__intrinsicWeakSet,__resources,[el,state]);__intrinsicApply(__intrinsicWeakSet,__resourceStyleRequests,[sheet,{mode:"no-cors",credentials:"include",document:doc,originClean:true}]);state.promise=__trackStyleResource(__loadSheetImports(sheet,__intrinsicApply(__resourceBaseURL,doc,[])||ops.op_document_request_url(),win));
      __listPush(styles,state.promise);continue;
    }
    if (!(__resourceAttribute.call(el,"rel")||"").toLowerCase().split(/\s+/).includes("stylesheet") || el.disabled) continue;
    const href=__resourceAttribute.call(el,"href");if(!href)continue;
    const url=new URL(href,__resourceBaseURL.call(doc)||ops.op_document_request_url()).href;
    let state=__resources.get(el);
    if(!state||state.src!==url){
      state={src:url,promise:null};__resources.set(el,state);
      state.promise=__trackStyleResource((async()=>{
        const start = __resourceNow(win);
        let recorded = false,receivedResponse=false;
        try {
          const crossOrigin=__resourceAttribute.call(el,"crossorigin");
          const request={mode:crossOrigin===null?"no-cors":"cors",credentials:crossOrigin===null||crossOrigin.toLowerCase()==="use-credentials"?"include":"same-origin",document:doc};
          const response=__resourceResponse(await __fetchFromSource(url,{destination:"style",mode:request.mode,credentials:request.credentials,referrerPolicy:__resourceAttribute.call(el,"referrerpolicy")||"",integrity:__resourceAttribute.call(el,"integrity")||""},ops.op_document_request_url()));
          receivedResponse=true;
          const text=response.text;
          __recordResource(win, url, "link", start);recorded=true;
          if(!response.ok)throw new Error("Stylesheet request failed");
          if(!__validSheetResponse(response,doc,__cssOriginClean(response,doc.URL||win.location.href,request.mode))) {
            // Chrome: a blob response that fails the strict MIME check still loads
            // an empty, disabled sheet (fires "load", no rules apply); for other
            // schemes the existing error path fires "error" with no sheet.
            if((response.url||url).startsWith("blob:")) {
              // The blob response is same-origin, so the attached empty sheet
              // stays clean — cssRules reads an empty RuleList (no SecurityError).
              __cssHost(doc).attachLinked(el,"",response.url||url,__cssOriginClean(response,doc.URL||win.location.href,request.mode));
              if(__resources.get(el)===state)__fireResourceEvent(el,"load",win);
              return;
            }
            throw new Error("Stylesheet request failed");
          }
          if(__resources.get(el)!==state)return;
          const sheet=__cssHost(doc).attachLinked(el,text,response.url||url,__cssOriginClean(response,doc.URL||win.location.href,request.mode));
          __resourceStyleRequests.set(sheet,{...request,originClean:__cssOriginClean(response,doc.URL||win.location.href,request.mode)});
          await __loadSheetImports(sheet,url,win);
          __fireResourceEvent(el,"load",win);
        }catch(error){if(!recorded)__recordResource(win,url,"link",start);if(__resources.get(el)===state){const failure=__resourceFailure(error);if(!failure?.integrityBlocked&&(receivedResponse||failure?.responseReceived&&!failure.policyBlocked))__cssHost(doc).attachLinked(el,"",url,false);__fireResourceEvent(el,"error",win);}}
      })());
    }
    __listPush(styles,state.promise);
  }
  return __framePromiseAll(styles);
};
__G.pendingResourceCount=()=>__resourcePromises.size+__dictionaryPending+__dictionaryTaskCount;
"##,
    include_str!("font_resource_readiness.js"),
    r##"
__G.documentLoadReady=()=>{
  __fontLoadResources();
  if(__setSize(__resourcePromises)!==0||ops.op_frame_pending()!==0)return false;
  return __setSize(__resourcePromises)===0;
};
const __documentResourcesSettled=()=>{const pending=__list();__intrinsicApply(__intrinsicSetEach,__resourcePromises,[promise=>__listPush(pending,promise)]);return __framePromiseAll(pending);};
__G.waitForDocumentResources=async()=>{__fontLoadResources();await __documentResourcesSettled();__fontLoadResources();await __documentResourcesSettled();};
function __fireScriptEvent(el, kind, err) {
  // Use the same private native event path as image and stylesheet loads.
  // Plain records are not Events and cannot reach addEventListener handlers.
  __fireResourceEvent(el, kind, globalThis);
}
// Rewrite `import.meta` (a SyntaxError in a classic script) onto the namespaced importMeta
// stub the dev HMR runtime reads (`.url`/`.env`). Whether a chunk is a REAL ES module is
// NOT decided by a regex here — a regex matches `import`/`export` inside comments + strings
// too (e.g. a vendored package's JSDoc `import {X} from 'y'`), which would wrongly route a
// CLASSIC turbopack chunk through the deno_core module pump and load it in a SEPARATE
// module graph → a DUPLICATE module instance (a second react-dom, whose event-system keys
// don't match the DOM's → portal/delegated onClick never fires). Instead `__G.execScriptEl`
// first queues classic compilation; only a genuine module-syntax SyntaxError (thrown at PARSE, before any
// code runs) routes the chunk to the module pump. Let V8 be the parser, not a regex.
__G.rewriteEsmForClassic = function (code) {
  if (typeof code !== "string" || !code) return code;
  if (__regexpTest(/import\s*\.\s*meta/, code)) {
    // An inline stand-in (the engine namespace is not page-reachable, turbo-dom#222).
    code = code.replace(/import\s*\.\s*meta/g, "({get url(){return (globalThis.location&&globalThis.location.href)||\"\"},env:{},resolve(s){try{return new globalThis.URL(s,globalThis.location.href).href}catch(_e){return String(s)}}})");
  }
  return code;
}
ops.op_set_host_capabilities({
  reportClassicScriptError:(error,details)=>{
    const event=new __hostErrorEvent("error",{cancelable:true,error,...details});
    ops.op_dispatch_host_event(event,globalThis);
  }});
const __frameScriptElements=Array.from(__resourceDocumentQuery.call(__document,"script"));
ops.op_set_host_capabilities({frameParserScriptDone:index=>{const element=__frameScriptElements[index];if(element)__finishParserResourceScript(element);},fireFrameScript:(index,kind)=>{const element=__frameScriptElements[index];if(element)__fireScriptEvent(element,kind);},frameScriptElement:index=>__frameScriptElements[index] || null,frameScriptDocument:()=>__document});
const __moduleStaging = ops.op_module_staging_enabled();
const __moduleWaiters = new Map();
__G.cancelModuleGraphs = () => {for(const waiters of __moduleWaiters.values()){for(const waiter of waiters){if(!waiter.done){waiter.done=true;waiter.resolve();}}}__moduleWaiters.clear();};
function __reportModuleError(waiter, details) {
  "use strict";
  if (waiter.reported) return;
  const error = details?.error || waiter.error;
  if (!error) return;
  waiter.reported = true;
  const location = String(error.stack || "").match(/(https?:\/\/[^\s)]+):(\d+):(\d+)/);
  const event = new __hostErrorEvent("error", {
    cancelable:true, error,
    message:"Uncaught " + String(error),
    filename:details?.filename || location?.[1] || waiter.specifier,
    lineno:details?.lineno || (location ? Number(location[2]) : 0),
    colno:details?.colno || (location ? Number(location[3]) : 0),
  });
  ops.op_dispatch_host_event(event, globalThis);
}
function __completeModuleWaiter(waiter, ready, details) {
  if (waiter.done) return;
  waiter.done = true; waiter.ready = ready;
  if (ready) {
    __reportModuleError(waiter, details);
    if (waiter.external) __fireScriptEvent(waiter.element, "load");
  } else __fireScriptEvent(waiter.element, "error");
  waiter.resolve();
}
const __completeModuleGraph = (specifier, ready, details) => {
  const waiters = __moduleWaiters.get(specifier);
  if (!waiters) return;
  __moduleWaiters.delete(specifier);
  for (const waiter of waiters) __completeModuleWaiter(waiter, ready, details);
};
ops.op_set_host_capabilities({completeModuleGraph:__completeModuleGraph});
function __resourceScriptAttributes(prepared) {
  const attributes = __recordCreate(null);
  for (let index = 0; index < prepared.attributes.length; index++) {
    const pair = prepared.attributes[index];
    attributes[pair[0]] = pair[1];
  }
  return attributes;
}
function __prepareResourceScript(el) {
  const prepared=__intrinsicApply(__intrinsicWeakGet,__replacementParserPreparations,[el]);
  if(prepared){
    __replacementParserDelete(__replacementParserPreparations,el);
    return prepared;
  }
  return ops.op_prepare_resource_script(__document, el);
}
const __executeResourceScript = async function (el, preparation = null, executionGate = null) {
  const generation=__resourceDocumentGeneration;
  if (!el || !ops.op_document_scripts_allowed(__document)) return;
  const prepared = preparation || __prepareResourceScript(el);
  if (!prepared) return;
  const attributes = __resourceScriptAttributes(prepared);
  if (prepared.kind === "importmap" || prepared.kind === "speculationrules") return;
  if (prepared.src === "") { __fireScriptEvent(el, "error"); return; }
  const get = (name) => attributes[name] ?? null;
  // Module-capable browsers SKIP `<script nomodule>` (they run the module build
  // instead). We support module scripts, so honor it: otherwise we force-run a
  // page's legacy polyfill bundle (e.g. Next's core-js `polyfill-nomodule`), which
  // overwrites native Promise/queueMicrotask with impls whose microtask scheduler
  // is inert in this env — promises never settle and the render never commits.
  if (prepared.kind !== "module" && get("nomodule") !== null) return;
  const parserType=prepared.kind;
  let stylesheetGate=null;
  if(prepared.parserInserted) {
    // Claim above before awaiting styles, so load handlers cannot run this script twice.
    // Parser-visible resource effects wait until this script installs its listeners.
    const external=!!get("src"),module=parserType==="module";
    const deferred=!prepared.asynchronous&&(module||external&&get("defer")!==null);
    const resources=__G.loadDocumentResources(__document,globalThis,deferred?null:el);
    if(!prepared.asynchronous||!(external||module)) {
      // Styles block classic execution, not its network download.
      if(external&&!module)stylesheetGate=resources;
      else await resources;
    }
  }
  if(generation!==__resourceDocumentGeneration)return;
  let absoluteSource="";
  try { if(get("src"))absoluteSource=new URL(get("src"),__baseApply(__resourceBaseURL,__document,[])).href; }
  catch (_) { __fireScriptEvent(el,"error"); return; }
  const parserScripts=__intrinsicApply(__resourceDocumentQuery,__document,["script"]);
  let parserIndex=-1;
  for(let index=0,count=__intrinsicApply(__resourceListLength,parserScripts,[]);index<count;index++)if(__intrinsicApply(__resourceListItem,parserScripts,[index])===el){parserIndex=index;break;}
  if(!ops.op_csp_script(__document,el,parserIndex<0?4294967295:parserIndex,absoluteSource,prepared.source)){
    if(absoluteSource)__fireScriptEvent(el,"error");return;
  }
  // ES modules (`<script type="module">`) run through the Rust module pump (a real
  // module graph + loader), with concurrent graph loading rather than classic eval.
  if (prepared.kind === "module") {
    const src = get("src");
    const specifier = src ? new URL(src, __baseApply(__resourceBaseURL,__document,[])).href
      : ops.op_inline_module(el, prepared.source, __baseApply(__resourceBaseURL,__document,[]), document.URL);
    ops.op_module_credentials(el,specifier);
    // Graph admission releases script lifecycle independently of import(),
    // whose promise still waits for top-level await.
    const waiter = {element:el, external:!!src, specifier, done:false, ready:false, error:null, reported:false};
    const gate = new Promise(resolve => {waiter.resolve = resolve;});
    if (__moduleStaging) {
      const waiters = __moduleWaiters.get(specifier) || [];
      waiters.push(waiter); __moduleWaiters.set(specifier, waiters);
    }
    import(specifier).then(() => {
      if (!__moduleStaging) __completeModuleWaiter(waiter, true, null);
    }, error => {
      waiter.error = error;
      if (!__moduleStaging) __completeModuleWaiter(waiter, false, null);
      else if (waiter.done && waiter.ready) __reportModuleError(waiter, null);
      __print("module error (" + __resourceDiagnosticSource(specifier,error) + "): " + __resourceDiagnosticError(error) + "\n");
    });
    return __trackResource(gate);
  }
  // Native preparation has already checked all classic JavaScript MIME aliases.
  const src = get("src");
  let downloaded=false,mutedErrors=false;
  try {
    let code, sourceURL=__intrinsicApply(__documentURL,__document,[]);
    if (src) {
      const abs = new URL(src, globalThis.location.href).href;
      const start = __resourceNow(globalThis);
      try {
        const cross=get("crossorigin");
        const res = await __fetchFromSource(abs, { destination: "script", mode: cross===null?"no-cors":"cors", credentials:cross!==null&&cross.toLowerCase()!=="use-credentials"?"same-origin":"include",nonce:ops.op_csp_nonce(el),integrity:get("integrity")||"" }, ops.op_document_request_url());
        const resource=__resourceResponse(res);
        if (!resource.ok) { __fireScriptEvent(el, "error"); return; }
        code = resource.text; sourceURL=resource.url; downloaded=true; mutedErrors=resource.mutedErrors;
      } finally { __recordResource(globalThis, abs, "script", start); }
    } else {
      code = prepared.source;
    }
    if (stylesheetGate) await stylesheetGate;
    if (executionGate) await executionGate;
    if(generation!==__resourceDocumentGeneration)return;
    // Legacy classic bundles retain their import.meta compatibility rewrite.
    // Import/export parse failures move the original text to Deno's real graph;
    // explicit module elements use the separate standards path above.
    const __orig = code;
    code = __G.rewriteEsmForClassic(code);
    // Set document.currentScript to THIS element during execution, like a browser.
    // Turbopack/webpack chunk runtimes do `TURBOPACK.push([document.currentScript, …])`
    // to correlate each chunk with the element that loaded it — a single static
    // currentScript makes every chunk look identical and the module graph never
    // resolves. Restore the prior value after (nested injects during eval).
    try {
      await ops.op_queue_classic_script(__document, code, sourceURL, !src, mutedErrors, el, prepared.inShadowTree);
    } catch (e) {
      // A genuine ES module? Classic V8 throws a module-syntax SyntaxError at PARSE time —
      // before ANY code runs — so it's safe to re-run through the module pump (a real module
      // graph + loader). This is the ONLY signal we route on: text that merely LOOKS like
      // import/export (in a comment/string of a classic turbopack chunk) parses + runs fine
      // here, so it stays classic (avoids a duplicate module instance — see __G.rewriteEsmForClassic).
      const msg = String((e && e.message) || e);
      if (e instanceof SyntaxError && /\b(import|export)\b|module/i.test(msg)) {
        // Keep the element: the module pump points document.currentScript at it during eval
        // so turbopack TURBOPACK.push([document.currentScript, …]) derives the right path.
        const abs = src ? sourceURL : "";
        (__G.esmSrcQueue || (__G.esmSrcQueue = [])).push({ src: abs, code: __orig, el: el });
        __fireScriptEvent(el, "load");
        return;
      }
      throw e; // real runtime error
    }
    if (src) __fireScriptEvent(el, "load");
  } catch (e) {
    if(src)__fireScriptEvent(el,downloaded?"load":"error");
    __print("script error (" + __resourceDiagnosticSource(src || "inline",e) + "): " + __resourceDiagnosticError(e) + "\n");
  }
};
__G.execScriptEl = (element, preparation = null, executionGate = null) => {
  const parserState = __intrinsicApply(__intrinsicWeakGet, __parserResourceScripts, [element]);
  if (parserState) parserState.started = true;
  const pending = __executeResourceScript(element, preparation, executionGate);
  __resourceThen(pending, () => __finishParserResourceScript(element), () => __finishParserResourceScript(element));
  return pending;
};
function __startResourceScript(element, prepared) {
  // Replacement insertion callbacks precede the returned parser-order queue.
  // Preserve native preparation instead of starting parser work as dynamic IO.
  if(__replacingDocumentContent && prepared?.parserInserted){
    __intrinsicApply(__intrinsicWeakSet,__replacementParserPreparations,[element,prepared]);
    return;
  }
  if (!prepared || prepared.kind === "importmap" || prepared.kind === "speculationrules") return;
  const attributes = __resourceScriptAttributes(prepared);
  if (prepared.kind !== "module" && __recordOwn(attributes,"nomodule")) return;
  if (prepared.src === "") { __fireScriptEvent(element,"error"); return; }
  if (!prepared.src && prepared.kind !== "module" && !prepared.parserInserted) {
    if (!ops.op_document_scripts_allowed(__document) || !ops.op_csp_script(__document, element, 4294967295, "", prepared.source)) return;
    ops.op_execute_inline_script(__document, element, prepared.source, ops.op_document_request_url(), prepared.inShadowTree);
    return;
  }
  if (prepared.src && prepared.kind !== "module" && !prepared.parserInserted && !prepared.asynchronous) {
    const next = __G.execScriptEl(element, prepared, __orderedDynamicScripts);
    __orderedDynamicScripts = __resourceThen(next, undefined, () => {});
    __trackResource(next);
  } else __trackResource(__G.execScriptEl(element, prepared));
}
ops.op_set_host_capabilities({retireResourceDocument:()=>{__finishParserResourcePass(true);__initialResourceScripts.length=0;__frameScriptElements.length=0;__retireCspViolationTasks();__dictionaryRetireTasks();ops.op_retire_resource_document(__document,event=>__documentBaseMutation(event,()=>{}));}});
const __cspStyleSheetGetter=(()=>{
  for(let prototype=HTMLStyleElement.prototype;prototype;prototype=Object.getPrototypeOf(prototype)){
    const descriptor=Object.getOwnPropertyDescriptor(prototype,"sheet");
    if(descriptor && descriptor.get)return descriptor.get;
  }
  return null;
})();
const __cspStyleQuery=Element.prototype.querySelectorAll;
function __prepareCspStyleMutation(event){
  if(!__cspStyleSheetGetter)return;
  const prepare=element=>{if(__htmlPolicyElement(element,"style"))__baseApply(__cspStyleSheetGetter,element,[]);};
  for(let index=0;index<event.ancestors.length;index++)prepare(event.ancestors[index]);
  if(event.type==="childList")for(let index=0;index<event.added.length;index++){
    const node=event.added[index];
    if(__baseApply(__documentType,node,[])!==1)continue;
    prepare(node);
    const children=__baseApply(__cspStyleQuery,node,["style"]);
    for(let child=0;child<children.length;child++)prepare(children[child]);
  }
}
__initializeDocumentBase();
const __loadMutatedResources = __G.loadDocumentResources;
const __resourceApply = Reflect.apply;
const __resourceElementQuery = Element.prototype.querySelector;
const __resourceMutationAttributes = {__proto__: null, src:true, href:true, rel:true,
  type:true, media:true, disabled:true, integrity:true, crossorigin:true, referrerpolicy:true};
function __resourceElementKind(node) {
  return __resourceApply(__documentType,node,[]) === 1
    ? __resourceApply(__resourceTagName,node,[]) : "";
}
function __containsInsertedResource(node) {
  const kind=__resourceElementKind(node);
  return kind === "LINK" || kind === "IMG" || kind === "STYLE" ||
    kind !== "" && __resourceApply(__resourceElementQuery,node,["link,img,style"]) !== null;
}
const __imageMutationAttributes = {__proto__: null, src:true, srcset:true, sizes:true};
const __resourceElementQueryAll = Element.prototype.querySelectorAll;
const __resourceFragmentQueryAll = DocumentFragment.prototype.querySelectorAll;
// An <img> this document owns starts (or restarts) its load when its src or srcset
// changes, or when a tree inserts it, whether or not it is connected: Chrome loads
// `new Image().src = …`, detached innerHTML and createContextualFragment images alike.
// Images of other documents (template contents, DOMParser and createHTMLDocument
// documents) never load; __loadImage keeps an unchanged src's load.
function __ownedImage(node) {
  return __resourceElementKind(node)==="IMG" && __resourceNativeOwner(node)===__document;
}
function __startInsertedImages(node) {
  const type=__resourceApply(__documentType,node,[]);
  if(type!==1 && type!==11)return;
  if(__ownedImage(node))__loadImage(node,globalThis);
  const images=__resourceApply(type===1?__resourceElementQueryAll:__resourceFragmentQueryAll,node,["img"]);
  const length=__resourceListApply(__resourceListLength,images,[]);
  for(let index=0;index<length;index++){
    const image=__resourceListApply(__resourceListItem,images,[index]);
    if(__ownedImage(image))__loadImage(image,globalThis);
  }
}
// A <picture>'s <source> children take part in its image's selection (turbo-dom#71), so
// a source attribute change, or a child inserted into or removed from the picture,
// reselects the picture's own <img> children.
const __sourceMutationAttributes = {__proto__: null, srcset:true, sizes:true, media:true, type:true, width:true, height:true};
const __resourceParentNode = __G.domAccessor("parentNode", false, "Node");
function __reselectPicture(picture) {
  if(picture===null || __resourceElementKind(picture)!=="PICTURE")return;
  const images=__resourceApply(__resourceElementQueryAll,picture,[":scope > img"]);
  const length=__resourceListApply(__resourceListLength,images,[]);
  for(let index=0;index<length;index++){
    const image=__resourceListApply(__resourceListItem,images,[index]);
    if(__ownedImage(image))__loadImage(image,globalThis,false,true);
  }
}
function __imageMutation(event) {
  if (event.type === "attributes") {
    if (event.attributeNamespace!==null) return;
    if (__imageMutationAttributes[event.attributeName] && __ownedImage(event.target)) {
      // Importing replacement markup queues its initial detached src assignment.
      // An already-admitted parser load owns that same initial request.
      const initial=__replacingDocumentContent && event.oldValue===null &&
        !__listIncludes(event.ancestors,__document);
      __loadImage(event.target,globalThis,false,!initial);
    } else if (__sourceMutationAttributes[event.attributeName] && __resourceElementKind(event.target)==="SOURCE")
      __reselectPicture(__resourceApply(__resourceParentNode,event.target,[]));
  } else if (event.type === "childList") {
    for (let index=0; index<event.added.length; index++) __startInsertedImages(event.added[index]);
    if (event.added.length || event.removed.length) __reselectPicture(event.target);
  }
}
// Emotion inserts and edits many independent inline sheets during a commit.
// Reload that sheet alone; unusual resource-containing style subtrees keep the
// full scan so their nested links, images and dictionary admissions are preserved.
function __singleMutatedStyle(event) {
  let style=null;
  if(__resourceElementKind(event.target)==="STYLE")style=event.target;
  else if(event.type==="childList" && event.added.length===1 &&
    __resourceElementKind(event.added[0])==="STYLE")style=event.added[0];
  for(let index=0;index<event.ancestors.length;index++){
    const ancestor=event.ancestors[index];
    if(__resourceElementKind(ancestor)!=="STYLE")continue;
    if(style && style!==ancestor)return null;
    style=ancestor;
  }
  if(!style || __resourceApply(__resourceElementQuery,style,["link,img,style"])!==null)return null;
  return style;
}
function __resourceMutation(event) {
  // Native document.open removes the root through the trusted mutation stream.
  if(event.type === "childList" && event.target === __document && event.removed.length)
    ops.op_module_prefetch_reset(__document);
  if(event.type==="childList")for(let index=0;index<event.removed.length;index++)__dictionaryRemoved(event.removed[index]);
  __imageMutation(event);
  let connected = false, relevant = false;
  for (let index = 0; index < event.ancestors.length; index++) {
    const ancestor=event.ancestors[index];
    if (ancestor === __document) connected = true;
    if (event.type === "characterData" && __resourceElementKind(ancestor) === "STYLE") relevant=true;
  }
  if (!connected) return;
  if (event.type === "attributes") {
    const kind=__resourceElementKind(event.target);
    relevant = (kind === "LINK" || kind === "IMG" || kind === "STYLE") &&
      __recordOwn(__resourceMutationAttributes,event.attributeName);
  } else if (event.type === "childList") {
    relevant=__resourceElementKind(event.target) === "STYLE";
    for (let index=0; !relevant && index<event.added.length; index++)
      relevant=__containsInsertedResource(event.added[index]);
  }
  // Native IO can resume after a hydration round has ended. Admit newly
  // connected resources at their mutation; ordinary text/attribute edits do
  // not trigger a whole-document resource scan.
  if (relevant) __loadMutatedResources(__document,globalThis,null,__singleMutatedStyle(event));
}
ops.op_install_resource_consumer(__document, event => {
  __resourceMutationEpoch++;
  __prepareCspStyleMutation(event);
  __documentBaseMutation(event,element=>{
    const prepared=__prepareResourceScript(element);
    if(prepared)__startResourceScript(element,prepared);
  });
  __resourceMutation(event);
  __fontResourceInputsChanged();
}, __documentRuntimeState);
// Keep speculative module fetch separate from script preparation and evaluation.
const __moduleURL = URL;
const __moduleHref = Object.getOwnPropertyDescriptor(URL.prototype,"href").get;
function __prefetchModuleEntries(elements) {
  for (let index=0; index<elements.length; index++) {
    const element=elements[index];
    if (!__htmlPolicyElement(element,"script")) continue;
    const type=__intrinsicApply(__resourceAttribute,element,["type"]);
    const src=__intrinsicApply(__resourceAttribute,element,["src"]);
    if (__lower(__trim(type || ""))!=="module" || !src) continue;
    let absolute;
    try {
      const base=__intrinsicApply(__resourceBaseURL,element,[]);
      absolute=__intrinsicApply(__moduleHref,new __moduleURL(src,base),[]);
    } catch (_) {
      // Invalid entries fail at preparation, before deferred module evaluation.
      if(__prepareResourceScript(element))__fireScriptEvent(element,"error");
      continue;
    }
    const promise=ops.op_module_prefetch(element,absolute);
    __core.unrefOpPromise(promise);
  }
}
function __prefetchParserImages() {
  const images = __intrinsicApply(__resourceDocumentQuery, __document, ["img"]);
  const count = __intrinsicApply(__resourceListLength, images, []);
  for (let index = 0; index < count; index++) {
    __loadImage(__intrinsicApply(__resourceListItem, images, [index]), globalThis, true);
  }
}
// Run every not-yet-run <script> in DOM order, drain timers, repeat while new
// scripts appear or timers keep firing. Bounded by maxRounds (+ the render budget).
__G.hydrate = async function (maxRounds = 300, timerBudget = 200000, fireTimers = true) {
  let timersLeft = timerBudget; // total timer-callback budget across rounds — an app
  // whose scheduler never reaches idle (e.g. React polling a backend that never
  // answers) would otherwise spin until the render budget; cap it and return the
  // best-effort DOM rendered so far.
  for (let round = 0; round < maxRounds && timersLeft > 0; round++) {
    let ranScript = false;
    // Honor `defer`: a browser runs parser-blocking scripts as it reaches them and
    // holds `defer` scripts until after parsing, THEN runs them in document order.
    // Running in raw DOM order instead breaks the common pattern where an app's
    // `<script defer>` bundle sits EARLY in <head> but its (non-defer) framework
    // vendor script sits later — e.g. Nike defers `main.js` (byte ~88k) while
    // `react.js` is non-defer near </body> (~608k). Raw order runs `main` first →
    // `React is not defined` → the whole app never hydrates. So: non-defer scripts
    // first (document order), then `defer` scripts (document order). `async` isn't
    // deferred. New scripts injected mid-round re-partition on the next pass.
    const all = __list();
    for (let index = 0; index < __initialResourceScripts.length; index++) __listPush(all, __initialResourceScripts[index]);
    __initialResourceScripts.length = 0;
    if(!__G.isFrame)__frameScriptElements.length=0;
    const attribute = (element, name) => __intrinsicApply(__resourceAttribute, element, [name]);
    const isDeferred = element => __htmlPolicyElement(element,"script") && !__intrinsicApply(__resourceScriptAsync, element, []) &&
      (__lower(__trim(attribute(element,"type") || "")) === "module" ||
        attribute(element,"src") !== null && attribute(element,"defer") !== null);
    const ordered = __list();
    for (let index = 0; index < all.length; index++) if (!isDeferred(all[index])) __listPush(ordered, all[index]);
    for (let index = 0; index < all.length; index++) if (isDeferred(all[index])) __listPush(ordered, all[index]);
    let preloadsStarted = false;
    const startPreloads = () => {
      if (preloadsStarted) return;
      preloadsStarted = true;
      __prefetchModuleEntries(all);
      __prefetchParserImages();
    };
    let deferredExecution = null;
    let deferredDownloads = 0;
    for (let position = 0; position < ordered.length; position++) {
      const element = ordered[position];
      const prepared = __prepareResourceScript(element);
      if (!prepared) { __finishParserResourceScript(element, true); continue; }
      ranScript = true;
      if (__G.initialLoading && prepared.parserInserted && isDeferred(element)) __markDocumentInteractive();
      if (prepared.asynchronous && (prepared.src || prepared.kind === "module")) {
        __trackResource(__G.execScriptEl(element, prepared));
        startPreloads();
      }
      else if (prepared.kind !== "module" && prepared.src && isDeferred(element)) {
        // Download the next classic while its predecessor executes, retaining the
        // same preparation, CSP, credentials and integrity path as other scripts.
        deferredExecution = __G.execScriptEl(element, prepared, deferredExecution);
        startPreloads();
        if (++deferredDownloads === 8) {
          await deferredExecution;
          deferredDownloads = 0;
        }
      } else {
        if (deferredExecution) await deferredExecution;
        const execution = __G.execScriptEl(element, prepared);
        if(prepared.src || prepared.kind === "module")startPreloads();
        await execution;
        startPreloads();
      }
    }
    if (deferredExecution) await deferredExecution;
    __finishParserResourcePass();
    __G.loadDocumentResources();
    if (__G.initialLoading) __markDocumentInteractive();
    const fired = fireTimers ? __G.runTimers(__intrinsicMin(timersLeft, 5000)) : 0;
    timersLeft -= fired;
    if (fired) await undefined;
    if (!ranScript && fired === 0) break;
  }
};
// Retain the actual script pass in its owning Window across driver host-reply
// handoffs. Native task turns, not this Promise, own interaction timer execution.
let __interactionHydrate = null;
const __interactionHydrateState = () => {
  if (__interactionHydrate && __interactionHydrate.generation !== __resourceDocumentGeneration) __interactionHydrate = null;
  return __interactionHydrate;
};
const __observeInteractionHydrate = async (state, promise) => {
  try { await promise; }
  catch (error) { state.failed = true; state.error = error; }
  finally { state.pending = false; state.promise = null; }
};
const __startInteractionHydrate = () => {
  const current = __interactionHydrateState();
  if (current && (current.pending || current.failed)) return;
  const state = {generation:__resourceDocumentGeneration, pending:true, failed:false, error:null, promise:null};
  __interactionHydrate = state;
  state.promise = __G.hydrate(1, 1, false);
  __observeInteractionHydrate(state, state.promise);
};
const __interactionHydratePending = () => {
  const state = __interactionHydrateState();
  if (state && state.failed) {
    const error = state.error; state.failed = false; state.error = null;
    throw error;
  }
  return state && state.pending ? "1" : "0";
};
ops.op_set_host_capabilities({startInteractionHydrate:__startInteractionHydrate, interactionHydratePending:__interactionHydratePending});
// The parser pass of the initial load; the host's load gate polls its completion
// (turbo-surf#87: through these functions, not page-reachable `.finally`/globals).
let __initialHydrated = false;
__G.startInitialHydrate = () => {
  __initialHydrated = false;
  __promiseFinally(__G.hydrate(300, 200000, false), () => { __initialHydrated = true; });
};
__G.initialHydrateDone = () => __initialHydrated;
// The compatibility module queue contains only native-prepared classic scripts
// whose V8 parse failed on module syntax. Explicit modules use the import path.
__G.takeModuleScript = function () {
  // src chunks whose body was ESM, already fetched + queued by __G.execScriptEl. Both
  // `src` (its URL identity, for import resolution) and `code` (the fetched body) set.
  const q = __G.esmSrcQueue;
  if (q && q.length) {
    const item = q.shift();
    __G.currentModuleEl = item.el || null; // for document.currentScript during eval
    __G.moduleDescriptor = JSON.stringify({ src: item.src, code: item.code });
    return;
  }
  __G.currentModuleEl = null;
  __G.moduleDescriptor = "";
};
"##,
    include_str!("locator_dom.js"),
    r##"
// getByRole/getByText/getByLabel resolved IN the LIVE isolate, returning each match's
// document-order index (querySelectorAll('*') position) so the Playwright shim can dispatch
// on `*`[idx] in the SAME context. The shim used to resolve these over a re-serialized
// snapshot (turbo-surf-view's by_role/by_text/by_label) and dispatch the snapshot's idx onto
// the live DOM — but serialize→reparse can reorder elements (e.g. portal'd MUI Autocomplete
// options / dialogs), so the idx pointed at the WRONG live node (a wrapper, not the option),
// and the click never reached the option's onClick. Resolving here over the live DOM keeps
// the idx and the dispatch in one context. Mirrors the Rust matchers (aria.rs/locator.rs).
__G.tcGetBy = function (kind, value, name, root, options) {
  options = options || {};
  // `idx` is always the GLOBAL document-order position (so the shim dispatches on `*`[idx]).
  // `root` scopes matching to within elements matching that selector (descendant-or-self) —
  // backs `parentLocator.getByRole/getByText/getByLabel(...)`.
  const all = __G.tcLocatorAll();
  let inScope = null;
  if (root) {
    inScope = new Set();
    const roots = __G.tcLocatorQuery(document, root);
    for (let ri = 0; ri < roots.length; ri++) {
      inScope.add(roots[ri]);
      const sub = __G.tcLocatorQuery(roots[ri], "*");
      for (let si = 0; si < sub.length; si++) inScope.add(sub[si]);
    }
  }
  const attr = (el, n) => (el && el.getAttribute ? el.getAttribute(n) : null) || "";
  const roleOf = (el) => {
    const r = attr(el, "role");
    if (r) return r;
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "input") {
      const t = attr(el, "type").toLowerCase();
      return t === "checkbox" ? "checkbox" : t === "radio" ? "radio"
        : (t === "button" || t === "submit" || t === "reset") ? "button" : "textbox";
    }
    if (tag === "th" && /^(row|rowgroup)$/.test(attr(el, "scope"))) return "rowheader";
    return ({ a: "link", button: "button", select: "combobox", textarea: "textbox",
      h1: "heading", h2: "heading", h3: "heading", h4: "heading", h5: "heading", h6: "heading",
      img: "img", table: "table", thead: "rowgroup", tbody: "rowgroup", tfoot: "rowgroup",
      tr: "row", th: "columnheader", td: "cell", ul: "list", ol: "list", li: "listitem",
      nav: "navigation", main: "main", article: "article", aside: "complementary", fieldset: "group", option: "option"
    })[tag] || "generic";
  };
  const normalizeName = (value) => String(value || '').trim().replace(/\s+/g, ' ');
  const referenceName = (el) => {
    const label = normalizeName(attr(el, 'aria-label'));
    if (label) return label;
    if ((el.tagName || '').toLowerCase() === 'img' && el.hasAttribute('alt')) return normalizeName(attr(el, 'alt'));
    return normalizeName(el.textContent);
  };
  const accName = (el) => {
    const refs = attr(el, 'aria-labelledby').trim().split(/\s+/).filter(Boolean)
      .map((id) => __G.tcLocatorById(el, id)).filter(Boolean);
    if (refs.length) return refs.map(referenceName).filter(Boolean).join(' ');
    const label = normalizeName(attr(el, 'aria-label'));
    if (label) return label;
    if (el.labels && el.labels.length) return Array.from(el.labels).map(referenceName).filter(Boolean).join(' ');
    if ((el.tagName || '').toLowerCase() === 'img' && el.hasAttribute('alt')) return normalizeName(attr(el, 'alt'));
    const candidates = [el.textContent, attr(el, 'placeholder'), attr(el, 'value'), attr(el, 'title')];
    for (const candidate of candidates) { const value = normalizeName(candidate); if (value) return value; }
    return '';
  };
  const matcher = (want) => {
    if (want == null) return () => true;
    const m = /^\/(.*)\/([a-z]*)$/.exec(want);
    if (!m) {
      const normalize = (text) => String(text).trim().replace(/\s+/g, ' ');
      if (options.exact) {
        const expected = normalize(want);
        return (value) => normalize(value) === expected;
      }
      const expected = String(want).toLowerCase();
      return (value) => String(value).toLowerCase().indexOf(expected) >= 0;
    }
    let re;
    try { re = new RegExp(m[1], m[2]); } catch (_e) { return () => false; }
    return (v) => { re.lastIndex = 0; return re.test(v); };
  };
  const nameMatch = matcher(name);
  const valueMatch = matcher(value);
  const indices = new Map(all.map((el, idx) => [el, idx]));
  const idxOf = (el) => indices.get(el);
  let hits = [];
  if (kind === "role") {
    for (const el of all) if ((!inScope || inScope.has(el)) && roleOf(el) === value && nameMatch(accName(el))) hits.push(el);
  } else if (kind === "label") {
    const seen = new Set();
    const push = (el) => { if (el && !seen.has(el)) { seen.add(el); hits.push(el); } };
    for (const lab of __G.tcLocatorQuery(document, "label")) {
      if (!valueMatch((lab.textContent || "").trim())) continue;
      push(__G.tcLocatorLabelControl(lab));
      const id = attr(lab, "id");
      if (id) for (const t of __G.tcLocatorLightQuery(lab, '[aria-labelledby~="' + id + '"]')) push(t);
    }
    for (const el of __G.tcLocatorQuery(document, "[aria-label]")) if (valueMatch(attr(el, "aria-label"))) push(el);
  } else if (kind === "text") {
    // Leaf-text match: the element's text matches AND no descendant element also matches
    // (so we target the tightest node, like turbo-surf-view's by_text).
    for (const el of all) {
      if (!valueMatch((el.textContent || "").trim())) continue;
      let childMatch = false;
      for (const c of __G.tcLocatorQuery(el, "*")) { if (valueMatch((c.textContent || "").trim())) { childMatch = true; break; } }
      if (!childMatch) hits.push(el);
    }
  }
  if (kind === "role") hits = hits.filter((el) => {
    if (options.level != null && Number(attr(el, 'aria-level') || (el.tagName || '').slice(1)) !== options.level) return false;
    if (options.pressed != null && attr(el, 'aria-pressed') !== String(options.pressed)) return false;
    if (options.includeHidden) return true;
    const visibility = getComputedStyle(el).visibility;
    if (visibility === 'hidden' || visibility === 'collapse') return false;
    for (let current = el; current && current.nodeType === 1; current = __G.tcLocatorParent(current)) {
      if (current.hasAttribute('hidden') || attr(current, 'aria-hidden') === 'true' || getComputedStyle(current).display === 'none') return false;
    }
    return true;
  });
  if (inScope) hits = hits.filter((el) => inScope.has(el));
  globalThis.__RESULT = JSON.stringify(hits.map((el) => ({ idx: idxOf(el) })));
};

// Keep each locator step's selector engine and context instead of concatenating XPath as CSS.
__G.tcQuerySelector = function (root, selector) {
  let expression = String(selector).trimStart();
  const xpath = /^(?:xpath=|\/|\.\.?\/|\.\.?$|\()/.test(expression);
  if (!xpath) return __G.tcLocatorQuery(root, expression.replace(/^css=/, ""));
  expression = expression.replace(/^xpath=/, "");
  if (root.nodeType !== 9 && expression.startsWith("/")) expression = "." + expression;
  const doc = root.nodeType === 9 ? root : root.ownerDocument;
  const result = doc.evaluate(expression, root, null, 7, null);
  const nodes = [];
  for (let i = 0; i < result.snapshotLength; i++) {
    const node = result.snapshotItem(i);
    if (node.nodeType === 1) nodes.push(node);
  }
  return nodes;
};

// Resolve a locator through an nth-aware scope CHAIN, then match its leaf. `scope` is an
// ordered list of {sel, idx}: at each level, querySelectorAll(sel) within the current set,
// and when idx != null keep only that one (the `.nth(i)` of a parent locator). The leaf is
// either {selector} (getByTestId/locator) or {getBy:{kind,value,name}} (getByRole/Text/Label).
// idx in the output is the GLOBAL document-order position so the shim dispatches on `*`[idx].
// Needed because a CSS-concat selector can't express "the nth match's subtree".
__G.tcResolveScoped = function (scope, leaf) {
  let cur = [document];
  for (let si = 0; si < (scope || []).length; si++) {
    const s = scope[si];
    let next = [];
    if (s.getBy) {
      const all = __G.tcLocatorAll();
      __G.tcGetBy(s.getBy.kind, s.getBy.value, s.getBy.name, s.getBy.root, s.getBy.options);
      const matches = JSON.parse(globalThis.__RESULT).map((hit) => all[hit.idx]);
      next = matches.filter((el) => cur.some((root) => root === document || (root !== el && __G.tcLocatorContains(root, el))));
    } else for (let ci = 0; ci < cur.length; ci++) {
      let m;
      try {
        m = __G.tcQuerySelector(cur[ci], s.sel);
      } catch (e) {
        m = [];
      }
      for (let mi = 0; mi < m.length; mi++) next.push(m[mi]);
    }
    // Apply a Locator.filter({hasText|hasNotText}) at this level BEFORE indexing, so a
    // `parent.filter(...).first()/nth()` scopes children to the same element the static
    // read path picks (a CSS-concat selector can't express the text filter).
    if (s.filter) {
      next = next.filter((el) => {
        const txt = (el.textContent || "");
        if (s.filter.hasText != null && txt.indexOf(s.filter.hasText) === -1) return false;
        if (s.filter.hasNotText != null && txt.indexOf(s.filter.hasNotText) !== -1) return false;
        return true;
      });
    }
    if (s.idx != null) {
      const i = s.idx < 0 ? next.length + s.idx : s.idx;
      next = next[i] ? [next[i]] : [];
    }
    cur = next;
  }
  const all = __G.tcLocatorAll();
  const indices = new Map(all.map((el, idx) => [el, idx]));
  if (leaf && leaf.selector) {
    let res = [];
    for (let ci = 0; ci < cur.length; ci++) {
      let m;
      try {
        m = __G.tcQuerySelector(cur[ci], leaf.selector);
      } catch (e) {
        m = [];
      }
      for (let mi = 0; mi < m.length; mi++) res.push(m[mi]);
    }
    globalThis.__RESULT = JSON.stringify(res.map((el) => ({ idx: indices.get(el) })));
    return;
  }
  if (leaf && leaf.getBy) {
    // Reuse __G.tcGetBy's role/text/label matcher by marking the resolved roots and scoping to
    // them (descendant-or-self via the [data-tc-scope] root selector).
    for (let ci = 0; ci < cur.length; ci++) if (cur[ci].setAttribute) cur[ci].setAttribute("data-tc-scope", "");
    __G.tcGetBy(leaf.getBy.kind, leaf.getBy.value, leaf.getBy.name, "[data-tc-scope]", leaf.getBy.options);
    const out = globalThis.__RESULT;
    for (let ci = 0; ci < cur.length; ci++) if (cur[ci].removeAttribute) cur[ci].removeAttribute("data-tc-scope");
    globalThis.__RESULT = out;
    return;
  }
  globalThis.__RESULT = "[]";
};

// Apply CSS `:hover` styles for a hovered element. turbo-dom's cascade has no pointer state,
// so content revealed only by `.trigger:hover .menu { display:block }` (hover dropdowns/menus
// — e.g. the app's UserMenu, overridden to open on hover) stays display:none and waitFor
// (state:'visible') hangs. We simulate hover: mark the hovered chain (the element, its
// ancestors, and its deepest-first-child descendant path — the nodes a pointer over the
// element is "on") with [data-tc-hover], then for every `:hover` style rule (from <style>
// text AND any constructable/inserted sheets), rewrite `:hover` → `[data-tc-hover]`, match it
// live, and apply the rule's declarations INLINE on the matched elements — inline style feeds
// both this env's getComputedStyle and rtdom's native cascade (is_visible), so the reveal is
// observable. Best-effort + flat-rule only (skips nested @media); enough for hover menus.
__G.tcApplyHover = function (el) {
  if (!el || !el.setAttribute) return;
  const mark = (n) => {
    if (n && n.setAttribute) n.setAttribute("data-tc-hover", "");
  };
  // A pointer over `el` is "on" el, all its ancestors, and (since we have no layout to know
  // which leaf the cursor lands on) any of its descendants — mark all three so a `:hover`
  // rule anchored on a nested trigger (e.g. MUI's `&:hover` on the menu root inside the
  // hovered wrapper) still matches.
  mark(el);
  for (let a = el.parentElement; a; a = a.parentElement) mark(a);
  try {
    const desc = el.querySelectorAll("*");
    for (let i = 0; i < desc.length; i++) mark(desc[i]);
  } catch (e) {}
  const cssTexts = [];
  try {
    const styles = document.querySelectorAll("style");
    for (let i = 0; i < styles.length; i++) cssTexts.push(styles[i].textContent || "");
  } catch (e) {}
  try {
    // Indexing the public live list refreshes all sheets on every access.
    const sheets = __cssHost(document).readSheets();
    for (let si = 0; si < sheets.length; si++) {
      let rules;
      try {
        rules = sheets[si].cssRules || [];
      } catch (e) {
        rules = [];
      }
      for (let ri = 0; ri < rules.length; ri++) cssTexts.push(String(rules[ri].cssText || ""));
    }
  } catch (e) {}
  // Flatten nested CSS (emotion serializes `.css-x{ base; &:hover .menu{ … } }`) into flat
  // (selector, decls) rules, resolving `&` to the parent selector. A flat-regex parse can't
  // do this — the reveal rule is nested under the trigger's class, with `&` standing in for it.
  const flat = [];
  const resolveSel = (parent, sel) =>
    sel
      .split(",")
      .map((p) => {
        p = p.trim();
        if (!parent) return p;
        return p.indexOf("&") >= 0 ? p.replace(/&/g, parent) : parent + " " + p;
      })
      .join(",");
  const flatten = (css) => {
    let pos = 0;
    const parse = (parentSel) => {
      let buf = "";
      let declBuf = "";
      while (pos < css.length) {
        const ch = css[pos++];
        if (ch === "}") {
          if (buf.indexOf(":") >= 0) declBuf += buf;
          if (declBuf.trim() && parentSel) flat.push({ sel: parentSel, decls: declBuf.trim() });
          return;
        }
        if (ch === ";") {
          declBuf += buf + ";";
          buf = "";
          continue;
        }
        if (ch === "{") {
          parse(resolveSel(parentSel, buf.trim()));
          buf = "";
          continue;
        }
        buf += ch;
      }
      if (declBuf.trim() && parentSel) flat.push({ sel: parentSel, decls: declBuf.trim() });
    };
    parse("");
  };
  for (let ci = 0; ci < cssTexts.length; ci++) flatten(cssTexts[ci]);
  for (let fi = 0; fi < flat.length; fi++) {
    const sel = flat[fi].sel;
    if (sel.indexOf(":hover") < 0) continue;
    const parts = sel.split(",");
    for (let pi = 0; pi < parts.length; pi++) {
      const s = parts[pi].trim();
      if (s.indexOf(":hover") < 0) continue;
      const rw = s.replace(/:hover/g, "[data-tc-hover]");
      let targets;
      try {
        targets = document.querySelectorAll(rw);
      } catch (e) {
        continue;
      }
      for (let ti = 0; ti < targets.length; ti++) {
        const t = targets[ti];
        const decls = flat[fi].decls.split(";");
        for (let di = 0; di < decls.length; di++) {
          const c = decls[di].indexOf(":");
          if (c < 0) continue;
          const prop = decls[di].slice(0, c).trim();
          const val = decls[di].slice(c + 1).trim();
          if (!prop) continue;
          try {
            t.style.setProperty(prop, val);
          } catch (e) {
            try {
              t.style[prop] = val;
            } catch (e2) {}
          }
        }
      }
    }
  }
};

// Pending-work signal for the Rust pump loop: "1" while timers are queued, a
// <script> hasn't run, an ES module is unclaimed, or a fetch is in-flight (more to do
// after the next async drain), else "0".
const __pendingWindowTimer = () => {
  if(!__realWindowTimers)return __timers.length>0;
  const index=__nextLocalTimer();
  return index>=0 && __timers[index].due<=__timerNow();
};
__G.pendingWork = () =>
  (!__G.isFrame && !__G.isAuxiliary && ops.op_frame_pending() > 0) || __pendingFetchCount > 0 || __setSize(__resourcePromises) > 0 || __dictionaryPending > 0 || __dictionaryTaskCount > 0 || __pendingWindowTimer() || ((__G.esmSrcQueue || []).length) > 0 || (!__G.isFrame && __initialResourceScripts.length > 0) ? "1" : "0";
// In-flight fetch count — the interaction drain must keep pumping while > 0 even if
// the visible tree looks stable (the response's re-render hasn't happened yet).
__G.pendingFetchCount = () => String(__pendingFetchCount);

// A cheap "has the DOM changed?" signal for the interaction drain: element count + the
// total length of input values (so a controlled-input edit registers). Lets the drain
// stop once the render has SETTLED even though background timers (analytics polling,
// React's idle scheduler) never stop — otherwise an interaction would always run to the
// full budget. Not for correctness, just to detect quiescence of the visible tree.
__G.domSig = (() => {
  const apply=Reflect.apply,query=Document.prototype.querySelectorAll;
  const all=Document.prototype.getElementsByTagName;
  const tag=Object.getOwnPropertyDescriptor(Element.prototype,"tagName").get;
  const values={
    INPUT:Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").get,
    TEXTAREA:Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,"value").get,
    SELECT:Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype,"value").get,
  };
  return () => {
    try {
      const els = apply(all,document,["*"]);
      let n = els.length, vlen = 0;
      const inputs = apply(query,document,["input,textarea,select"]);
      for (let i = 0; i < inputs.length; i++) {
        const element=inputs[i],getter=values[apply(tag,element,[])];
        vlen += (apply(getter,element,[]) || "").length;
      }
      return n + ":" + vlen + ":" + (globalThis.location ? globalThis.location.href.length : 0);
    } catch (_e) {
      return "0";
    }
  };
})();

(function () {
  // Every iframe is a native DOM node. Its browsing context exists only while
  // connected; lifecycle records never become enumerable guest properties.
  const frameRecords = __interfaceMap("HTMLIFrameElement.lifecycle"), frameHosts = new Set();
  const frameApply = Reflect.apply, frameHostAdd = Set.prototype.add, frameHostEach = Set.prototype.forEach, frameHostDelete = Set.prototype.delete, frameHostHas = Set.prototype.has;
  const frameOwnerDocument = __G.domAccessor("ownerDocument", false, "Node");
  const frameDefaultView = function(){return ops.op_frame_owner_window(this);};
  const frameIsConnected = __G.domAccessor("isConnected", false, "Node");
  const frameNodeType = __G.domAccessor("nodeType", false, "Node");
  const frameParentNode = __G.domAccessor("parentNode", false, "Node");
  const frameAttribute = Element.prototype.getAttribute, frameParse = JSON.parse;
  const frameURL = URL;
  const frameURLHref = Object.getOwnPropertyDescriptor(frameURL.prototype,"href").get;
  const frameURLOrigin = Object.getOwnPropertyDescriptor(frameURL.prototype,"origin").get;
  const frameDocumentQueryOne = Document.prototype.querySelector;
  const frameListLength = Object.getOwnPropertyDescriptor(NodeList.prototype,"length").get;
  const frameListItem = NodeList.prototype.item;
  const frameResolvedURL = (source,base) => frameApply(frameURLHref,new frameURL(source,base),[]);
  const frameBaseURI = node => frameApply(__baseURI,frameDocument(node),[]);
  const frameDocumentQuery = Document.prototype.querySelectorAll;
  const frameElementQuery = Element.prototype.querySelectorAll;
  const frameFragmentQuery = DocumentFragment.prototype.querySelectorAll;
  const frameQuery = (root, selector) => {
    const kind = frameApply(frameNodeType, root, []);
    if (kind !== 1 && kind !== 9 && kind !== 11) return null;
    return frameApply(kind === 9 ? frameDocumentQuery : kind === 11 ? frameFragmentQuery : frameElementQuery, root, [selector]);
  };
  const frameDocument = node => frameApply(frameNodeType, node, []) === 9 ? node : frameApply(frameOwnerDocument, node, []);
  // Keep the owning realm's native edit/range bookkeeping without exposing its namespace.
  __G.replaceFrameControlSelection = (control, text) => ops.op_frame_host_helper(
    frameDocument(control), "replaceControlSelection", [control, text]);
  const frameOwner = el => frameApply(frameDefaultView, frameApply(frameOwnerDocument, el, []), []);
  const frameConnected = el => frameApply(frameIsConnected, el, []);
  const visitFrameHosts = callback => frameApply(frameHostEach, frameHosts, [callback]);
  // Each rendering update also updates this document's loaded frames (their resize and
  // media query steps), without starting a frame that has no realm yet.
  __renderingSteps.push(() => visitFrameHosts(el => {
    const realm = frameRecords.get(el)?.realm;
    if (realm && ops.op_window_active(realm)) ops.op_request_frame_rendering(realm);
  }));
  const frameWindowView = __G.windowView;
  const frameDepth = ops.op_window_bootstrap_depth(globalThis) + 1;
  const iframeTag = __G.domAccessor("tagName", false, "Element");
  const recordFor = (el) => {
    if (frameApply(iframeTag, el, []) !== "IFRAME") throw new TypeError("Illegal invocation");
    if (__intrinsicHasOwn(el, "__iframeWired")) {
      const wired = ["contentWindow", "contentDocument", "__realm", "__iframeWired"];
      for (let index = 0; index < wired.length; index++) {
        if (__intrinsicHasOwn(el, wired[index])) delete el[wired[index]];
      }
    }
    const owner = frameOwner(el);
    if (!owner) return null;
    if (owner !== globalThis) return ops.op_frame_host_helper(frameDocument(el), "frameRecordFor", [el]);
    let record = frameRecords.get(el);
    if (!record || record.owner !== owner) {
      record = {__proto__:null, owner, depth: frameDepth, realm: null, started: false, connected: false, epoch: 0, loaded: false, attempt: null, attemptEpoch: -1};
      frameRecords.set(el, record);
    }
    if (frameConnected(el)) frameApply(frameHostAdd, frameHosts, [el]);
    return record;
  };
  const FRAME_DEPTH_CAP = 12;
  const FRAME_STUB_HOST_RE = /posthog|propelauth/i;
  const frameSrcOf = el => frameApply(frameAttribute, el, ["src"]) || "";
  const frameSrcdocOf = el => frameApply(frameAttribute, el, ["srcdoc"]);
  const frameWantsRealm = el => !!frameSrcdocOf(el) || !__regexpTest(FRAME_STUB_HOST_RE, frameSrcOf(el));
  const resolveFrameUrl = el => {
    const source = frameSrcOf(el);
    if (!source) return "";
    try { return frameResolvedURL(source,frameBaseURI(el)); } catch (_) { return source; }
  };
  const fireIframeLoad = (el, epoch) => {
    const record = recordFor(el);
    if (!record || record.loaded || record.epoch !== epoch || !frameConnected(el)) return;
    record.loaded = true;
    __frameTimer(() => {
      if (record.epoch !== epoch || !frameConnected(el)) return;
      const event = new __hostEvent("load");
      ops.op_event_trust(event, -1);
      ops.op_dispatch_host_event(event, el);
    }, 0);
  };
  // Native length/frames are read-only; same-origin indices still use the host's child table.
  const producerFrameProperties = () => ops.op_producer_window_proxy(__document);
  let frameCount = globalThis.length || 0;
  for (let i = 0; i < frameCount; i++) { try { delete globalThis[i]; } catch (_) {} }
  if (!producerFrameProperties()) { globalThis.length = 0; globalThis.frames = globalThis; }
  const refreshFrameTree = () => {
    const windows = ops.op_window_child_frames(__document);
    for (let i = windows.length; i < frameCount; i++) { try { delete globalThis[i]; } catch (_) {} }
    for (let index = 0; index < windows.length; index++) {
      const window = windows[index];
      __recordDefine(globalThis, index, {__proto__:null,
        configurable: true, get() { return frameWindowView(window); }
      });
    }
    frameCount = windows.length;
    if (!producerFrameProperties()) globalThis.length = frameCount;
  };

  // Compile in the child's V8 context, preserving its global lexical bindings and
  // native intrinsics. Function wrappers would leak the parent realm and stacks.
  const runVmInRealm = (cw, code, sourceUrl, responseId = 0, scriptIndex = 4294967295) =>
    ops.op_queue_frame_script(cw, code, sourceUrl || "about:blank", responseId, scriptIndex);
  // Extract + run the frame document's scripts in the realm, in document order: inline
  // bodies inline, and `<script src>` fetched over op_fetch (resolved against the frame URL,
  // shared cookie jar).
  const loadFrameScripts = async (cw, frameUrl) => {
    const scripts = ops.op_frame_scripts(cw), deferred = __list(), asynchronous = __list();
    const execute = async (script) => {
      let downloaded=false;
      try {
        if(script.module){await ops.op_frame_module(cw,script.index);return;}
        if(!ops.op_frame_script_allowed(cw,script.index)){if(script.src)ops.op_frame_script_event(cw,script.index,false);return;}
        if (script.src) {
          const response = await __boundary.invokeFrame(cw, () => ops.op_fetch(script.src, __stringify({ __proto__:null, destination: "script", source: frameUrl, frame_script: true, integrity:script.integrity, ...ops.op_document_cookie_site(cw), csp:ops.op_csp_context(cw), opaque_origin:ops.op_window_opaque(cw), mode:script.crossorigin===null?"no-cors":"cors", credentials:script.crossorigin!==null&&script.crossorigin.toLowerCase()!=="use-credentials"?"same-origin":"include" })));
          if (response && response.ok) {
            downloaded=true;
            await runVmInRealm(cw, response.body, response.final_url || script.src, response.frame_script || 0, script.index);
            ops.op_frame_script_event(cw,script.index,true);
          } else ops.op_frame_script_event(cw,script.index,false);
        } else if (__trim(script.code)) {
          const located = __intrinsicApply(__intrinsicRepeat, "\n", [script.line]) + __intrinsicApply(__intrinsicRepeat, " ", [script.column]) + script.code;
          await runVmInRealm(cw, located, script.source, 0, script.index);
        }
      } catch (error) { if(script.src)ops.op_frame_script_event(cw,script.index,downloaded); __print("frame script error: " + (error && error.stack ? error.stack : error) + "\n"); }
      finally { ops.op_frame_parser_script_done(cw, script.index); }
    };
    for (let index = 0; index < scripts.length; index++) {
      const script = scripts[index];
      if (script.asynchronous && (script.src || script.module)) __listPush(asynchronous, execute(script));
      else if (script.module || (script.src && script.deferred)) __listPush(deferred, script);
      else await execute(script);
    }
    ops.op_frame_parser_done(cw);
    for (let index = 0; index < deferred.length; index++) await execute(deferred[index]);
    return {asynchronous};
  };
  __G.cspFrameScript = index => {
    const element=__frameScriptElements[index];if(!element)return false;
    const prepared=__prepareResourceScript(element);if(!prepared || prepared.src==="")return false;
    if (prepared.kind!=="module" && __recordOwn(__resourceScriptAttributes(prepared),"nomodule"))return false;
    const src=prepared.src;
    return ops.op_csp_script(__document,element,index,src?new URL(src,__baseApply(__resourceBaseURL,__document,[])).href:"",prepared.source);
  };
  __G.executeFrameModule = index => {const element=__frameScriptElements[index];if(!element)throw new TypeError("Frame module element unavailable");return __G.execScriptEl(element);};
  // Fire the child realm's DOMContentLoaded + load so the frame VM's init runs.
  __G.configureFrame = (metadata, parentWin, hostEl) => {
    if (!producerFrameProperties()) for (const [name,read] of [["parent",ops.op_window_parent],["top",ops.op_window_top],["frameElement",ops.op_frame_owner_element]]) {
      const getter=__documentFunction(function(){if(!ops.op_surf_is_window(this))throw new __exceptionTypeError("Illegal invocation");const value=read(this);return name==="frameElement"?value:frameWindowView(value);},"get "+name,0);
      Object.defineProperty(globalThis,name,{__proto__:null,get:getter,configurable:true,enumerable:true});
    }
    __G.setDocumentReadyState("loading");
    globalThis.origin = metadata.origin;
    if (!ops.op_native_location_installed(__document)) location.href = metadata.location;
    __documentRuntimeState.frame = metadata;
    __documentRuntimeState.contentType = metadata.contentType || "text/html";
    __initializeDocumentBase();
    __documentRuntimeState.referrer = ops.op_document_referrer(__document);
    if (!producerFrameProperties()) globalThis.frames = globalThis;
    installFrameFactory(globalThis, document, metadata.depth + 1);
  };
  function fireFrameEvent(target, type, bubbles) {
    "use strict";
    const event = new __hostEvent(type, {bubbles});
    ops.op_event_trust(event, -1);
    try { ops.op_dispatch_host_event(event, target); } catch (error) { __print("frame event error: " + error + "\n"); }
    return event;
  };
  const frameParsingDone = () => {
    ops.op_csp_finish_parser(__document);
    __G.performancePhase("domInteractive");
    __G.setDocumentReadyState("interactive");
    fireFrameEvent(document, "readystatechange");
    __fontResourceStyleChanged();
  };
  const frameDomReady = () => {
    __finishParserResourcePass();
    __initialResourceScripts.length=0;
    __G.performancePhase("domContentLoadedEventStart");
    fireFrameEvent(document, "DOMContentLoaded", true);
    __G.performancePhase("domContentLoadedEventEnd");
  };
  function fireFrameLoad() {
    "use strict";
    return new Promise((resolve) => {
    setTimeout(async () => {
      await __G.waitForDocumentResources();
      __frameScriptElements.length=0;
      __G.performancePhase("domComplete");
      __G.setDocumentReadyState("complete");
      fireFrameEvent(document, "readystatechange");
      __G.performancePhase("loadEventStart");
      fireFrameEvent(globalThis, "load");
      __G.performancePhase("loadEventEnd");
      fireFrameEvent(globalThis, "pageshow");
      resolve();
    }, 0);
  });
  }
  ops.op_set_host_capabilities({frameParsingDone,frameDomReady,fireFrameLoad});
  const frameMetadata = (el) => {
    const record = recordFor(el), source = frameParse(ops.op_frame_owner_metadata(frameDocument(el)));
    const inherited = record.navigationURL ? record.navigationURL === "about:blank" : !frameSrcOf(el) || frameSrcOf(el) === "about:blank" || frameSrcdocOf(el) !== null;
    const url = record.navigationURL || (inherited ? source[0] : resolveFrameUrl(el));
    const origin = inherited ? source[1] : frameApply(frameURLOrigin,new frameURL(url),[]);
    const location = record.navigationURL || (frameSrcdocOf(el) !== null ? "about:srcdoc" : inherited ? "about:blank" : url);
    return {__proto__:null, url, origin, location, inherited, depth: record.depth, referrer: source[0]};
  };
  const frameLoadAttempt = (el, record) => {
    if (record.attemptEpoch !== record.epoch) {
      record.attempt = ops.op_frame_load_attempt(record.owner, el);
      record.attemptEpoch = record.epoch;
    }
    return record.attempt;
  };
  const frameAttemptCancelled = (el, record, epoch, attempt) =>
    record.epoch !== epoch || !frameConnected(el) || !ops.op_frame_load_active(record.owner, el, attempt);
  const frameRealm = (el, capturedAttempt = null) => {
    if (!ops.op_window_active(__document)) return null;
    const record = recordFor(el);
    if (!record || !ops.op_window_active(__document) || !frameConnected(el) || record.depth > FRAME_DEPTH_CAP || !frameWantsRealm(el)) return null;
    const attempt = capturedAttempt || frameLoadAttempt(el, record);
    const active = ops.op_frame_load_active(record.owner, el, attempt);
    if (capturedAttempt && capturedAttempt !== record.attempt) return null;
    if (record.realm && ops.op_frame_load_window_valid(record.owner, el, record.realm, attempt)) return record.realm;
    if (!active) { record.realm = null; return null; }
    // An unsuccessful native commit retires its unpublished replacement. A
    // later host navigation must allocate a fresh realm rather than reuse it.
    record.realm = null;
    let window = ops.op_create_frame(globalThis, el, attempt);
    record.metadata = frameMetadata(el);
    window = ops.op_frame_set_document(window, record.owner, el,
      "<!DOCTYPE html><html><head></head><body></body></html>",
      __stringify({__proto__:null,...record.metadata, inherited: true, initial: true}), 0, attempt);
    record.realm = window;
    refreshFrameTree();
    return window;
  };
  const frameParseResponse = JSON.parse;
  const loadFrameImpl = async (el) => {
    const record = recordFor(el);
    if (!record || record.owner !== globalThis || record.started || !frameConnected(el) || !ops.op_window_active(__document)) return;
    record.started = true;
    const epoch = record.epoch, attempt = frameLoadAttempt(el, record);
    if (!ops.op_frame_load_active(record.owner, el, attempt)) return;
    let cancelled = false;
    __pendingFetchCount++;
    try {
      // Publish the initial realm synchronously; authored child work still waits
      // until trusted bootstrap has finished installing the owner's geometry.
      let window = frameRealm(el, attempt);
      const parserGate = __parserElementResourceGate(el);
      await undefined;
      if (parserGate) await parserGate;
      if (frameAttemptCancelled(el, record, epoch, attempt)) { cancelled = true; return; }
      if (!window) { fireIframeLoad(el, epoch); return; }
      let frameUrl = record.metadata.url;
      let html = "", responseId = 0, historyAction = 0;
      const srcdoc = record.navigationURL ? null : frameSrcdocOf(el);
      const blank = srcdoc === null && (record.navigationURL ? record.navigationURL === "about:blank" : !frameSrcOf(el) || frameSrcOf(el) === "about:blank");
      if (srcdoc !== null) html = srcdoc;
      else {
        const url = record.navigationURL || resolveFrameUrl(el);
        if (url && url !== "about:blank") {
          const cancelId = /^https?:/.test(url) ? ops.op_fetch_prepare_frame(__document,el) : 0;
          const init = __stringify({__proto__:null,cancel_id:cancelId,destination: "iframe", referrerPolicy:ops.op_frame_referrer_policy(el), partition:ops.op_frame_request_partition(__document,el), source: record.navigationSource || ops.op_document_request_url(),csp:ops.op_csp_context(__document),blob_key:url.startsWith("blob:")?ops.op_blob_url_key(__document):undefined});
          const request = record.navigationRequest; record.navigationRequest = "";
          let response;
          // The iframe request belongs to this captured parent document, not the
          // private realm that owns the native op wrapper.
          try { response = record.navigationResponse ? frameParseResponse(record.navigationResponse) : await __boundary.invoke(() => ops.op_fetch(url, request ? init.slice(0, -1) + "," + request.slice(1) : init)); record.navigationResponse = ""; }
          finally { if (cancelId) ops.op_fetch_release(cancelId); }
          if (request && ops.op_form_navigation_blocked(request) && record.epoch === epoch) { record.loaded = true; return; }
          if (frameAttemptCancelled(el, record, epoch, attempt)) { cancelled = true; return; }
          if (response.status === 0 && !response.frame_history_action) return false;
          html = response.body || ""; responseId = response.frame_document || 0; historyAction = response.frame_history_action || 0;
          frameUrl = response.final_url || url;
        }
      }
      if (frameAttemptCancelled(el, record, epoch, attempt)) { cancelled = true; return; }
      if (frameAttemptCancelled(el, record, epoch, attempt)) { cancelled = true; return; }
      if (!blank || record.navigation) {
        window = ops.op_frame_set_document(window, record.owner, el,
          html || "<!DOCTYPE html><html><head></head><body></body></html>",
          __stringify({__proto__:null,...record.metadata, url: frameUrl, frame_history_action: historyAction || undefined}), responseId, attempt);
        record.realm = window; record.navigation = false;
        refreshFrameTree();
      }
      await ops.op_frame_resources(window);
      const work = await loadFrameScripts(window, frameUrl);
      await ops.op_frame_dom_ready(window);
      await __framePromiseAll(work.asynchronous);
      await ops.op_frame_finish(window);
      ops.op_frame_load_complete(record.owner, el, attempt);
      return true;
    } catch (error) {
      cancelled = true;
      if (!frameAttemptCancelled(el, record, epoch, attempt)) {
        cancelled = false;
        __print("frame error: " + (error && error.stack ? error.stack : error) + "\n");
      }
    } finally {
      __pendingFetchCount = __pendingFetchCount > 0 ? __pendingFetchCount - 1 : 0;
      if (!cancelled) fireIframeLoad(el, epoch);
    }
  };
  const loadFrame = el => __trackResource(loadFrameImpl(el));
  const retire = (el) => {
    const record = recordFor(el);
    if (!record) return;
    if (record.realm) ops.op_retire_frame(record.realm, record.owner);
    record.realm = null; record.started = false; record.loaded = false; record.epoch++;
  };
  const prepareFrameAdoption = (hosts) => {
    const records = __recordCreate(null); let count = 0;
    for (let index = 0; index < hosts.length; index++) {
      const host = hosts[index], record = recordFor(host);
      if (record) records[count++] = {__proto__:null, record, host,
        parent:frameApply(frameParentNode,host,[]), document:frameDocument(host), connected:frameConnected(host)};
    }
    return (completed = true) => {
      for (let index = 0; index < count; index++) {
        const snapshot = records[index], record = snapshot.record;
        if (!completed && frameApply(frameParentNode,snapshot.host,[]) === snapshot.parent
          && frameDocument(snapshot.host) === snapshot.document && frameConnected(snapshot.host) === snapshot.connected) continue;
        if (record.realm) ops.op_retire_frame(record.realm, record.owner);
        record.realm = null; record.started = false; record.loaded = false; record.epoch++;
      }
      refreshFrameTree();
    };
  };
  const adoptNode = Document.prototype.adoptNode;
  if (typeof adoptNode === "function") {
    const delegate = function(node) {
      frameApply(__documentType, this, []);
      if (!arguments.length) return frameApply(adoptNode, this, []);
      frameApply(__documentType, node, []);
      const source = frameApply(frameOwnerDocument, node, []);
      const owner = source && frameApply(frameDefaultView, source, []);
      const hosts = owner ? ops.op_frame_move_candidates(source, [node]) : [];
      const finish = owner ? ops.op_frame_host_helper(source, "prepareFrameAdoption", [hosts]) : null;
      const result = frameApply(adoptNode, this, [node]);
      if (finish) finish();
      return result;
    };
    Object.defineProperty(Document.prototype, "adoptNode", {value: __documentFunction(delegate, "adoptNode", 1), writable: true, configurable: true, enumerable: true});
  }
  const changedSource = (el) => {
    const record = recordFor(el);
    if (!record) return;
    record.navigationURL = null; record.navigationSource = null;
    if (!frameConnected(el)) return;
    if (ops.op_native_window_proxy()) {
      record.started = false; record.loaded = false; record.epoch++; record.navigation = true;
      record.metadata = frameMetadata(el);
    } else { retire(el); }
    loadFrame(el);
  };
  const syncConnections = (root = document) => {
    try { if (frameApply(frameNodeType, root, []) === 1 && frameApply(iframeTag, root, []) === "IFRAME") recordFor(root); } catch (_) {}
    const descendants = frameQuery(root, "iframe");
    if(descendants)for (let index = 0,length=frameApply(frameListLength,descendants,[]); index < length; index++) recordFor(frameApply(frameListItem,descendants,[index]));
    visitFrameHosts(el => {
      const record = recordFor(el), connected = frameConnected(el);
      if (!record || record.owner !== globalThis) {frameApply(frameHostDelete, frameHosts, [el]);return;}
      if (!connected && record.connected) retire(el);
      record.connected = connected;
      if (!connected) {frameApply(frameHostDelete, frameHosts, [el]);return;}
      if (!record.started) loadFrame(el);
    });
    refreshFrameTree();
  };
  const recaptchaBframeHandshake = (el, url) => {
    if (url != null) el.setAttribute("src", String(url));
    if (frameConnected(el)) return loadFrame(el);
  };
  const frameReceiver = (el) => {
    frameApply(iframeTag, el, []);
    if (frameApply(iframeTag, el, []) !== "IFRAME") throw new TypeError("Illegal invocation");
    return frameOwner(el);
  };
  // Automation identities are document-scoped and never expose their map to authored code.
  __G.shimFrameId = (() => {
    const Constructor = WeakMap, get = Constructor.prototype.get, set = Constructor.prototype.set;
    const identities = new Constructor(), Failure = Error;
    const documentId = ops.op_csp_context(__document);
    const ownWindow = frameApply(frameDefaultView, __document, []);
    const ownTop = ownWindow && ops.op_window_top(ownWindow);
    const rootId = ownTop ? ops.op_csp_context(ownTop) : 0;
    let next = 0;
    return host => {
      const owner = frameReceiver(host), top = owner && ops.op_window_top(owner);
      if (!frameConnected(host) || !top || rootId <= 0 || ops.op_csp_context(top) !== rootId)
        throw new Failure("turbo-surf: frame is detached");
      let identity = frameApply(get, identities, [host]);
      if (identity === undefined) {
        if (next >= 9007199254740991) throw new Failure("Native frame identity limit exceeded");
        identity = __String(documentId) + ":" + __String(++next);
        frameApply(set, identities, [host, identity]);
      }
      return identity;
    };
  })();
  const accessFrame = (el, documentOnly) => {
    const owner = frameReceiver(el);
    if (!owner) return null;
    if (owner !== globalThis) return ops.op_frame_host_helper(frameDocument(el), "accessFrame", [el, documentOnly]);
    const window = frameRealm(el);
    if (!window) return null;
    return documentOnly ? (ops.op_windows_same_origin(window) ? window.document : null) : frameWindowView(window);
  };
  const iframeProto = HTMLIFrameElement.prototype;
  for (const [name, read] of [["contentWindow", el => accessFrame(el, false)], ["contentDocument", el => accessFrame(el, true)],
    ["src", el => {frameReceiver(el); return frameSrcOf(el) ? resolveFrameUrl(el) : "";}],
    ["srcdoc", el => {frameReceiver(el); return frameSrcdocOf(el) || "";}]]) {
    const getter = Object.getOwnPropertyDescriptor({get [name]() {return read(this);}}, name).get;
    const descriptor = {get: __documentFunction(getter, "get " + name, 0), enumerable: true, configurable: true};
    if (name === "src" || name === "srcdoc") {
      const originalSetter = Object.getOwnPropertyDescriptor(iframeProto, name)?.set;
      const setter = Object.getOwnPropertyDescriptor({set [name](value) {
        frameReceiver(this);
        if (originalSetter) {
          frameApply(originalSetter, this, [value]);
          const owner=frameOwner(this);
          if(owner)ops.op_frame_host_helper(frameDocument(this), "frameSourceChanged", [this]);
        } else this.setAttribute(name, String(value));
      }}, name).set;
      descriptor.set = __documentFunction(setter, "set " + name, 1);
    }
    Object.defineProperty(iframeProto, name, descriptor);
  }
  // Mutations may connect a whole subtree/fragment, remove a frame, or move it
  // into a shadow tree. Forward to the native DOM first, then update contexts.
  const mutators = ["appendChild", "insertBefore", "removeChild", "append", "prepend", "before", "after", "remove", "replaceWith", "replaceChildren", "replaceChild", "insertAdjacentElement", "insertAdjacentHTML"];
  for (const proto of [Node.prototype, Element.prototype, Document.prototype, DocumentFragment.prototype, CharacterData.prototype]) {
    for (const name of mutators) {
      const descriptor = Object.getOwnPropertyDescriptor(proto, name);
      if (!descriptor || typeof descriptor.value !== "function") continue;
      const original = descriptor.value;
      const delegate = function(...args) {
        const receiverDocument = frameDocument(this);
        if (!frameApply(frameDefaultView, receiverDocument, [])) return frameApply(original, this, args);
        const parent = frameApply(frameParentNode, this, []);
        const moved = name === "appendChild" || name === "insertBefore" || name === "replaceChild" ? [args[0]]
          : name === "insertAdjacentElement" ? [args[1]]
          : name === "append" || name === "prepend" || name === "before" || name === "after" || name === "replaceWith" || name === "replaceChildren" ? args : [];
        const finishes = __recordCreate(null), seen = new Set();let finishCount = 0;
        for (let index = 0; index < moved.length; index++) {
          let source;
          try {source = frameDocument(moved[index]);} catch (_) {continue;}
          const candidates = ops.op_frame_move_candidates(source, [moved[index]]);
          for (let candidate = 0; candidate < candidates.length; candidate++) {
            const host = candidates[candidate];
            if (frameApply(frameHostHas, seen, [host])) continue;
            frameApply(frameHostAdd, seen, [host]);
            finishes[finishCount++] = ops.op_frame_host_helper(source, "prepareFrameAdoption", [[host]]);
          }
        }
        let completed = false;
        try {
          const result = frameApply(original, this, args);
          completed = true;
          return result;
        } finally {
          // Variadic conversion can detach frames before insertion throws. Native
          // preflight failures leave them intact; preserve the original exception.
          try {
            for (let index = 0; index < finishCount; index++) if (finishes[index]) finishes[index](completed);
            const owner = frameApply(frameDefaultView, frameDocument(this), []);
            if (owner) {
              ops.op_frame_host_helper(frameDocument(this), "syncFrameConnections", [this]);
              if (parent && parent !== this) ops.op_frame_host_helper(frameDocument(parent), "syncFrameConnections", [parent]);
            }
          } catch (error) {if (completed) throw error;}
        }
      };
      Object.defineProperty(proto, name, {...descriptor, value: __documentFunction(delegate, name, original.length)});
    }
    for (const name of ["innerHTML", "outerHTML", "textContent"]) {
      const descriptor = Object.getOwnPropertyDescriptor(proto, name);
      if (!descriptor || !descriptor.set) continue;
      const original = descriptor.set;
      const delegate = function(value) {
        const parent = frameApply(frameParentNode, this, []);
        const result = frameApply(original, this, [value]);
        const owner = frameApply(frameDefaultView, frameDocument(this), []);
        if (!owner) return result;
        ops.op_frame_host_helper(frameDocument(this), "syncFrameConnections", [this]);
        if (parent) ops.op_frame_host_helper(frameDocument(parent), "syncFrameConnections", [parent]);
        return result;
      };
      Object.defineProperty(proto, name, {...descriptor, set: __documentFunction(delegate, "set " + name, 1)});
    }
  }
  for (const name of ["setAttribute", "removeAttribute", "setAttributeNS", "removeAttributeNS"]) {
    const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, name);
    if (!descriptor || typeof descriptor.value !== "function") continue;
    const original = descriptor.value;
    const delegate = function(...args) {
      const result = frameApply(original, this, args);
      const attribute = __lower(String(args[__intrinsicApply(__intrinsicEndsWith, name, ["NS"]) ? 1 : 0]));
      if (frameApply(iframeTag, this, []) === "IFRAME" && (attribute === "src" || attribute === "srcdoc")) {
        const owner = frameOwner(this);
        if (owner) ops.op_frame_host_helper(frameDocument(this), "frameSourceChanged", [this]);
      }
      return result;
    };
    Object.defineProperty(Element.prototype, name, {...descriptor, value: __documentFunction(delegate, name, original.length)});
  }
  // `request` is a form navigation's native JSON (method, headers, body bytes).
  const navigateFrame = (el,url,source,request,response) => {
    const record = recordFor(el);
    if (!record || !frameConnected(el) || !record.realm) return;
    record.navigationURL = url; record.navigationSource = source; record.navigationRequest = request || ""; record.navigationResponse = response || "";
    record.started = false; record.loaded = false; record.epoch++; record.navigation = true;
    record.metadata = frameMetadata(el);
    return loadFrame(el);
  };
  ops.op_set_frame_navigator(navigateFrame);
  const nativeCreate = document.createElement.bind(document);
  document.createElement = function(tag, options) {
    const el = nativeCreate(tag, options);
    if (__lower(String(tag)) === "iframe") recordFor(el);
    return el;
  };
  // Retained for child configuration; DOM ownership already determines depth.
  const installFrameFactory = () => {};
  syncConnections();

  ops.op_set_host_capabilities({frameRecordFor:recordFor, accessFrame,
    prepareFrameAdoption, syncFrameConnections:syncConnections,
    frameSourceChanged:changedSource, recaptchaBframeHandshake});
  for (const name of ["frameRecordFor", "frameRealm", "loadFrame", "prepareFrameAdoption",
    "syncFrameConnections", "accessFrame", "frameSourceChanged", "recaptchaBframeHandshake"]) delete __G[name];
})();
"##,
    include_str!("web_geometry.js"),
    r##"
"##,
    include_str!("dedicated_workers.js"),
    r##"
// Media loads (`<audio src>` / `<video src>`) enforce media-src on the resource
// selection step (turbo-surf#204). The engine never fetches the media body, so
// wrap the reflected `src` setter on HTMLMediaElement.prototype and the shared
// setAttribute path: a non-empty src fires op_csp_request("media-src", resolved)
// once per assignment, which queues the Chrome 156 violation shape (full URL as
// blockedURI) through the same path as img-src / worker-src.
(() => {
  "use strict";
  const Media = globalThis.HTMLMediaElement;
  const Source = globalThis.HTMLSourceElement;
  if (typeof Media !== "function" || !Media.prototype) return;
  const resolveURL = globalThis.URL;
  const baseHref = () => { try { return ops.op_document_request_url(); } catch (_e) { return ""; } };
  const check = (url) => {
    const raw = String(url);
    if (!raw) return;
    let resolved = raw;
    try { resolved = new resolveURL(raw, baseHref()).href; } catch (_e) { return; }
    try { ops.op_csp_request(__document, resolved, "media-src", ""); } catch (_e) {}
  };
  // Wrap the reflected `src` setter on both HTMLMediaElement AND
  // HTMLSourceElement — Chrome 156 runs media-src against every <source>
  // considered by the HTMLMediaElement resource-selection algorithm, not just
  // the <audio src>/<video src> direct attr. (surf#204 R3 security finding.)
  const wrapSrcSetter = (Ctor) => {
    if (typeof Ctor !== "function" || !Ctor.prototype) return;
    const descriptor = Object.getOwnPropertyDescriptor(Ctor.prototype, "src");
    if (!descriptor || !descriptor.configurable || typeof descriptor.set !== "function") return;
    const originalSet = descriptor.set;
    const originalGet = descriptor.get;
    const wrappedSet = function (value) { check(value); return originalSet.call(this, value); };
    // Preserve the IDL setter's function name ("set src") so Chrome 156 shape
    // oracles still see `{set:["set src",1]}` through Reflect.ownKeys.
    try { Object.defineProperty(wrappedSet, "name", { value: originalSet.name || "set src" }); } catch (_e) {}
    try {
      Object.defineProperty(Ctor.prototype, "src", {
        configurable: true,
        enumerable: descriptor.enumerable,
        get: originalGet,
        set: wrappedSet,
      });
    } catch (_e) {}
  };
  wrapSrcSetter(Media);
  wrapSrcSetter(Source);
  // NOTE: Element.prototype.setAttribute / setAttributeNS used to be wrapped
  // here too (R3) to cover `elem.setAttribute("src", ...)` on media/source
  // receivers. The wrap routed every DOM attribute mutation across every
  // element through a JS trampoline, which both perturbed script integrity
  // error ordering in resource_integrity.rs and blew the session budget in
  // child_frame_form_targets.rs. Dropped for v0.8.1; the reflected-src setter
  // wrap above still covers `elem.src = "..."` assignments, which is Chrome
  // 156's resource-selection trigger. Follow-up (v0.8.2): specialize a wrap
  // per HTMLMediaElement / HTMLSourceElement subclass so only those receivers
  // pay the per-call cost and the global attribute path stays untouched.
})();

// Web-IDL functions are embedded through V8 FunctionTemplates. Keep the
// intrinsic Function.prototype.toString intact; guest delegates remain live.
(() => {
  const orig = Function.prototype.toString;
  const native = new WeakSet();
  const nativeBindings = new WeakMap();
  const factory = __G.makeNativeFunction;
  const nativize = (delegate, name, len) => {
    if (typeof delegate !== "function") return delegate;
    if (nativeBindings.has(delegate)) return nativeBindings.get(delegate);
    if (orig.call(delegate).includes("[native code]")) return delegate;
    if (typeof factory !== "function") return delegate;
    const fn = factory(delegate, name || delegate.name, len == null ? delegate.length : len);
    native.add(fn);
    nativeBindings.set(delegate, fn);
    return fn;
  };
  // NB: `nativize` stays a closure-local — exposing it as a global (window.__nativize) would itself
  // be a tamper tell. Every shim site that needs it is inside this same IIFE.
  const mark = (fn, name) => {
    if (typeof fn !== "function") return;
    // Don't rename an already-marked function: setInterval/clearInterval/
    // cancelAnimationFrame alias setTimeout/clearTimeout (same object), so the
    // canonical name set first must win.
    if (name && !native.has(fn)) {
      try { Object.defineProperty(fn, "name", { value: name, configurable: true }); } catch (e) {}
    }
    native.add(fn);
  };
  mark(setTimeout, "setTimeout");
  mark(clearTimeout, "clearTimeout");
  mark(requestAnimationFrame, "requestAnimationFrame");
  mark(queueMicrotask, "queueMicrotask");
  mark(fetch, "fetch");
  mark(setInterval); mark(clearInterval);
  mark(cancelAnimationFrame, "cancelAnimationFrame"); // now its own fn, not a clearTimeout alias
  // Event API: the binding's addEventListener/removeEventListener/dispatchEvent are `function`
  // shims — their `.toString()` leaks source AND they carry an own `prototype` (native methods
  // don't). WORSE, they sit as WINDOW OWN-PROPS: real Chrome inherits them from
  // EventTarget.prototype, so `window.hasOwnProperty('addEventListener')` is FALSE in Chrome but
  // was TRUE for us — a checkable tell. Fix: native-shape the methods on EventTarget.prototype,
  // wire window's prototype chain window -> Window.prototype -> EventTarget.prototype (as Chrome
  // does), and DELETE the window (and document) own copies so they're inherited, not own.
  const __evNames = ["addEventListener", "removeEventListener", "dispatchEvent"];
  (() => { try {
    const ET = globalThis.EventTarget;
    if (!ET || !ET.prototype) return;
    for (const name of __evNames) {
      // Prefer a working impl (window's own, else the proto's) and native-shape it on the proto.
      const impl = ET.prototype[name]
        || (Object.prototype.hasOwnProperty.call(globalThis, name) && globalThis[name])
        || (globalThis.document && globalThis.document[name]);
      if (typeof impl === "function") {
        try { ET.prototype[name] = nativize(impl, name, name === "dispatchEvent" ? 1 : 2); } catch (e) {}
      }
    }
    // window -> Window.prototype -> EventTarget.prototype (Chrome's chain). If Window is absent,
    // fall back to inheriting EventTarget.prototype directly so the methods still resolve.
    const W = globalThis.Window;
    try {
      if (W && W.prototype) {
        const properties = Object.create(ET.prototype);
        Object.defineProperty(properties, Symbol.toStringTag, {value:"WindowProperties",configurable:true});
        Object.setPrototypeOf(W.prototype, properties);
        Object.defineProperty(W.prototype, Symbol.toStringTag, {value:"Window",configurable:true});
        // Window inherits from EventTarget and carries the FileSystem constants; instanceof
        // follows the real prototype chain instead of a predicate.
        Object.setPrototypeOf(W, ET);
        delete W[Symbol.hasInstance];
        for (const [name, value] of [["TEMPORARY", 0], ["PERSISTENT", 1]])
          for (const object of [W, W.prototype]) Object.defineProperty(object, name, {value, writable:false, enumerable:true, configurable:false});
        if (Object.hasOwn(globalThis, Symbol.toStringTag)) delete globalThis[Symbol.toStringTag];
        if (Object.getPrototypeOf(globalThis) !== W.prototype) Object.setPrototypeOf(globalThis, W.prototype);
      } else if (Object.getPrototypeOf(globalThis) !== ET.prototype) {
        Object.setPrototypeOf(globalThis, ET.prototype);
      }
    } catch (e) {}
    // Remove the WINDOW own copies so they're inherited via the chain (Chrome: hasOwnProperty
    // false on window). Document keeps native-shaped OWN copies (rtdom's document has no
    // EventTarget proto chain to inherit through; a prototype-less native-marked own method still
    // matches the native-fn SHAPE a collector reads on document.addEventListener).
    for (const name of __evNames) {
      try {
        if (Object.prototype.hasOwnProperty.call(globalThis, name)) delete globalThis[name];
      } catch (e) {}
      try {
        const d = globalThis.document;
        if (d && Object.prototype.hasOwnProperty.call(d, name) && typeof d[name] === "function") {
          d[name] = nativize(d[name], name, name === "dispatchEvent" ? 1 : 2);
        }
      } catch (e) {}
    }
  } catch (e) {} })();
  if (globalThis.Headers) mark(globalThis.Headers, "Headers");
  const nav = globalThis.navigator;
  if (nav && nav.clipboard) { mark(nav.clipboard.writeText, "writeText"); mark(nav.clipboard.readText, "readText"); }
  // Navigator.prototype now holds all 84 members (getters + methods). Native-mask every one so a
  // collector reading `Object.getOwnPropertyDescriptor(Navigator.prototype, k).get.toString()` or
  // a method's `.toString()` sees "[native code]", not JS source. (The getters/methods are arrows,
  // so they already have no own `prototype` — matching native shape.)
  try {
    const np = globalThis.Navigator && globalThis.Navigator.prototype;
    if (np) {
      mark(globalThis.Navigator, "Navigator");
      for (const k of Object.getOwnPropertyNames(np)) {
        const d = Object.getOwnPropertyDescriptor(np, k);
        if (!d) continue;
        if (typeof d.get === "function") mark(d.get, "get " + k);
        if (typeof d.set === "function") mark(d.set, "set " + k);
        if (typeof d.value === "function") mark(d.value, k);
      }
    }
  } catch (e) {}
  // window.postMessage uses a native facade; a collector reading
  // their `.toString()` must see native source, like every other shim.
  if (typeof globalThis.postMessage === "function") mark(globalThis.postMessage, "postMessage");
  // Native-mark the message constructors — they're defined (not created by the NAMES loop), so
  // their `.toString()` would otherwise leak JS source (a tamper tell). Also mark MessagePort's
  // prototype methods so `port.postMessage.toString()` reads native.
  for (const __c of [globalThis.MessageChannel, globalThis.MessagePort, globalThis.BroadcastChannel, globalThis.MessageEvent]) {
    if (typeof __c === "function") mark(__c, __c.name);
  }
  if (globalThis.MessagePort && globalThis.MessagePort.prototype) {
    for (const __m of ["postMessage", "start", "close", "addEventListener", "removeEventListener"]) {
      mark(globalThis.MessagePort.prototype[__m], __m);
    }
  }
  if (globalThis.trustedTypes && typeof globalThis.trustedTypes.createPolicy === "function") mark(globalThis.trustedTypes.createPolicy, "createPolicy");

  // ── Structural browser-surface fidelity ──────────────────────────────────────
  // A no-Chromium engine exposes navigator/screen/document as plain object literals
  // (brand "[object Object]", data props, no host prototypes). A deep fingerprinter
  // (Botguard/reCAPTCHA-class) reads WebIDL brands (Object.prototype.toString), native
  // accessor getters up the prototype chain, and native method sources — all of which a
  // synthetic DOM fails. This block re-homes our synthetic globals behind correctly-named
  // host prototypes carrying NATIVE-marked accessor getters (via the same toString WeakSet
  // above), so the passive/consistency surface reads like real Chrome. It cannot forge the
  // active render tier (canvas/WebGL pixels, real layout cascade, font metrics) — those stay
  // honest gaps. Every section is independently guarded so a failure can't break hydration.
  const G = globalThis;
  const canonicalSubmitEvent = typeof G.SubmitEvent === "function" ? G.SubmitEvent : null;
  const guard = (fn) => { try { fn(); } catch (e) {} };
  const tag = (obj, name) => { if (obj) Object.defineProperty(obj, Symbol.toStringTag, { value: name, configurable: true }); };
  // Canonical Event owns its nonconfigurable isTrusted getter and keeps the
  // host-dispatch record private; writable page flags must never confer trust.
  // Lifecycle transitions remain receiver-local in reused isolates and frames.
  __defineDocumentAccessor("readyState", state => state.readyState);
  // Compose host lifecycle state with native document.open/write/close phases,
  // then restore the prototype-only Web IDL shape before guest code can run.
  Object.defineProperty(__document, "readyState", Object.getOwnPropertyDescriptor(Document.prototype, "readyState"));
  ops.op_register_document_stream_readiness(__document);
  Object.defineProperty(Document.prototype, "readyState", Object.getOwnPropertyDescriptor(__document, "readyState"));
  delete __document.readyState;
  function lifecycleEvent(target, type, bubbles) {
    "use strict";
    const event = new __hostEvent(type, {bubbles});
    ops.op_event_trust(event, -1);
    ops.op_dispatch_host_event(event, target);

  };
  __markDocumentInteractive = () => {
    if (!__G.initialLoading) return;
    __G.initialLoading = false;
    ops.op_csp_finish_parser(__document);
    __G.performancePhase("domInteractive");
    __G.setDocumentReadyState("interactive");
    lifecycleEvent(document, "readystatechange");
    __fontResourceStyleChanged();
  };
  const dispatchDocumentInteractive = () => {
    __markDocumentInteractive();
    __G.performancePhase("domContentLoadedEventStart");
    lifecycleEvent(document, "DOMContentLoaded", true);
    __G.performancePhase("domContentLoadedEventEnd");
    ops.op_page_lifecycle(__document, "domcontentloaded");
  };
  let __documentCompleted = false;
  let __contentLoadGeneration = 0;
  const dispatchDocumentComplete = () => {
    if (__documentCompleted) return;
    __documentCompleted = true;
    __G.performancePhase("domComplete");
    __G.setDocumentReadyState("complete");
    lifecycleEvent(document, "readystatechange");
    __G.performancePhase("loadEventStart");
    lifecycleEvent(globalThis, "load", false);
    __G.performancePhase("loadEventEnd");
    lifecycleEvent(globalThis, "pageshow");
    ops.op_page_lifecycle(__document, "load");
  };
  ops.op_set_host_capabilities({scheduleContentLoad:()=>{const generation=__contentLoadGeneration;__resourceThen(__G.waitForDocumentResources(),()=>{if(generation===__contentLoadGeneration)dispatchDocumentComplete();});}});
  ops.op_set_host_capabilities({documentLoading:()=>{__contentLoadGeneration++;__documentCompleted=false;__G.initialLoading=true;__G.setDocumentReadyState("loading");},markDocumentInteractive:__markDocumentInteractive,dispatchDocumentInteractive,dispatchDocumentComplete});

  // NB: navigator is now a full `Navigator` instance built earlier — zero own props, all 84
  // members (incl. userAgent/platform/webdriver) as native-marked getters on `Navigator.prototype`
  // (marked in the loop above). So the old `hostInterface(nav, "Navigator", …)` re-parenting is
  // GONE — it replaced the real 84-member prototype with a thin 13-getter one (a structural tell).
  // `webdriver` is already a native getter returning false with no own property.


  // WebGL identity uses the host adapter, alongside its pixel executor. Extension
  // and limit compatibility still belongs to the emulated WebGL layer below.
  guard(() => {
    const canvasProto = Object.getPrototypeOf(G.document.createElement("canvas"));
    if (!canvasProto || typeof canvasProto.getContext !== "function" || native.has(canvasProto.getContext)) return;
    const adapter = JSON.parse(ops.op_webgl_metadata());
    // WebGL extension lists for this backend (webgl vs webgl2 differ).
    const EXT1 = ["ANGLE_instanced_arrays","EXT_blend_minmax","EXT_clip_control","EXT_color_buffer_half_float","EXT_depth_clamp","EXT_disjoint_timer_query","EXT_float_blend","EXT_frag_depth","EXT_polygon_offset_clamp","EXT_sRGB","EXT_shader_texture_lod","EXT_texture_compression_bptc","EXT_texture_compression_rgtc","EXT_texture_filter_anisotropic","EXT_texture_mirror_clamp_to_edge","KHR_parallel_shader_compile","OES_element_index_uint","OES_fbo_render_mipmap","OES_standard_derivatives","OES_texture_float","OES_texture_float_linear","OES_texture_half_float","OES_texture_half_float_linear","OES_vertex_array_object","WEBGL_blend_func_extended","WEBGL_color_buffer_float","WEBGL_compressed_texture_astc","WEBGL_compressed_texture_etc","WEBGL_compressed_texture_etc1","WEBGL_compressed_texture_pvrtc","WEBGL_compressed_texture_s3tc","WEBGL_compressed_texture_s3tc_srgb","WEBGL_debug_renderer_info","WEBGL_debug_shaders","WEBGL_depth_texture","WEBGL_draw_buffers","WEBGL_lose_context","WEBGL_multi_draw","WEBGL_polygon_mode"];
    const EXT2 = ["EXT_clip_control","EXT_color_buffer_float","EXT_color_buffer_half_float","EXT_conservative_depth","EXT_depth_clamp","EXT_disjoint_timer_query_webgl2","EXT_float_blend","EXT_polygon_offset_clamp","EXT_render_snorm","EXT_texture_compression_bptc","EXT_texture_compression_rgtc","EXT_texture_filter_anisotropic","EXT_texture_mirror_clamp_to_edge","EXT_texture_norm16","KHR_parallel_shader_compile","NV_shader_noperspective_interpolation","OES_draw_buffers_indexed","OES_sample_variables","OES_shader_multisample_interpolation","OES_texture_float_linear","WEBGL_blend_func_extended","WEBGL_clip_cull_distance","WEBGL_compressed_texture_astc","WEBGL_compressed_texture_etc","WEBGL_compressed_texture_etc1","WEBGL_compressed_texture_pvrtc","WEBGL_compressed_texture_s3tc","WEBGL_compressed_texture_s3tc_srgb","WEBGL_debug_renderer_info","WEBGL_debug_shaders","WEBGL_lose_context","WEBGL_multi_draw","WEBGL_polygon_mode","WEBGL_provoking_vertex","WEBGL_render_shared_exponent","WEBGL_stencil_texturing"];
    // Full WebGL enum constants (captured from live Chrome: 298 for WebGL1, +255 for WebGL2).
    // A real gl context exposes ALL of these on its prototype; ours had only the handful patchGl
    // set for getParameter — so `gl.VERTEX_SHADER` etc. were undefined, both a fingerprint tell
    // AND a functional break (real WebGL code + the GPU bridge get `undefined` enum args → the
    // draw fails and readPixels returns the clear color). Applied to the context prototype below.
    const GL_CONST1 = {ACTIVE_ATTRIBUTES:35721,ACTIVE_TEXTURE:34016,ACTIVE_UNIFORMS:35718,ALIASED_LINE_WIDTH_RANGE:33902,
      ALIASED_POINT_SIZE_RANGE:33901,ALPHA:6406,ALPHA_BITS:3413,ALWAYS:519,ARRAY_BUFFER:34962,
      ARRAY_BUFFER_BINDING:34964,ATTACHED_SHADERS:35717,BACK:1029,BLEND:3042,BLEND_COLOR:32773,
      BLEND_DST_ALPHA:32970,BLEND_DST_RGB:32968,BLEND_EQUATION:32777,BLEND_EQUATION_ALPHA:34877,
      BLEND_EQUATION_RGB:32777,BLEND_SRC_ALPHA:32971,BLEND_SRC_RGB:32969,BLUE_BITS:3412,BOOL:35670,BOOL_VEC2:35671,
      BOOL_VEC3:35672,BOOL_VEC4:35673,BROWSER_DEFAULT_WEBGL:37444,BUFFER_SIZE:34660,BUFFER_USAGE:34661,BYTE:5120,
      CCW:2305,CLAMP_TO_EDGE:33071,COLOR_ATTACHMENT0:36064,COLOR_BUFFER_BIT:16384,COLOR_CLEAR_VALUE:3106,
      COLOR_WRITEMASK:3107,COMPILE_STATUS:35713,COMPRESSED_TEXTURE_FORMATS:34467,CONSTANT_ALPHA:32771,
      CONSTANT_COLOR:32769,CONTEXT_LOST_WEBGL:37442,CULL_FACE:2884,CULL_FACE_MODE:2885,CURRENT_PROGRAM:35725,
      CURRENT_VERTEX_ATTRIB:34342,CW:2304,DECR:7683,DECR_WRAP:34056,DELETE_STATUS:35712,DEPTH_ATTACHMENT:36096,
      DEPTH_BITS:3414,DEPTH_BUFFER_BIT:256,DEPTH_CLEAR_VALUE:2931,DEPTH_COMPONENT:6402,DEPTH_COMPONENT16:33189,
      DEPTH_FUNC:2932,DEPTH_RANGE:2928,DEPTH_STENCIL:34041,DEPTH_STENCIL_ATTACHMENT:33306,DEPTH_TEST:2929,
      DEPTH_WRITEMASK:2930,DITHER:3024,DONT_CARE:4352,DST_ALPHA:772,DST_COLOR:774,DYNAMIC_DRAW:35048,
      ELEMENT_ARRAY_BUFFER:34963,ELEMENT_ARRAY_BUFFER_BINDING:34965,EQUAL:514,FASTEST:4353,FLOAT:5126,
      FLOAT_MAT2:35674,FLOAT_MAT3:35675,FLOAT_MAT4:35676,FLOAT_VEC2:35664,FLOAT_VEC3:35665,FLOAT_VEC4:35666,
      FRAGMENT_SHADER:35632,FRAMEBUFFER:36160,FRAMEBUFFER_ATTACHMENT_OBJECT_NAME:36049,
      FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE:36048,FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE:36051,
      FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL:36050,FRAMEBUFFER_BINDING:36006,FRAMEBUFFER_COMPLETE:36053,
      FRAMEBUFFER_INCOMPLETE_ATTACHMENT:36054,FRAMEBUFFER_INCOMPLETE_DIMENSIONS:36057,
      FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT:36055,FRAMEBUFFER_UNSUPPORTED:36061,FRONT:1028,FRONT_AND_BACK:1032,
      FRONT_FACE:2886,FUNC_ADD:32774,FUNC_REVERSE_SUBTRACT:32779,FUNC_SUBTRACT:32778,GENERATE_MIPMAP_HINT:33170,
      GEQUAL:518,GREATER:516,GREEN_BITS:3411,HIGH_FLOAT:36338,HIGH_INT:36341,
      IMPLEMENTATION_COLOR_READ_FORMAT:35739,IMPLEMENTATION_COLOR_READ_TYPE:35738,INCR:7682,INCR_WRAP:34055,
      INT:5124,INT_VEC2:35667,INT_VEC3:35668,INT_VEC4:35669,INVALID_ENUM:1280,INVALID_FRAMEBUFFER_OPERATION:1286,
      INVALID_OPERATION:1282,INVALID_VALUE:1281,INVERT:5386,KEEP:7680,LEQUAL:515,LESS:513,LINEAR:9729,
      LINEAR_MIPMAP_LINEAR:9987,LINEAR_MIPMAP_NEAREST:9985,LINES:1,LINE_LOOP:2,LINE_STRIP:3,LINE_WIDTH:2849,
      LINK_STATUS:35714,LOW_FLOAT:36336,LOW_INT:36339,LUMINANCE:6409,LUMINANCE_ALPHA:6410,
      MAX_COMBINED_TEXTURE_IMAGE_UNITS:35661,MAX_CUBE_MAP_TEXTURE_SIZE:34076,MAX_FRAGMENT_UNIFORM_VECTORS:36349,
      MAX_RENDERBUFFER_SIZE:34024,MAX_TEXTURE_IMAGE_UNITS:34930,MAX_TEXTURE_SIZE:3379,MAX_VARYING_VECTORS:36348,
      MAX_VERTEX_ATTRIBS:34921,MAX_VERTEX_TEXTURE_IMAGE_UNITS:35660,MAX_VERTEX_UNIFORM_VECTORS:36347,
      MAX_VIEWPORT_DIMS:3386,MEDIUM_FLOAT:36337,MEDIUM_INT:36340,MIRRORED_REPEAT:33648,NEAREST:9728,
      NEAREST_MIPMAP_LINEAR:9986,NEAREST_MIPMAP_NEAREST:9984,NEVER:512,NICEST:4354,NONE:0,NOTEQUAL:517,NO_ERROR:0,
      ONE:1,ONE_MINUS_CONSTANT_ALPHA:32772,ONE_MINUS_CONSTANT_COLOR:32770,ONE_MINUS_DST_ALPHA:773,
      ONE_MINUS_DST_COLOR:775,ONE_MINUS_SRC_ALPHA:771,ONE_MINUS_SRC_COLOR:769,OUT_OF_MEMORY:1285,
      PACK_ALIGNMENT:3333,POINTS:0,POLYGON_OFFSET_FACTOR:32824,POLYGON_OFFSET_FILL:32823,
      POLYGON_OFFSET_UNITS:10752,RED_BITS:3410,RENDERBUFFER:36161,RENDERBUFFER_ALPHA_SIZE:36179,
      RENDERBUFFER_BINDING:36007,RENDERBUFFER_BLUE_SIZE:36178,RENDERBUFFER_DEPTH_SIZE:36180,
      RENDERBUFFER_GREEN_SIZE:36177,RENDERBUFFER_HEIGHT:36163,RENDERBUFFER_INTERNAL_FORMAT:36164,
      RENDERBUFFER_RED_SIZE:36176,RENDERBUFFER_STENCIL_SIZE:36181,RENDERBUFFER_WIDTH:36162,RENDERER:7937,
      REPEAT:10497,REPLACE:7681,RGB:6407,RGB565:36194,RGB5_A1:32855,RGB8:32849,RGBA:6408,RGBA4:32854,RGBA8:32856,
      SAMPLER_2D:35678,SAMPLER_CUBE:35680,SAMPLES:32937,SAMPLE_ALPHA_TO_COVERAGE:32926,SAMPLE_BUFFERS:32936,
      SAMPLE_COVERAGE:32928,SAMPLE_COVERAGE_INVERT:32939,SAMPLE_COVERAGE_VALUE:32938,SCISSOR_BOX:3088,
      SCISSOR_TEST:3089,SHADER_TYPE:35663,SHADING_LANGUAGE_VERSION:35724,SHORT:5122,SRC_ALPHA:770,
      SRC_ALPHA_SATURATE:776,SRC_COLOR:768,STATIC_DRAW:35044,STENCIL_ATTACHMENT:36128,STENCIL_BACK_FAIL:34817,
      STENCIL_BACK_FUNC:34816,STENCIL_BACK_PASS_DEPTH_FAIL:34818,STENCIL_BACK_PASS_DEPTH_PASS:34819,
      STENCIL_BACK_REF:36003,STENCIL_BACK_VALUE_MASK:36004,STENCIL_BACK_WRITEMASK:36005,STENCIL_BITS:3415,
      STENCIL_BUFFER_BIT:1024,STENCIL_CLEAR_VALUE:2961,STENCIL_FAIL:2964,STENCIL_FUNC:2962,STENCIL_INDEX8:36168,
      STENCIL_PASS_DEPTH_FAIL:2965,STENCIL_PASS_DEPTH_PASS:2966,STENCIL_REF:2967,STENCIL_TEST:2960,
      STENCIL_VALUE_MASK:2963,STENCIL_WRITEMASK:2968,STREAM_DRAW:35040,SUBPIXEL_BITS:3408,TEXTURE:5890,
      TEXTURE0:33984,TEXTURE1:33985,TEXTURE10:33994,TEXTURE11:33995,TEXTURE12:33996,TEXTURE13:33997,
      TEXTURE14:33998,TEXTURE15:33999,TEXTURE16:34000,TEXTURE17:34001,TEXTURE18:34002,TEXTURE19:34003,
      TEXTURE2:33986,TEXTURE20:34004,TEXTURE21:34005,TEXTURE22:34006,TEXTURE23:34007,TEXTURE24:34008,
      TEXTURE25:34009,TEXTURE26:34010,TEXTURE27:34011,TEXTURE28:34012,TEXTURE29:34013,TEXTURE3:33987,
      TEXTURE30:34014,TEXTURE31:34015,TEXTURE4:33988,TEXTURE5:33989,TEXTURE6:33990,TEXTURE7:33991,TEXTURE8:33992,
      TEXTURE9:33993,TEXTURE_2D:3553,TEXTURE_BINDING_2D:32873,TEXTURE_BINDING_CUBE_MAP:34068,
      TEXTURE_CUBE_MAP:34067,TEXTURE_CUBE_MAP_NEGATIVE_X:34070,TEXTURE_CUBE_MAP_NEGATIVE_Y:34072,
      TEXTURE_CUBE_MAP_NEGATIVE_Z:34074,TEXTURE_CUBE_MAP_POSITIVE_X:34069,TEXTURE_CUBE_MAP_POSITIVE_Y:34071,
      TEXTURE_CUBE_MAP_POSITIVE_Z:34073,TEXTURE_MAG_FILTER:10240,TEXTURE_MIN_FILTER:10241,TEXTURE_WRAP_S:10242,
      TEXTURE_WRAP_T:10243,TRIANGLES:4,TRIANGLE_FAN:6,TRIANGLE_STRIP:5,UNPACK_ALIGNMENT:3317,
      UNPACK_COLORSPACE_CONVERSION_WEBGL:37443,UNPACK_FLIP_Y_WEBGL:37440,UNPACK_PREMULTIPLY_ALPHA_WEBGL:37441,
      UNSIGNED_BYTE:5121,UNSIGNED_INT:5125,UNSIGNED_SHORT:5123,UNSIGNED_SHORT_4_4_4_4:32819,
      UNSIGNED_SHORT_5_5_5_1:32820,UNSIGNED_SHORT_5_6_5:33635,VALIDATE_STATUS:35715,VENDOR:7936,VERSION:7938,
      VERTEX_ATTRIB_ARRAY_BUFFER_BINDING:34975,VERTEX_ATTRIB_ARRAY_ENABLED:34338,
      VERTEX_ATTRIB_ARRAY_NORMALIZED:34922,VERTEX_ATTRIB_ARRAY_POINTER:34373,VERTEX_ATTRIB_ARRAY_SIZE:34339,
      VERTEX_ATTRIB_ARRAY_STRIDE:34340,VERTEX_ATTRIB_ARRAY_TYPE:34341,VERTEX_SHADER:35633,VIEWPORT:2978,ZERO:0};
    const GL_CONST2 = {ACTIVE_UNIFORM_BLOCKS:35382,ALREADY_SIGNALED:37146,ANY_SAMPLES_PASSED:35887,
      ANY_SAMPLES_PASSED_CONSERVATIVE:36202,COLOR:6144,COLOR_ATTACHMENT1:36065,COLOR_ATTACHMENT10:36074,
      COLOR_ATTACHMENT11:36075,COLOR_ATTACHMENT12:36076,COLOR_ATTACHMENT13:36077,COLOR_ATTACHMENT14:36078,
      COLOR_ATTACHMENT15:36079,COLOR_ATTACHMENT2:36066,COLOR_ATTACHMENT3:36067,COLOR_ATTACHMENT4:36068,
      COLOR_ATTACHMENT5:36069,COLOR_ATTACHMENT6:36070,COLOR_ATTACHMENT7:36071,COLOR_ATTACHMENT8:36072,
      COLOR_ATTACHMENT9:36073,COMPARE_REF_TO_TEXTURE:34894,CONDITION_SATISFIED:37148,COPY_READ_BUFFER:36662,
      COPY_READ_BUFFER_BINDING:36662,COPY_WRITE_BUFFER:36663,COPY_WRITE_BUFFER_BINDING:36663,CURRENT_QUERY:34917,
      DEPTH:6145,DEPTH24_STENCIL8:35056,DEPTH32F_STENCIL8:36013,DEPTH_COMPONENT24:33190,DEPTH_COMPONENT32F:36012,
      DRAW_BUFFER0:34853,DRAW_BUFFER1:34854,DRAW_BUFFER10:34863,DRAW_BUFFER11:34864,DRAW_BUFFER12:34865,
      DRAW_BUFFER13:34866,DRAW_BUFFER14:34867,DRAW_BUFFER15:34868,DRAW_BUFFER2:34855,DRAW_BUFFER3:34856,
      DRAW_BUFFER4:34857,DRAW_BUFFER5:34858,DRAW_BUFFER6:34859,DRAW_BUFFER7:34860,DRAW_BUFFER8:34861,
      DRAW_BUFFER9:34862,DRAW_FRAMEBUFFER:36009,DRAW_FRAMEBUFFER_BINDING:36006,DYNAMIC_COPY:35050,
      DYNAMIC_READ:35049,FLOAT_32_UNSIGNED_INT_24_8_REV:36269,FRAGMENT_SHADER_DERIVATIVE_HINT:35723,
      FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE:33301,FRAMEBUFFER_ATTACHMENT_BLUE_SIZE:33300,
      FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING:33296,FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE:33297,
      FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE:33302,FRAMEBUFFER_ATTACHMENT_GREEN_SIZE:33299,
      FRAMEBUFFER_ATTACHMENT_RED_SIZE:33298,FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE:33303,
      FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER:36052,FRAMEBUFFER_DEFAULT:33304,
      FRAMEBUFFER_INCOMPLETE_MULTISAMPLE:36182,HALF_FLOAT:5131,INTERLEAVED_ATTRIBS:35980,INT_2_10_10_10_REV:36255,
      INT_SAMPLER_2D:36298,INT_SAMPLER_2D_ARRAY:36303,INT_SAMPLER_3D:36299,INT_SAMPLER_CUBE:36300,
      INVALID_INDEX:4294967295,MAX:32776,MAX_3D_TEXTURE_SIZE:32883,MAX_ARRAY_TEXTURE_LAYERS:35071,
      MAX_CLIENT_WAIT_TIMEOUT_WEBGL:37447,MAX_COLOR_ATTACHMENTS:36063,
      MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS:35379,MAX_COMBINED_UNIFORM_BLOCKS:35374,
      MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS:35377,MAX_DRAW_BUFFERS:34852,MAX_ELEMENTS_INDICES:33001,
      MAX_ELEMENTS_VERTICES:33000,MAX_ELEMENT_INDEX:36203,MAX_FRAGMENT_INPUT_COMPONENTS:37157,
      MAX_FRAGMENT_UNIFORM_BLOCKS:35373,MAX_FRAGMENT_UNIFORM_COMPONENTS:35657,MAX_PROGRAM_TEXEL_OFFSET:35077,
      MAX_SAMPLES:36183,MAX_SERVER_WAIT_TIMEOUT:37137,MAX_TEXTURE_LOD_BIAS:34045,
      MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS:35978,MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS:35979,
      MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS:35968,MAX_UNIFORM_BLOCK_SIZE:35376,
      MAX_UNIFORM_BUFFER_BINDINGS:35375,MAX_VARYING_COMPONENTS:35659,MAX_VERTEX_OUTPUT_COMPONENTS:37154,
      MAX_VERTEX_UNIFORM_BLOCKS:35371,MAX_VERTEX_UNIFORM_COMPONENTS:35658,MIN:32775,MIN_PROGRAM_TEXEL_OFFSET:35076,
      OBJECT_TYPE:37138,PACK_ROW_LENGTH:3330,PACK_SKIP_PIXELS:3332,PACK_SKIP_ROWS:3331,PIXEL_PACK_BUFFER:35051,
      PIXEL_PACK_BUFFER_BINDING:35053,PIXEL_UNPACK_BUFFER:35052,PIXEL_UNPACK_BUFFER_BINDING:35055,
      QUERY_RESULT:34918,QUERY_RESULT_AVAILABLE:34919,R11F_G11F_B10F:35898,R16F:33325,R16I:33331,R16UI:33332,
      R32F:33326,R32I:33333,R32UI:33334,R8:33321,R8I:33329,R8UI:33330,R8_SNORM:36756,RASTERIZER_DISCARD:35977,
      READ_BUFFER:3074,READ_FRAMEBUFFER:36008,READ_FRAMEBUFFER_BINDING:36010,RED:6403,RED_INTEGER:36244,
      RENDERBUFFER_SAMPLES:36011,RG:33319,RG16F:33327,RG16I:33337,RG16UI:33338,RG32F:33328,RG32I:33339,
      RG32UI:33340,RG8:33323,RG8I:33335,RG8UI:33336,RG8_SNORM:36757,RGB10_A2:32857,RGB10_A2UI:36975,RGB16F:34843,
      RGB16I:36233,RGB16UI:36215,RGB32F:34837,RGB32I:36227,RGB32UI:36209,RGB8I:36239,RGB8UI:36221,RGB8_SNORM:36758,
      RGB9_E5:35901,RGBA16F:34842,RGBA16I:36232,RGBA16UI:36214,RGBA32F:34836,RGBA32I:36226,RGBA32UI:36208,
      RGBA8I:36238,RGBA8UI:36220,RGBA8_SNORM:36759,RGBA_INTEGER:36249,RGB_INTEGER:36248,RG_INTEGER:33320,
      SAMPLER_2D_ARRAY:36289,SAMPLER_2D_ARRAY_SHADOW:36292,SAMPLER_2D_SHADOW:35682,SAMPLER_3D:35679,
      SAMPLER_BINDING:35097,SAMPLER_CUBE_SHADOW:36293,SEPARATE_ATTRIBS:35981,SIGNALED:37145,
      SIGNED_NORMALIZED:36764,SRGB:35904,SRGB8:35905,SRGB8_ALPHA8:35907,STATIC_COPY:35046,STATIC_READ:35045,
      STENCIL:6146,STREAM_COPY:35042,STREAM_READ:35041,SYNC_CONDITION:37139,SYNC_FENCE:37142,SYNC_FLAGS:37141,
      SYNC_FLUSH_COMMANDS_BIT:1,SYNC_GPU_COMMANDS_COMPLETE:37143,SYNC_STATUS:37140,TEXTURE_2D_ARRAY:35866,
      TEXTURE_3D:32879,TEXTURE_BASE_LEVEL:33084,TEXTURE_BINDING_2D_ARRAY:35869,TEXTURE_BINDING_3D:32874,
      TEXTURE_COMPARE_FUNC:34893,TEXTURE_COMPARE_MODE:34892,TEXTURE_IMMUTABLE_FORMAT:37167,
      TEXTURE_IMMUTABLE_LEVELS:33503,TEXTURE_MAX_LEVEL:33085,TEXTURE_MAX_LOD:33083,TEXTURE_MIN_LOD:33082,
      TEXTURE_WRAP_R:32882,TIMEOUT_EXPIRED:37147,TIMEOUT_IGNORED:-1,TRANSFORM_FEEDBACK:36386,
      TRANSFORM_FEEDBACK_ACTIVE:36388,TRANSFORM_FEEDBACK_BINDING:36389,TRANSFORM_FEEDBACK_BUFFER:35982,
      TRANSFORM_FEEDBACK_BUFFER_BINDING:35983,TRANSFORM_FEEDBACK_BUFFER_MODE:35967,
      TRANSFORM_FEEDBACK_BUFFER_SIZE:35973,TRANSFORM_FEEDBACK_BUFFER_START:35972,TRANSFORM_FEEDBACK_PAUSED:36387,
      TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN:35976,TRANSFORM_FEEDBACK_VARYINGS:35971,UNIFORM_ARRAY_STRIDE:35388,
      UNIFORM_BLOCK_ACTIVE_UNIFORMS:35394,UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES:35395,UNIFORM_BLOCK_BINDING:35391,
      UNIFORM_BLOCK_DATA_SIZE:35392,UNIFORM_BLOCK_INDEX:35386,UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER:35398,
      UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER:35396,UNIFORM_BUFFER:35345,UNIFORM_BUFFER_BINDING:35368,
      UNIFORM_BUFFER_OFFSET_ALIGNMENT:35380,UNIFORM_BUFFER_SIZE:35370,UNIFORM_BUFFER_START:35369,
      UNIFORM_IS_ROW_MAJOR:35390,UNIFORM_MATRIX_STRIDE:35389,UNIFORM_OFFSET:35387,UNIFORM_SIZE:35384,
      UNIFORM_TYPE:35383,UNPACK_IMAGE_HEIGHT:32878,UNPACK_ROW_LENGTH:3314,UNPACK_SKIP_IMAGES:32877,
      UNPACK_SKIP_PIXELS:3316,UNPACK_SKIP_ROWS:3315,UNSIGNALED:37144,UNSIGNED_INT_10F_11F_11F_REV:35899,
      UNSIGNED_INT_24_8:34042,UNSIGNED_INT_2_10_10_10_REV:33640,UNSIGNED_INT_5_9_9_9_REV:35902,
      UNSIGNED_INT_SAMPLER_2D:36306,UNSIGNED_INT_SAMPLER_2D_ARRAY:36311,UNSIGNED_INT_SAMPLER_3D:36307,
      UNSIGNED_INT_SAMPLER_CUBE:36308,UNSIGNED_INT_VEC2:36294,UNSIGNED_INT_VEC3:36295,UNSIGNED_INT_VEC4:36296,
      UNSIGNED_NORMALIZED:35863,VERTEX_ARRAY_BINDING:34229,VERTEX_ATTRIB_ARRAY_DIVISOR:35070,
      VERTEX_ATTRIB_ARRAY_INTEGER:35069,WAIT_FAILED:37149};
    const UNMASKED_VENDOR = 0x9245, UNMASKED_RENDERER = 0x9246, ANISO = 0x84ff;
    const patchGl = (gl, is2) => {
      const M = new Map();
      const set = (name, lit, val) => { const k = (gl[name] !== undefined ? gl[name] : lit); M.set(k, val); };
      set("VENDOR", 0x1f00, "WebKit");
      set("RENDERER", 0x1f01, "WebKit WebGL");
      set("VERSION", 0x1f02, is2 ? "WebGL 2.0 (OpenGL ES 3.0 Chromium)" : "WebGL 1.0 (OpenGL ES 2.0 Chromium)");
      set("SHADING_LANGUAGE_VERSION", 0x8b8c, is2 ? "WebGL GLSL ES 3.00 (OpenGL ES GLSL ES 3.0 Chromium)" : "WebGL GLSL ES 1.0 (OpenGL ES GLSL ES 1.0 Chromium)");
      M.set(UNMASKED_VENDOR, adapter.vendor || "Google Inc. (Apple)");
      M.set(UNMASKED_RENDERER, adapter.renderer || "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)");
      set("MAX_TEXTURE_SIZE", 0x0d33, 16384);
      set("MAX_CUBE_MAP_TEXTURE_SIZE", 0x851c, 16384);
      set("MAX_RENDERBUFFER_SIZE", 0x84e8, 16384);
      set("MAX_VIEWPORT_DIMS", 0x0d3a, new Int32Array([16384, 16384]));
      set("MAX_VERTEX_ATTRIBS", 0x8869, 16);
      set("MAX_VERTEX_UNIFORM_VECTORS", 0x8dfb, 1024);
      set("MAX_FRAGMENT_UNIFORM_VECTORS", 0x8dfd, 1024);
      set("MAX_VARYING_VECTORS", 0x8dfc, 30);
      set("MAX_VERTEX_TEXTURE_IMAGE_UNITS", 0x8b4c, 16);
      set("MAX_TEXTURE_IMAGE_UNITS", 0x8872, 16);
      set("MAX_COMBINED_TEXTURE_IMAGE_UNITS", 0x8b4d, 32);
      set("ALIASED_LINE_WIDTH_RANGE", 0x846e, new Float32Array([1, 1]));
      set("ALIASED_POINT_SIZE_RANGE", 0x846d, new Float32Array([1, 511]));
      set("RED_BITS", 0x0d52, 8); set("GREEN_BITS", 0x0d53, 8); set("BLUE_BITS", 0x0d54, 8);
      set("ALPHA_BITS", 0x0d55, 8); set("DEPTH_BITS", 0x0d56, 24); set("STENCIL_BITS", 0x0d57, 0);
      M.set(ANISO, 16);
      if (is2) {
        set("MAX_3D_TEXTURE_SIZE", 0x8073, 2048);
        set("MAX_ARRAY_TEXTURE_LAYERS", 0x88ff, 2048);
        set("MAX_DRAW_BUFFERS", 0x8824, 8);
        set("MAX_COLOR_ATTACHMENTS", 0x8cdf, 8);
        set("MAX_SAMPLES", 0x8d57, 4);
        set("MAX_UNIFORM_BUFFER_BINDINGS", 0x8a2f, 32);
      }
      const origGetParam = gl.getParameter ? gl.getParameter.bind(gl) : () => null;
      gl.getParameter = function (p) { return M.has(p) ? M.get(p) : origGetParam(p); };
      gl.getSupportedExtensions = function () { return (is2 ? EXT2 : EXT1).slice(); };
      const origGetExt = gl.getExtension ? gl.getExtension.bind(gl) : () => null;
      gl.getExtension = function (name) {
        if (name === "WEBGL_debug_renderer_info") return { UNMASKED_VENDOR_WEBGL: UNMASKED_VENDOR, UNMASKED_RENDERER_WEBGL: UNMASKED_RENDERER };
        if (name === "EXT_texture_filter_anisotropic") return { MAX_TEXTURE_MAX_ANISOTROPY_EXT: ANISO, TEXTURE_MAX_ANISOTROPY_EXT: 0x84fe };
        const known = (is2 ? EXT2 : EXT1).indexOf(name) >= 0;
        const r = origGetExt(name);
        return r || (known ? {} : null);
      };
    };
    // Native-mark every own function on a context instance (they're per-instance own funcs).
    const markOwn = (obj) => {
      if (!obj) return obj;
      for (const k of Object.getOwnPropertyNames(obj)) {
        let d; try { d = Object.getOwnPropertyDescriptor(obj, k); } catch (e) { continue; }
        if (d && typeof d.value === "function") mark(d.value, k);
      }
      return obj;
    };
    // Live WebGL→GPU bridge: override the drawing/state methods to RECORD each call with its
    // REAL args (buffer bytes + shader source — captured at the live call site, so nothing is
    // lossy) into a batch, and on readPixels flush the batch to the host GPU executor
    // (op_webgl_readback) and fill the destination from genuine GPU pixels. Only installed when a
    // host executor is present; otherwise the binding's synthetic context is left as-is. getShader/
    // Program*Parameter report success so a page's compile/link checks pass. Returns real GPU
    // pixels for the common fingerprint draw (shaders + a vertex buffer + drawArrays + readPixels).
    const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const enc64 = (u8) => {
      let o = "";
      for (let i = 0; i < u8.length; i += 3) {
        const a = u8[i], b = i + 1 < u8.length ? u8[i + 1] : 0, c = i + 2 < u8.length ? u8[i + 2] : 0;
        o += B64[a >> 2] + B64[((a & 3) << 4) | (b >> 4)];
        o += i + 1 < u8.length ? B64[((b & 15) << 2) | (c >> 6)] : "=";
        o += i + 2 < u8.length ? B64[c & 63] : "=";
      }
      return o;
    };
    const dec64 = (s) => {
      const L = {}; for (let i = 0; i < 64; i++) L[B64[i]] = i;
      const out = []; let buf = 0, bits = 0;
      for (let i = 0; i < s.length; i++) {
        const v = L[s[i]]; if (v === undefined) continue;
        buf = (buf << 6) | v; bits += 6;
        if (bits >= 8) { bits -= 8; out.push((buf >> bits) & 0xff); }
      }
      return out;
    };
    const installWebglRecorder = (gl) => {
      const op = (ops && ops.op_webgl_readback) || null;
      // op_webgl_readback is ALWAYS registered, so `typeof op` can't tell whether a GPU executor
      // is installed. Only override the binding's synthetic WebGL context when one actually is —
      // otherwise the default build would replace the context with recording stubs for nothing.
      const avail = ops && ops.op_webgl_available;
      if (!op || !avail || !avail()) return;
      const rec = [];
      let hid = 0, lid = 0;
      const H = () => ({ __h: ++hid });
      const bytesOf = (view) => {
        try {
          if (view instanceof ArrayBuffer) return new Uint8Array(view);
          if (view && view.buffer) return new Uint8Array(view.buffer, view.byteOffset || 0, view.byteLength);
        } catch (e) {}
        return new Uint8Array(0);
      };
      const bufType = (v) => (v instanceof Float32Array ? "f32" : v instanceof Uint16Array ? "u16" : "u8");
      const put = (m, a, id) => { const o = { m, a }; if (id != null) o.id = id; rec.push(o); };
      const origReadPixels = gl.readPixels;
      gl.createShader = function (type) { const h = H(); put("createShader", [type], h.__h); return h; };
      gl.shaderSource = function (sh, src) { put("shaderSource", [sh && sh.__h, String(src)]); };
      gl.compileShader = function (sh) { put("compileShader", [sh && sh.__h]); };
      gl.getShaderParameter = function () { return true; };
      gl.getProgramParameter = function () { return true; };
      gl.getShaderInfoLog = function () { return ""; };
      gl.getProgramInfoLog = function () { return ""; };
      gl.createProgram = function () { const h = H(); put("createProgram", [], h.__h); return h; };
      gl.attachShader = function (p, s) { put("attachShader", [p && p.__h, s && s.__h]); };
      gl.linkProgram = function (p) { put("linkProgram", [p && p.__h]); };
      gl.useProgram = function (p) { put("useProgram", [p && p.__h]); };
      gl.createBuffer = function () { const h = H(); put("createBuffer", [], h.__h); return h; };
      gl.bindBuffer = function (t, b) { put("bindBuffer", [t, b ? b.__h : 0]); };
      gl.bufferData = function (t, data, usage) {
        if (typeof data === "number") put("bufferData", [t, { b64: "", t: "u8" }, usage]);
        else put("bufferData", [t, { b64: enc64(bytesOf(data)), t: bufType(data) }, usage]);
      };
      gl.getAttribLocation = function (p, name) { const loc = lid++; put("attribLocation", [p && p.__h, loc, String(name)]); return loc; };
      gl.enableVertexAttribArray = function (loc) { put("enableVertexAttribArray", [loc]); };
      gl.vertexAttribPointer = function (loc, size, type, norm, stride, offset) { put("vertexAttribPointer", [loc, size, type, !!norm, stride | 0, offset | 0]); };
      gl.getUniformLocation = function (p, name) { return { __p: p && p.__h, __u: String(name) }; };
      const uni = (kind) => function (loc) { const vals = Array.prototype.slice.call(arguments, 1); if (loc) put("uniform", [loc.__p, loc.__u, kind, vals]); };
      gl.uniform1f = uni("1f"); gl.uniform2f = uni("2f"); gl.uniform3f = uni("3f"); gl.uniform4f = uni("4f"); gl.uniform1i = uni("1i");
      gl.uniformMatrix4fv = function (loc, transpose, val) { if (loc) put("uniform", [loc.__p, loc.__u, "Matrix4fv", Array.prototype.slice.call(val || [])]); };
      gl.viewport = function (x, y, w, h) { put("viewport", [x, y, w, h]); };
      gl.clearColor = function (r, g, b, a) { put("clearColor", [r, g, b, a]); };
      gl.clear = function (mask) { put("clear", [mask]); };
      gl.drawArrays = function (mode, first, count) { put("drawArrays", [mode, first, count]); };
      gl.drawElements = function (mode, count, type, offset) { put("drawElements", [mode, count, type, offset | 0]); };
      gl.readPixels = function (x, y, w, h, format, type, dst) {
        try {
          const W = gl.drawingBufferWidth || (gl.canvas && gl.canvas.width) || 300;
          const Hh = gl.drawingBufferHeight || (gl.canvas && gl.canvas.height) || 150;
          const out = op(W, Hh, JSON.stringify(rec));
          if (out && dst && dst.length) {
            const bin = dec64(out); // framebuffer RGBA8, top-left origin, W×Hh
            for (let row = 0; row < h; row++) {
              const srcRow = Hh - 1 - (y + row); // readPixels is bottom-left origin → flip
              for (let col = 0; col < w; col++) {
                const si = (srcRow * W + (x + col)) * 4, di = (row * w + col) * 4;
                for (let c = 0; c < 4; c++) dst[di + c] = si + c < bin.length ? bin[si + c] : 0;
              }
            }
            return;
          }
        } catch (e) {}
        if (typeof origReadPixels === "function") { try { return origReadPixels.call(gl, x, y, w, h, format, type, dst); } catch (e) {} }
      };
    };
    const tagNameGetter = __G.domAccessor("tagName", false, "Element");
    const requireCanvas = receiver => {
      if (tagNameGetter.call(receiver) !== "CANVAS") throw new TypeError("Illegal invocation");
    };
    for (const [key, fallback] of [["width",300],["height",150]]) {
      const get = Object.getOwnPropertyDescriptor({get [key]() {
        requireCanvas(this);
        const raw = this.getAttribute(key), match = raw != null && /^[\t\n\f\r ]*\+?(\d+)/.exec(raw);
        const value = match ? Number(match[1]) : fallback;
        return value <= 2147483647 ? value : fallback;
      }},key).get;
      const set = Object.getOwnPropertyDescriptor({set [key](value) {
        requireCanvas(this);const size=Number(value)>>>0;
        this.setAttribute(key,String(size));
        if(this.__ctx2d && this.__ctx2d._ops)this.__ctx2d._ops.length=0;
      }},key).set;
      mark(get,"get "+key);mark(set,"set "+key);
      Object.defineProperty(canvasProto,key,{get,set,enumerable:true,configurable:true});
    }
    const origGetContext = canvasProto.getContext;
    // getContext returns the SAME context object on every call for a given (canvas, kind),
    // so a page that calls it twice would otherwise re-wrap getParameter/readPixels over our
    // own overrides — double-recording draws and eventually stack-overflowing the bind chain.
    // Track patched contexts so each is spoofed + instrumented exactly once.
    const glPatched = new WeakSet(), twoDPatched = new WeakSet();
    const twoDHas = WeakSet.prototype.has, twoDAdd = WeakSet.prototype.add;
    const wrapped = function getContext(kind, opts) {
      requireCanvas(this);
      if (!arguments.length) throw new TypeError("A context type is required");
      const ctx = origGetContext.call(this, kind, opts);
      if (ctx) {
        const k = String(kind || "");
        if ((k === "webgl" || k === "experimental-webgl" || k === "webgl2") && !glPatched.has(ctx)) {
          glPatched.add(ctx);
          try { patchGl(ctx, k === "webgl2"); } catch (e) {}
          try { installWebglRecorder(ctx); } catch (e) {}
          // Give the context its OWN dedicated prototype carrying its methods, then wire it to
          // the named global constructor, so `gl instanceof WebGLRenderingContext` holds and
          // `WebGLRenderingContext.prototype.getParameter` resolves natively. We must NOT reuse
          // the binding's context's shared fallback prototype (a generic object also backing
          // `location` etc.) as the constructor prototype — that would make `location instanceof
          // WebGLRenderingContext` true and collapse the webgl/webgl2 protos onto one, both worse
          // tells. The context methods are per-instance bound closures (they don't read `this`),
          // so moving them onto a private per-context prototype is behaviour-preserving.
          try {
            const ctorName = k === "webgl2" ? "WebGL2RenderingContext" : "WebGLRenderingContext";
            const C = globalThis[ctorName];
            if (C) {
              const proto = {};
              for (const nm of Object.getOwnPropertyNames(ctx)) {
                const dsc = Object.getOwnPropertyDescriptor(ctx, nm);
                if (dsc && typeof dsc.value === "function") {
                  // Prototype-less native shape (no own `prototype`), prototype-resident + marked.
                  const nf = nativize(dsc.value, nm);
                  Object.defineProperty(proto, nm, { value: nf, configurable: true, writable: true });
                  try { delete ctx[nm]; } catch (e) {}
                }
              }
              // The full WebGL enum constants live on the prototype (like Chrome), so `gl.X`
              // resolves for real WebGL code + the recorder captures real enum args (not undefined).
              const consts = k === "webgl2" ? Object.assign({}, GL_CONST1, GL_CONST2) : GL_CONST1;
              for (const cn in consts) {
                if (!(cn in proto)) {
                  Object.defineProperty(proto, cn, { value: consts[cn], enumerable: false, configurable: true, writable: false });
                }
              }
              Object.setPrototypeOf(proto, Object.getPrototypeOf(ctx));
              Object.defineProperty(proto, Symbol.toStringTag, { value: ctorName, configurable: true });
              Object.defineProperty(proto, "constructor", { value: C, configurable: true, writable: true });
              C.prototype = proto;
              Object.setPrototypeOf(ctx, proto);
            }
          } catch (e) {}
        }
        // 2D context: replace the binding's getImageData (an OWN instance method returning synthetic
        // bytes — `fillRect(red); getImageData` read back NON-red, a broken-canvas tell) with one
        // that reads the ACTUAL rendered pixels back through the raw-RGBA rasterizer. Raw pixels
        // have no PNG encoder in the loop, so shapes/solids read back exactly like a real browser.
        if (k === "2d") {
          // Class tag: real Chrome is "[object CanvasRenderingContext2D]"; the binding's ctx tagged
          // as "[object DOMImplementation]" (its shared fallback proto) — a tell. Brand the instance
          // (not the shared proto — that would mistag every other object backed by it, incl.
          // `location`, like the WebGL-proto lesson).
          try {
            Object.defineProperty(ctx, Symbol.toStringTag, { value: "CanvasRenderingContext2D", configurable: true });
          } catch (e) {}
          // getContextAttributes: real Chrome exposes it; its absence is a tell. Return the default
          // 2D context attributes (native-masked), matching a fresh getContext('2d').
          if (typeof ctx.getContextAttributes !== "function") {
            ctx.getContextAttributes = nativize(({ getContextAttributes() {
              return { alpha: true, colorSpace: "srgb", colorType: "unorm8", desynchronized: false, toneMapping: { mode: "standard" }, willReadFrequently: false };
            } }).getContextAttributes, "getContextAttributes", 0);
          }
          // measureText stays the binding's (turbo-surf#133): a branded TextMetrics from the glyph
          // outlines and font metrics of the faces `set_canvas_fonts` registers (the system faces
          // live layout uses plus the document's @font-face faces). The host measurer knows
          // system faces only and widths alone, so routing through it was a metrics tell.
        }
        if (k === "2d" && !__resourceListApply(twoDHas, twoDPatched, [ctx]) && Object.prototype.hasOwnProperty.call(ctx, "getImageData")) {
          __resourceListApply(twoDAdd, twoDPatched, [ctx]);
          const origGID = ctx.getImageData;
          const rgbaOp2 = ops && ops.op_raster_rgba;
          const b64ToBytes = (b64) => { try { const s = __canvasSnapshotAtob(b64); const u = new __canvasSnapshotBytes(s.length); for (let i = 0; i < s.length; i++) u[i] = s.charCodeAt(i); return u; } catch (e) { return null; } };
          ctx.getImageData = nativize(({ getImageData(sx, sy, sw, sh) {
            const cv = __canvasHost.readCanvas(this);
            if (!cv || arguments.length < 4) return __resourceListApply(origGID, this, arguments);
            // Convert authored coordinates once, then let the binding validate
            // signed ranges, zero dimensions and settings using primitive values.
            sx = __canvasSnapshotTrunc(+sx); sy = __canvasSnapshotTrunc(+sy);
            sw = __canvasSnapshotTrunc(+sw); sh = __canvasSnapshotTrunc(+sh);
            const original = __resourceListApply(origGID, this, [sx, sy, sw, sh, arguments[4]]);
            if (sw < 0) { sx += sw; sw = -sw; }
            if (sh < 0) { sy += sh; sh = -sh; }
            {
              const size = __canvasHost.size(cv);
              const W = size ? size[0] : 0, H = size ? size[1] : 0;
              if (rgbaOp2 && ops.op_raster_rgba_available() && size && sw > 0 && sh > 0) {
                const full = b64ToBytes(rgbaOp2(W, H, __canvasHost.snapshotJSON(this)));
                if (full && full.length >= W * H * 4) {
                  const out = new __canvasSnapshotClamped(sw * sh * 4);
                  for (let row = 0; row < sh; row++) {
                    for (let col = 0; col < sw; col++) {
                      const yy = sy + row, xx = sx + col, di = (row * sw + col) * 4;
                      if (yy >= 0 && yy < H && xx >= 0 && xx < W) {
                        const si = (yy * W + xx) * 4;
                        out[di] = full[si]; out[di + 1] = full[si + 1]; out[di + 2] = full[si + 2]; out[di + 3] = full[si + 3];
                      }
                    }
                  }
                  return new __canvasSnapshotImageData(out, sw, sh);
                }
              }
            }
            return original;
          } }).getImageData, "getImageData", 4);
        }
        markOwn(ctx);
      }
      return ctx;
    };
    // Prototype-less native shape (native methods have no own `prototype`); getContext.length === 1.
    canvasProto.getContext = nativize(wrapped, "getContext", 1);
    // Raster-backed toDataURL: replay the binding's 2D display list (ctx._ops) through the
    // host rasterizer (op_raster_png) into a REAL PNG. The binding's stub returns a ~94-byte
    // synthetic blob — an impossible size for rendered content, a canvas-fingerprint tell.
    // Falls back to the binding's blob when no rasterizer is installed or on any error.
    const rasterOp = (ops && ops.op_raster_png) || null;
    const origToDataURL = canvasProto.toDataURL;
    if (typeof origToDataURL === "function") {
      // Concise-method form (no own `prototype`, native shape); toDataURL.length === 0.
      canvasProto.toDataURL = nativize(({ toDataURL(type) {
        requireCanvas(this);
        const size = __canvasHost.size(this);
        if (size && (size[0] === 0 || size[1] === 0)) return "data:,";
        // The raster op only encodes PNG. For a non-PNG request (e.g. the webp-support probe
        // toDataURL('image/webp') or an explicit image/jpeg) defer to the binding's path, which
        // labels the data URL with the requested MIME — returning PNG for a webp request would be
        // both wrong bytes and a tell.
        const mime = typeof type === "string" && type ? type.toLowerCase() : "image/png";
        {
          const ctx = __canvasHost.readContext(this);
          const snapshot = ctx ? __canvasHost.snapshotJSON(ctx) : "[]";
          if (mime === "image/png" && rasterOp && size && snapshot !== null) {
            const b64 = rasterOp(size[0], size[1], snapshot);
            if (b64) return "data:image/png;base64," + b64;
          }
        }
        if (mime === "image/png") throw new __canvasSnapshotError("Canvas PNG encoding is unavailable: the host rasterizer produced no image");
        return origToDataURL.call(this, type);
      } }).toDataURL, "toDataURL", 0);
    }
    if (typeof canvasProto.toBlob === "function") canvasProto.toBlob = nativize(canvasProto.toBlob, "toBlob", 1);
    // Canvas inherits the genuine Element geometry callback; do not shadow it.

  });

  // The canonical binding owns HTMLDocument → Document → Node. Re-home only
  // this runtime's resource/frame wrapper, without inserting another prototype.
  __documentRuntimeState.createElement = G.document.createElement;
  const createElement = ({createElement(tag, options = undefined) {
    const state = __documentState(this);
    if (!arguments.length) throw new TypeError("A tag name is required");
    return state.createElement(String(tag), options);
  }}).createElement;
  Object.defineProperty(G.Document.prototype, "createElement", {value: __documentFunction(createElement, "createElement", 1),
    writable: true, configurable: true, enumerable: true});
  delete G.document.createElement;
  if (Object.hasOwn(G.document, Symbol.toStringTag)) delete G.document[Symbol.toStringTag];

  // window / history / console brands (WINDOW_BRANDS: note console's brand is lowercase).
  guard(() => { if(G.Window?.prototype)tag(G.Window.prototype,"Window"); });
  guard(() => { if (G.console) { tag(G.console, "console"); ["log", "info", "warn", "error", "debug"].forEach((m) => mark(G.console[m], m)); } });
  guard(() => {
    const object = G.performance;
    if (!object) return;
    function Performance() { throw new TypeError("Illegal constructor"); }
    const proto = Object.create(G.EventTarget.prototype);
    Object.defineProperty(proto, "constructor", {value: Performance, configurable: true, writable: true});
    Performance.prototype = proto;
    Object.defineProperty(Performance, "prototype", {writable: false});
    tag(proto, "Performance"); mark(Performance, "Performance");
    for (const key of Reflect.ownKeys(object)) {
      if (typeof key !== "string") {delete object[key];continue;}
      const own = Object.getOwnPropertyDescriptor(object,key);
      if (own?.get) {
        const getter = Object.getOwnPropertyDescriptor({get value(){if(this!==object)throw new TypeError("Illegal invocation");return own.get.call(object);}},"value").get;
        Object.defineProperty(getter,"name",{value:"get "+key,configurable:true});
        const setter=own.set?Object.getOwnPropertyDescriptor({set value(value){if(this!==object)throw new TypeError("Illegal invocation");own.set.call(object,value);}},"value").set:undefined;
        if(setter)Object.defineProperty(setter,"name",{value:"set "+key,configurable:true});
        Object.defineProperty(proto,key,{get:getter,set:setter,enumerable:true,configurable:true});delete object[key];continue;
      }
      const value = object[key];
      if (typeof value === "function") {
        const method = ({[key](...args) {
          if (this !== object) throw new TypeError("Illegal invocation");
          return __intrinsicApply(value, object, args);
        }})[key];
        Object.defineProperty(method, "length", {value: value.length, configurable: true});
        mark(method, key);
        Object.defineProperty(proto, key, {value: method, writable: true, configurable: true, enumerable: true});
      } else {
        const getter = Object.getOwnPropertyDescriptor({get [key]() {
          if (this !== object) throw new TypeError("Illegal invocation");
          return value;
        }}, key).get;
        mark(getter, "get " + key);
        Object.defineProperty(proto, key, {get: getter, configurable: true, enumerable: true});
      }
      delete object[key];
    }
    Object.setPrototypeOf(object, proto);
    G.Performance = Performance;
  });
  // Normalize clock names here; the final native factory binds both the
  // callable Date constructor and its coherent now callback.
  guard(() => { if (G.Date) mark(G.Date, "Date"); });
  guard(() => { if (G.Date && G.Date.now) mark(G.Date.now, "now"); });

  // createElement was re-wrapped as a JS closure above; re-mark it native (create-element-not-native).
  guard(() => { if (G.document && G.document.createElement) mark(G.document.createElement, "createElement"); });

  guard(() => { if (G.CSS) mark(G.CSS.supports, "supports"); });

  // Constructed-object host interfaces we own in JS (brand + native method). The 9 rtdom-native
  // element/Range/Text brands need binding work and stay as residual struct fails.
  const defClass = (name, method, ctorArgsOk) => guard(() => {
    let C = G[name];
    if (typeof C !== "function") { C = function () {}; Object.defineProperty(C, "name", { value: name, configurable: true }); G[name] = C; }
    mark(C, name);
    C.prototype = C.prototype || {};
    tag(C.prototype, name);
    if (method && typeof C.prototype[method] !== "function") { C.prototype[method] = function () {}; }
    if (method) { try { Object.defineProperty(C.prototype[method], "name", { value: method, configurable: true }); } catch (e) {} mark(C.prototype[method]); }
  });
  defClass("Blob", "slice");
  defClass("Headers", null);
  defClass("XMLHttpRequest", "open");
  // defClass native-marks only the one probed method (`open`); mark the rest of the XHR
  // surface too, so `.toString()` on any of them reads native.
  guard(() => {
    const xp = G.XMLHttpRequest && G.XMLHttpRequest.prototype;
    if (xp) ["send", "setRequestHeader", "getResponseHeader", "getAllResponseHeaders",
      "abort", "addEventListener", "removeEventListener", "dispatchEvent"].forEach((m) => {
      if (typeof xp[m] === "function") mark(xp[m], m);
    });
  });
  defClass("URL", null);
  defClass("Event", null);
  defClass("DOMParser", "parseFromString");


  // rtdom nodes/elements expose DISTINCT per-tag prototypes reachable from JS, so brand each
  // (Symbol.toStringTag on the tag's own prototype) and native-mark its checked method IN PLACE
  // (mark the existing function, never shadow it) — clears struct-brand-table + struct-method-not-native
  // without touching the DOM binding.
  guard(() => {
    const brandNode = (obj, name, method) => {
      if (!obj) return;
      let proto = Object.getPrototypeOf(obj);
      // NEVER brand a shared root proto: some rtdom singletons (e.g. document.implementation) have
      // Object.prototype as their direct proto, so tagging the proto would set Symbol.toStringTag on
      // Object.prototype — making Object.prototype.toString.call({}) / [] / new Date() all read the
      // wrong brand (a trivial, high-severity bot tell). Brand the INSTANCE itself in that case.
      if (proto === Object.prototype || proto === null) {
        tag(obj, name);
        // Brand the instance's OWN constructor too (a singleton like document.implementation has
        // Object.prototype as its proto, so it would otherwise report `.constructor === Object`).
        const ctor = ({ [name]: function () {} })[name];
        try { Object.defineProperty(obj, "constructor", { value: ctor, configurable: true }); mark(ctor, name); } catch (e) {}
        proto = null;
      }
      if (proto) {
        tag(proto, name);
        const ctor = typeof G[name] === "function" ? G[name] : ({ [name]: function () {} })[name];
        try { Object.defineProperty(proto, "constructor", { value: ctor, configurable: true }); mark(ctor, name); } catch (e) {}
      }
      if (method) {
        let fn; try { fn = obj[method]; } catch (e) {}
        if (typeof fn !== "function" && proto) { proto[method] = function () {}; fn = proto[method]; try { Object.defineProperty(fn, "name", { value: method, configurable: true }); } catch (e) {} }
        if (typeof fn === "function") mark(fn);
      }
    };
    const d = G.document;
    if (d) {
      brandNode(d.implementation, "DOMImplementation", null);
      brandNode(d.createRange && d.createRange(), "Range", "cloneRange");
    }
  });
  // The canonical binding supplies distinct branded interface prototypes for
  // elements, Text, Comment and DocumentFragment. Do not replace their constant
  // tags with the old shared-prototype fallback getter.

  // Presence of universal host constructors (no-webgl-context / no-audio-context / surface-missing).
  const ensureCtor = (name) => guard(() => { if (typeof G[name] !== "function") { const c = function () {}; Object.defineProperty(c, "name", { value: name, configurable: true }); G[name] = c; } mark(G[name], name); });
  ["WebGLRenderingContext", "WebGL2RenderingContext",
   "IntersectionObserver", "ResizeObserver", "AbortController", "URL", "PerformanceObserver",
   "MutationObserver", "Worker"].forEach(ensureCtor);
  guard(() => { ["fetch", "requestAnimationFrame", "queueMicrotask", "matchMedia"].forEach((n) => { if (typeof G[n] === "function") mark(G[n], n); }); });

  // Document encoding accessors — a real Chrome document reports characterSet/charset/
  // inputEncoding = "UTF-8"; the binding's no-layout document leaves them undefined, a tell
  // an anti-bot collector reads (`document.characterSet`). Define on the document's own
  // prototype so all documents (incl. child realms) inherit; skip if already present.
  guard(() => {
    const d = G.document; if (!d) return;
    for (const key of ["characterSet", "charset", "inputEncoding"]) __defineDocumentAccessor(key, () => "UTF-8");
    for (const key of ["onchange", "onclick", "oninput", "onkeydown", "onkeyup", "onreadystatechange", "onvisibilitychange", "onfullscreenchange", "onfullscreenerror", "onpointerlockchange", "onpointerlockerror", "onsecuritypolicyviolation", "onbeforecopy", "onbeforecut", "onbeforepaste", "onfreeze", "onresume", "onsearch"]) {
      __defineDocumentAccessor(key, state => state.handlers.get(key) || null,
        (state, _receiver, value) => {
          const callback=typeof value === "function" ? value : null;
          const type=key.slice(2), previous=state.handlers.get(key);
          if(previous===callback)return;
          state.handlers.set(key,callback);
          state.handlerListeners ||= new Map();
          const listener=state.handlerListeners.get(key);
          if(callback&&!listener){
            const listener=function(event){const callback=state.handlers.get(key);if(callback)callback.call(this,event);};
            state.handlerListeners.set(key,listener);state.document.addEventListener(type,listener);
          }else if(!callback&&listener){state.document.removeEventListener(type,listener);state.handlerListeners.delete(key);}
        });
    }
  });

  // Keep creation-context delegates private: a retained Document must not resolve
  // these through a WindowProxy that may already point at a newer navigation.
  // getSelection is not delegated: the binding (selection.js) defines it on
  // Document.prototype over per-document native state, so a retained or inert
  // document already gets its own answer (null without a browsing context).
  __documentRuntimeState.members = __newDocumentMembers();
  for (const name of ["close", "open", "write", "writeln", "createEvent", "createNodeIterator", "createRange", "createTreeWalker", "elementFromPoint", "elementsFromPoint", "hasFocus", "implementation", "adoptedStyleSheets", "styleSheets", "contentType", "hidden", "visibilityState", "fullscreenElement"]) {
    // The binding moves bootstrap members off the document onto Document.prototype
    // (Chrome's document owns only `location`, turbo-dom#221): capture either.
    const descriptor = Object.getOwnPropertyDescriptor(__document, name) ?? Object.getOwnPropertyDescriptor(Document.prototype, name);
    if (!descriptor || descriptor.configurable === false) continue;
    __documentRuntimeState.members.set(name, descriptor);
    if (typeof descriptor.value === "function") {
      const method = ({[name](...args) {
        const state = __documentState(this);
        return state.members.get(name).value.apply(this, args);
      }})[name];
      Object.defineProperty(Document.prototype, name, {value: __documentFunction(method, name, descriptor.value.length),
        configurable: true, enumerable: true, writable: true});
      delete __document[name];
    } else {
      __defineDocumentAccessor(name, (state, receiver) => {
        const member = state.members.get(name);
        return member.get ? member.get.call(receiver) : member.value;
      }, descriptor.set ? (state, receiver, value) => state.members.get(name).set.call(receiver, value)
        : name==="adoptedStyleSheets" && descriptor.writable ? (state, _receiver, value) => {state.members.get(name).value=value;} : undefined);
    }
  }
  // A member the binding already defines on Document.prototype (fullscreenElement)
  // is not an own document property; capture its native getter before guest code runs.
  const __aliasPrototypeGetters = new Map();
  for (const name of ["hidden", "visibilityState", "fullscreenElement"]) {
    const getter = Object.getOwnPropertyDescriptor(Document.prototype, name)?.get;
    if (getter) __aliasPrototypeGetters.set(name, getter);
  }
  for (const [alias, name] of Object.entries({webkitHidden:"hidden", webkitVisibilityState:"visibilityState",
    webkitFullscreenElement:"fullscreenElement", webkitCurrentFullScreenElement:"fullscreenElement",
    webkitIsFullScreen:"fullscreenElement"})) {
    __defineDocumentAccessor(alias, (state, receiver) => {
      const member=state.members.get(name);
      const value=member ? (member.get ? member.get.call(receiver) : member.value)
        : __aliasPrototypeGetters.get(name).call(receiver);
      return alias==="webkitIsFullScreen" ? value!=null : value;
    });
  }
  __defineDocumentAccessor("defaultView", state => ops.op_document_has_active_window(state.document) ? state.window : null);
  // The root's children through captured accessors, never the page-replaceable
  // Document/Element members or Array statics (turbo-surf#87).
  const rootElement = receiver => __intrinsicApply(__documentFirstElementChild, receiver, []);
  const rootChild = (receiver, accept) => {
    const root = rootElement(receiver);
    if (!root) return null;
    for (let child = __intrinsicApply(__elementFirstElementChild, root, []); child; child = __intrinsicApply(__elementNextElementSibling, child, []))
      if (accept(__intrinsicApply(__resourceLocalName, child, []))) return child;
    return null;
  };
  __defineDocumentAccessor("documentElement", (_state, receiver) => rootElement(receiver));
  __defineDocumentAccessor("head", (_state, receiver) => rootChild(receiver, name => name === "head"));
  __defineDocumentAccessor("body", (_state, receiver) => {
    return rootChild(receiver, name => name === "body" || name === "frameset");
  }, (_state, receiver, value) => {
    if (value != null) __documentType.call(value);
    if (!value || !["body", "frameset"].includes(value.localName) || value.namespaceURI !== "http://www.w3.org/1999/xhtml")
      throw new DOMException("The new body is not a body or frameset element", "HierarchyRequestError");
    const current = receiver.body;
    if (value === current) return;
    if (current) current.parentNode.replaceChild(value, current);
    else if (receiver.documentElement) receiver.documentElement.appendChild(value);
    else throw new DOMException("The document has no document element", "HierarchyRequestError");
  });

  // Native-mask the Permissions API method: real `navigator.permissions.query.toString()`
  // reports "[native code]"; our JS closure would leak source (an anti-tamper tell).
  guard(() => {
    const permissions = G.navigator && G.navigator.permissions, query = permissions && permissions.query;
    if (!permissions || typeof query !== "function") return;
    function Permissions() {throw new TypeError("Illegal constructor");}
    const proto = Object.create(Object.prototype);
    Object.defineProperty(proto, "constructor", {value: Permissions, configurable: true, writable: true});
    Permissions.prototype = proto; Object.defineProperty(Permissions, "prototype", {writable: false});
    tag(proto, "Permissions");mark(Permissions, "Permissions");
    const ErrorType = G.TypeError, apply = Reflect.apply,
      promiseReject = G.Promise.reject, PromiseType=G.Promise,
      records=__interfaceMap("Permissions.query");
    records.set(permissions,query);
    const method = ({query(descriptor) {
      const implementation=records.get(this);
      if (!implementation || !arguments.length)
        return apply(promiseReject,PromiseType,[new ErrorType("Illegal invocation")]);
      return apply(implementation, this, [descriptor]);
    }}).query;
    mark(method, "query");
    Object.defineProperty(proto, "query", {value: method, enumerable: true, writable: true, configurable: true});
    delete permissions.query; Object.setPrototypeOf(permissions, proto); G.Permissions = Permissions;
  });


  // offsetWidth / offsetHeight via the host's real font measurer (op_measure_text, system fonts).
  // A no-layout DOM reports neither, so a font-detection probe (span metrics per font-family) sees
  // fontCount 0 (no-system-fonts). Defined on the base element/node prototype so all elements inherit;
  // measures the node's own text under its computed font. No host measurer installed => 0 (honest).
  guard(() => {
    const measure = (elm) => {
      try {
        const t = elm && elm.textContent; if (!t) return null;
        const op = ops.op_measure_text; if (!op) return null;
        const cs = G.getComputedStyle(elm);
        const fam = (cs && cs.fontFamily) || "sans-serif";
        const size = parseFloat((cs && cs.fontSize) || "16") || 16;
        const r = JSON.parse(op(String(t), String(fam), size));
        return r && r.length === 2 ? r : null;
      } catch (e) { return null; }
    };
    const p = G.HTMLElement?.prototype;
    if (p) {
      const valid = receiver => {
        if (__documentType.call(receiver) !== 1 || receiver.namespaceURI !== "http://www.w3.org/1999/xhtml") throw new TypeError("Illegal invocation");
      };
      for (const [name, dimension] of [["offsetWidth", 0], ["offsetHeight", 1]]) {
        if (!Object.getOwnPropertyDescriptor(p, name)) Object.defineProperty(p, name, {
          configurable: true, enumerable: true, get() {
            valid(this);
            if (!this.isConnected) return 0;
            const value = measure(this);
            return value ? Math.round(value[dimension]) : 0;
          },
        });
      }
    }
  });

  // Chrome-desktop feature markers (ua-version-spoof): each must be PRESENT for a claimed major of
  // 139..148; existence-only stubs (probed via `in`), never invoked. NB: deliberately NOT adding any
  // Gecko/WebKit marker (e.g. GestureEvent) that would re-trip the engine check.
  guard(() => {
    const ns = (path) => { const segs = path.split("."); let o = G;
      for (let i = 0; i < segs.length - 1; i++) { const s = segs[i]; if (o[s] == null) o[s] = (s === "prototype") ? {} : function () {}; o = o[s]; }
      const last = segs[segs.length - 1]; if (!(last in o)) o[last] = function () {}; };
    ["Object.groupBy", "Promise.withResolvers", "Array.fromAsync", "Uint8Array.fromBase64",
     "IDBObjectStore.prototype.getAllRecords",
     "PerformanceResourceTiming.prototype.contentEncoding", "Map.prototype.getOrInsert"].forEach(ns);
    if (!("Temporal" in G)) G.Temporal = {};
    if (typeof Math.sumPrecise !== "function") Math.sumPrecise = function sumPrecise() { return 0; };
  });

  // Pad window's own-property count above the fake-DOM floor (window-prop-count-low, <600). These are
  // genuine Chrome global interface names; define any absent as a stub constructor (also improves the
  // window-surface realism). Not load-bearing — a weak, corroborating tell.
  guard(() => {
    const NAMES = ("HTMLElement HTMLDivElement HTMLSpanElement HTMLBodyElement HTMLHeadElement HTMLHtmlElement " +
      "HTMLParagraphElement HTMLImageElement HTMLButtonElement HTMLSelectElement HTMLOptionElement HTMLTextAreaElement " +
      "HTMLLabelElement HTMLFormElement HTMLTableElement HTMLTableRowElement HTMLTableCellElement HTMLUListElement " +
      "HTMLOListElement HTMLLIElement HTMLHeadingElement HTMLScriptElement HTMLStyleElement HTMLLinkElement HTMLMetaElement " +
      "HTMLIFrameElement HTMLCanvasElement HTMLVideoElement HTMLAudioElement HTMLMediaElement HTMLSourceElement " +
      "HTMLTrackElement HTMLPictureElement HTMLTemplateElement HTMLSlotElement HTMLDetailsElement HTMLDialogElement " +
      "SVGElement SVGSVGElement SVGRectElement SVGCircleElement SVGPathElement SVGGElement SVGTextElement SVGUseElement " +
      "CSSStyleSheet CSSStyleRule CSSMediaRule CSSKeyframesRule CSSKeyframeRule CSSSupportsRule CSSFontFaceRule " +
      "CSSStyleDeclaration StyleSheet MediaQueryList DOMRect DOMRectReadOnly DOMPoint DOMMatrix DOMTokenList NamedNodeMap " +
      "NodeList HTMLCollection Attr CharacterData ProcessingInstruction CDATASection ShadowRoot CustomEvent MouseEvent " +
      "KeyboardEvent PointerEvent TouchEvent WheelEvent FocusEvent InputEvent UIEvent DragEvent ClipboardEvent " +
      "AnimationEvent TransitionEvent ProgressEvent MessageEvent CloseEvent ErrorEvent PopStateEvent HashChangeEvent " +
      "StorageEvent PageTransitionEvent BeforeUnloadEvent GamepadEvent SubmitEvent FormDataEvent " +
      "AbortSignal EventTarget FileReader File FormData ReadableStream WritableStream TransformStream " +
      "TextEncoder TextDecoder TextEncoderStream TextDecoderStream CompressionStream DecompressionStream " +
      "BroadcastChannel MessageChannel MessagePort WebSocket XMLHttpRequestUpload XMLSerializer XPathEvaluator " +
      "XPathResult NodeIterator TreeWalker MutationRecord PerformanceEntry PerformanceMark PerformanceMeasure " +
      "PerformanceNavigationTiming PerformanceResourceTiming PerformanceObserverEntryList PerformancePaintTiming " +
      "IntersectionObserverEntry ResizeObserverEntry ReportingObserver CacheStorage Cache " +
      "ServiceWorker ServiceWorkerContainer ServiceWorkerRegistration Notification PushManager Permissions PermissionStatus " +
      "Geolocation MediaStream MediaStreamTrack RTCPeerConnection RTCDataChannel AudioBuffer AudioNode GainNode OscillatorNode " +
      "AnalyserNode BiquadFilterNode DynamicsCompressorNode Image Audio Option Path2D ImageData ImageBitmap OffscreenCanvas " +
      "IDBDatabase IDBTransaction IDBObjectStore IDBIndex IDBCursor IDBKeyRange IDBRequest IDBFactory " +
      "VisualViewport Screen History Location Navigator BarProp CSSFontFeatureValuesRule " +
      "SVGLineElement SVGPolygonElement SVGPolylineElement SVGEllipseElement SVGImageElement SVGDefsElement " +
      "SVGClipPathElement SVGLinearGradientElement SVGRadialGradientElement SVGStopElement SVGSymbolElement " +
      "SVGMarkerElement SVGPatternElement SVGMaskElement SVGFilterElement SVGTitleElement SVGDescElement " +
      "SVGAnimateElement SVGForeignObjectElement SVGTextPathElement SVGTSpanElement SVGViewElement SVGSwitchElement " +
      "HTMLAreaElement HTMLBaseElement HTMLBRElement HTMLDataElement HTMLDataListElement HTMLDListElement " +
      "HTMLEmbedElement HTMLFieldSetElement HTMLHRElement HTMLLegendElement HTMLMapElement HTMLMenuElement " +
      "HTMLMeterElement HTMLModElement HTMLObjectElement HTMLOptGroupElement HTMLOutputElement HTMLParamElement " +
      "HTMLPreElement HTMLProgressElement HTMLQuoteElement HTMLTableCaptionElement HTMLTableColElement " +
      "HTMLTableSectionElement HTMLTimeElement HTMLTitleElement HTMLUnknownElement HTMLMarqueeElement HTMLFontElement " +
      "CSSConditionRule CSSGroupingRule CSSImportRule CSSNamespaceRule CSSPageRule CSSCounterStyleRule CSSLayerBlockRule " +
      "CSSLayerStatementRule CSSPropertyRule CSSNestedDeclarations CSSPositionTryRule CSSTransition CSSAnimation " +
      "CSSNumericValue CSSUnitValue CSSKeywordValue CSSMathSum CSSTransformValue CSSUnparsedValue CSSVariableReferenceValue " +
      "DOMRectList DOMStringList DOMStringMap DOMException DOMImplementation DOMParser Range StaticRange " +
      "AbstractRange Selection Comment Text CDATASection DocumentType DocumentFragment ShadowRoot Element " +
      "IntersectionObserver ResizeObserver ReportingObserver PerformanceObserver MutationObserver " +
      "Worklet AudioWorklet AudioWorkletNode Blob FileSystemHandle FileSystemFileHandle " +
      "FileSystemDirectoryHandle FileSystemWritableFileStream StorageManager NavigatorUAData Sanitizer TrustedHTML " +
      "TrustedScript TrustedScriptURL TrustedTypePolicy TrustedTypePolicyFactory Highlight HighlightRegistry " +
      "EyeDropper FragmentDirective NavigateEvent Navigation NavigationHistoryEntry NavigationTransition " +
      "CookieStore CookieChangeEvent PressureObserver ScreenDetails ScreenDetailed WakeLock WakeLockSentinel " +
      "MediaQueryListEvent PictureInPictureEvent PictureInPictureWindow RemotePlayback TextTrack TextTrackCue " +
      "VTTCue TextTrackList TimeRanges MediaError MediaEncryptedEvent SourceBuffer MediaSource " +
      "AudioData VideoFrame EncodedAudioChunk EncodedVideoChunk ImageTrack ImageDecoder GPUDevice GPUAdapter " +
      "GPUBuffer GPUTexture GPUCanvasContext WebGLBuffer WebGLProgram WebGLShader WebGLTexture WebGLFramebuffer " +
      "WebGLRenderbuffer WebGLUniformLocation WebGLActiveInfo WebGLContextEvent WebGLVertexArrayObject " +
      "CanvasGradient CanvasPattern CanvasRenderingContext2D OffscreenCanvasRenderingContext2D Path2D TextMetrics").split(/\s+/);
    for (const n of NAMES) { if (n && typeof G[n] === "undefined") { const c = function () {}; try { Object.defineProperty(c, "name", { value: n, configurable: true }); } catch (e) {} G[n] = c; mark(c, n); } }
  });

  // Extend the window surface to real Chrome's full breadth (measured live: 1235 own props vs our
  // ~527) so `X in window` / `typeof window.X` presence checks pass for the ~740 globals we lacked.
  // Three groups from a Chrome-vs-turbo-surf diff: interface constructors (stub fns), on* event-
  // handler slots (null, like Chrome until assigned), and misc methods/props/bar objects. Weak
  // corroborating surface (BotGuard reads presence), not load-bearing. Chrome 158 dropped the
  // XSLTProcessor constructor (gone from branded 158.0.8127.107), so it is no longer stubbed here;
  // the Chrome 158 install surface (HTMLInstallElement / InstallResultEvent / CanvasPaintEvent /
  // ElementGeometryUpdateEvent / ElementImage / TrustedHTMLParserOptions / the `oninstallresult`
  // handler) is provided for real by turbo-dom's browser-env, so the guard below skips those names
  // and surf never name-only-stubs them (turbo-surf#556, turbo-dom#598/#599/#600).
  guard(() => {
    const IFACES = ("AbsoluteOrientationSensor Accelerometer AnimationTrigger AudioDecoder AudioEncoder AudioListener " +
      "AudioParamMap AudioPlaybackStats AudioProcessingEvent AudioSinkInfo AuthenticatorAssertionResponse " +
      "AuthenticatorAttestationResponse AuthenticatorResponse BackgroundFetchManager BackgroundFetchRecord " +
      "BackgroundFetchRegistration BarcodeDetector BatteryManager BeforeInstallPromptEvent BlobEvent " +
      "Bluetooth BluetoothCharacteristicProperties BluetoothDevice BluetoothRemoteGATTCharacteristic " +
      "BluetoothRemoteGATTDescriptor BluetoothRemoteGATTServer BluetoothRemoteGATTService BluetoothUUID " +
      "BrowserCaptureMediaStreamTrack CSPViolationReportBody CSSContainerRule CSSFontPaletteValuesRule " +
      "CSSFunctionDeclarations CSSFunctionDescriptors CSSFunctionRule CSSImageValue CSSMarginRule " +
      "CSSMathClamp CSSMathInvert CSSMathMax CSSMathMin CSSMathNegate CSSMathProduct CSSMathValue " +
      "CSSMatrixComponent CSSNumericArray CSSPerspective CSSPositionTryDescriptors CSSPositionValue " +
      "CSSPseudoElement CSSRotate CSSScale CSSScopeRule CSSSkew CSSSkewX CSSSkewY CSSStartingStyleRule " +
      "CSSStyleValue CSSTransformComponent CSSTranslate CSSViewTransitionRule " +
      "CanvasCaptureMediaStreamTrack CaptureController ChannelMergerNode ChannelSplitterNode " +
      "ChapterInformation CharacterBoundsUpdateEvent Clipboard ClipboardChangeEvent ClipboardItem " +
      "CloseWatcher ConstantSourceNode ContentVisibilityAutoStateChangeEvent ConvolverNode " +
      "CookieStoreManager CrashReportContext CreateMonitor Credential CredentialsContainer CropTarget " +
      "DOMError DelegatedInkTrailPresenter " +
      "DeviceMotionEvent DeviceMotionEventAcceleration DeviceMotionEventRotationRate " +
      "DeviceOrientationEvent DevicePosture DigitalCredential DocumentPictureInPicture " +
      "DocumentPictureInPictureEvent EditContext EventSource External FederatedCredential Fence " +
      "FencedFrameConfig FetchLaterResult FileSystemObserver FontData FontFace FontFaceSet " +
      "FontFaceSetLoadEvent GPU GPUAdapterInfo GPUBindGroup GPUBindGroupLayout GPUBufferUsage " +
      "GPUColorWrite GPUCommandBuffer GPUCommandEncoder GPUCompilationInfo GPUCompilationMessage " +
      "GPUComputePassEncoder GPUComputePipeline GPUDeviceLostInfo GPUError GPUExternalTexture " +
      "GPUInternalError GPUMapMode GPUOutOfMemoryError GPUPipelineError GPUPipelineLayout GPUQuerySet " +
      "GPUQueue GPURenderBundle GPURenderBundleEncoder GPURenderPassEncoder GPURenderPipeline GPUSampler " +
      "GPUShaderModule GPUShaderStage GPUSupportedFeatures GPUSupportedLimits GPUTextureUsage " +
      "GPUTextureView GPUUncapturedErrorEvent GPUValidationError Gamepad GamepadButton " +
      "GamepadHapticActuator GeolocationCoordinates GeolocationPosition GeolocationPositionError " +
      "GravitySensor Gyroscope HID HIDConnectionEvent HIDDevice HIDInputReportEvent HTMLCameraElement " +
      "HTMLDirectoryElement HTMLFencedFrameElement HTMLFrameElement HTMLFrameSetElement " +
      "HTMLGeolocationElement HTMLMicrophoneElement HTMLOptionsCollection HTMLSelectedContentElement " +
      "HTMLUserMediaElement IDBCursorWithValue IDBOpenDBRequest IDBRecord IDBVersionChangeEvent " +
      "IIRFilterNode IdentityCredential IdentityCredentialError IdentityProvider IdleDeadline IdleDetector " +
      "ImageBitmapRenderingContext ImageCapture ImageTrackList Ink InputDeviceCapabilities InputDeviceInfo " +
      "IntegrityViolationReportBody InteractionContentfulPaint InterestEvent Keyboard KeyboardLayoutMap " +
      "LanguageDetector LanguageModel LargestContentfulPaint LaunchParams LaunchQueue LayoutShift " +
      "LayoutShiftAttribution LinearAccelerationSensor Lock LockManager MIDIAccess MIDIConnectionEvent " +
      "MIDIInput MIDIInputMap MIDIMessageEvent MIDIOutput MIDIOutputMap MIDIPort MathMLElement " +
      "MediaCapabilities MediaDeviceInfo MediaDevices MediaElementAudioSourceNode MediaKeyMessageEvent " +
      "MediaKeySession MediaKeyStatusMap MediaKeySystemAccess MediaKeys MediaMetadata MediaRecorder " +
      "MediaSession MediaSourceHandle MediaStreamAudioDestinationNode MediaStreamAudioSourceNode " +
      "MediaStreamEvent MediaStreamTrackAudioStats MediaStreamTrackEvent MediaStreamTrackGenerator " +
      "MediaStreamTrackProcessor MediaStreamTrackVideoStats MimeType MimeTypeArray NavigationActivation " +
      "NavigationCurrentEntryChangeEvent NavigationDestination NavigationPrecommitController " +
      "NavigationPreloadManager NavigatorLogin NavigatorManagedData NetworkInformation " +
      "NotRestoredReasonDetails NotRestoredReasons OTPCredential OpaqueRange OrientationSensor " +
      "Origin OverconstrainedError PageRevealEvent PageSwapEvent PannerNode PasswordCredential " +
      "PaymentAddress PaymentManager PaymentMethodChangeEvent PaymentRequest PaymentRequestUpdateEvent " +
      "PaymentResponse PerformanceElementTiming PerformanceEventTiming PerformanceLongAnimationFrameTiming " +
      "PerformanceLongTaskTiming PerformanceNavigation PerformanceScriptTiming PerformanceServerTiming " +
      "PerformanceSoftNavigation PerformanceTiming PerformanceTimingConfidence PeriodicSyncManager " +
      "PeriodicWave Plugin PluginArray Presentation PresentationAvailability PresentationConnection " +
      "PresentationConnectionAvailableEvent PresentationConnectionCloseEvent PresentationConnectionList " +
      "PresentationReceiver PresentationRequest PressureRecord Profiler PromiseRejectionEvent " +
      "ProtectedAudience PublicKeyCredential PushSubscription PushSubscriptionOptions QuotaExceededError " +
      "RTCCertificate RTCDTMFSender RTCDTMFToneChangeEvent RTCDataChannelEvent RTCDtlsTransport " +
      "RTCEncodedAudioFrame RTCEncodedVideoFrame RTCError RTCErrorEvent RTCIceCandidate RTCIceTransport " +
      "RTCPeerConnectionIceErrorEvent RTCPeerConnectionIceEvent RTCRtpReceiver RTCRtpScriptTransform " +
      "RTCRtpSender RTCRtpTransceiver RTCSctpTransport RTCSessionDescription RTCStatsReport RTCTrackEvent " +
      "RelativeOrientationSensor ReportBody ResizeObserverSize RestrictionTarget SVGAElement SVGAngle " +
      "SVGAnimateMotionElement SVGAnimateTransformElement SVGAnimatedAngle SVGAnimatedBoolean " +
      "SVGAnimatedEnumeration SVGAnimatedInteger SVGAnimatedLength SVGAnimatedLengthList SVGAnimatedNumber " +
      "SVGAnimatedNumberList SVGAnimatedPreserveAspectRatio SVGAnimatedRect SVGAnimatedString " +
      "SVGAnimatedTransformList SVGAnimationElement SVGComponentTransferFunctionElement SVGFEBlendElement " +
      "SVGFEColorMatrixElement SVGFEComponentTransferElement SVGFECompositeElement " +
      "SVGFEConvolveMatrixElement SVGFEDiffuseLightingElement SVGFEDisplacementMapElement " +
      "SVGFEDistantLightElement SVGFEDropShadowElement SVGFEFloodElement SVGFEFuncAElement " +
      "SVGFEFuncBElement SVGFEFuncGElement SVGFEFuncRElement SVGFEGaussianBlurElement SVGFEImageElement " +
      "SVGFEMergeElement SVGFEMergeNodeElement SVGFEMorphologyElement SVGFEOffsetElement " +
      "SVGFEPointLightElement SVGFESpecularLightingElement SVGFESpotLightElement SVGFETileElement " +
      "SVGFETurbulenceElement SVGGeometryElement SVGGradientElement SVGGraphicsElement SVGLength " +
      "SVGLengthList SVGMPathElement SVGMatrix SVGMetadataElement SVGNumber SVGNumberList SVGPoint " +
      "SVGPointList SVGPreserveAspectRatio SVGRect SVGScriptElement SVGSetElement SVGStringList " +
      "SVGStyleElement SVGTextContentElement SVGTextPositioningElement SVGTransform SVGTransformList " +
      "SVGUnitTypes Scheduler Scheduling ScreenOrientation ScriptProcessorNode ScrollTimeline Sensor " +
      "SensorErrorEvent Serial SerialPort SnapEvent SourceBufferList SpeechGrammar SpeechGrammarList " +
      "SpeechRecognition SpeechRecognitionErrorEvent SpeechRecognitionEvent SpeechRecognitionPhrase " +
      "SpeechSynthesis SpeechSynthesisErrorEvent SpeechSynthesisEvent SpeechSynthesisUtterance " +
      "SpeechSynthesisVoice StorageBucket StorageBucketManager StylePropertyMap StylePropertyMapReadOnly " +
      "Summarizer SyncManager TaskAttributionTiming TaskController TaskPriorityChangeEvent " +
      "TaskSignal TextEvent TextFormat TextFormatUpdateEvent TextTrackCueList TextUpdateEvent " +
      "TimelineTrigger TimelineTriggerRange TimelineTriggerRangeList Touch TouchList TrackEvent Translator " +
      "URLPattern USB USBAlternateInterface USBConfiguration USBConnectionEvent USBDevice USBEndpoint " +
      "USBInTransferResult USBInterface USBIsochronousInTransferPacket USBIsochronousInTransferResult " +
      "USBIsochronousOutTransferPacket USBIsochronousOutTransferResult USBOutTransferResult " +
      "VideoColorSpace VideoDecoder VideoEncoder VideoPlaybackQuality ViewTimeline " +
      "Viewport VirtualKeyboard VirtualKeyboardGeometryChangeEvent " +
      "VisibilityStateEntry WGSLLanguageFeatures WebGLObject WebGLQuery WebGLSampler " +
      "WebGLShaderPrecisionFormat WebGLSync WebGLTransformFeedback WebKitMutationObserver WebSocketError " +
      "WebSocketStream WebTransport WebTransportBidirectionalStream WebTransportDatagramDuplexStream " +
      "WebTransportError WindowControlsOverlay WindowControlsOverlayGeometryChangeEvent " +
      "XMLHttpRequestEventTarget XRAnchor XRAnchorSet XRBoundedReferenceSpace XRCPUDepthInformation " +
      "XRCamera XRCompositionLayer XRCubeLayer XRCylinderLayer XRDOMOverlayState XRDepthInformation " +
      "XREquirectLayer XRFrame XRHand XRHitTestResult XRHitTestSource XRInputSource XRInputSourceArray " +
      "XRInputSourceEvent XRInputSourcesChangeEvent XRJointPose XRJointSpace XRLayer XRLayerEvent " +
      "XRLightEstimate XRLightProbe XRPlane XRPlaneSet XRPose XRProjectionLayer XRQuadLayer XRRay " +
      "XRReferenceSpace XRReferenceSpaceEvent XRRenderState XRRigidTransform XRSession XRSessionEvent " +
      "XRSpace XRSubImage XRSystem XRTransientInputHitTestResult XRTransientInputHitTestSource XRView " +
      "XRViewerPose XRViewport XRVisibilityMaskChangeEvent XRWebGLBinding XRWebGLDepthInformation " +
      "XRWebGLLayer XRWebGLSubImage").split(/\s+/);
    for (const n of IFACES) { if (n && typeof G[n] === "undefined") { const c = function () {}; try { Object.defineProperty(c, "name", { value: n, configurable: true }); } catch (e) {} G[n] = c; mark(c, n); } }
    const ON = ("onabort onafterprint onanimationcancel onanimationend onanimationiteration onanimationstart " +
      "onappinstalled onauxclick onbeforeinput onbeforeinstallprompt onbeforematch onbeforeprint " +
      "onbeforetoggle onbeforexrselect onblur oncancel oncanplay oncanplaythrough onchange onclick onclose " +
      "oncommand oncontentvisibilityautostatechange oncontextlost oncontextmenu oncontextrestored " +
      "oncuechange ondblclick ondevicemotion ondeviceorientation ondeviceorientationabsolute ondrag " +
      "ondragend ondragenter ondragleave ondragover ondragstart ondrop ondurationchange onemptied onended " +
      "onfocus onformdata ongamepadconnected ongamepaddisconnected ongotpointercapture oninput oninvalid " +
      "onkeydown onkeypress onkeyup onlanguagechange onloadeddata onloadedmetadata onloadstart " +
      "onlostpointercapture onmousedown onmouseenter onmouseleave onmousemove onmouseout onmouseover " +
      "onmouseup onmousewheel onpagehide onpagereveal onpageshow onpageswap onpause onplay onplaying " +
      "onpointercancel onpointerdown onpointerenter onpointerleave onpointermove onpointerout onpointerover " +
      "onpointerrawupdate onpointerup onprogress onratechange onrejectionhandled onreset onresize onscroll " +
      "onscrollend onscrollsnapchange onscrollsnapchanging onsearch onsecuritypolicyviolation onseeked " +
      "onseeking onselect onselectionchange onselectstart onslotchange onstalled onstorage onsubmit " +
      "onsuspend ontimeupdate ontoggle ontransitioncancel ontransitionend ontransitionrun ontransitionstart " +
      "onunhandledrejection onvolumechange onwaiting onwebkitanimationend onwebkitanimationiteration " +
      "onwebkitanimationstart onwebkittransitionend onwheel").split(/\s+/);
    for (const n of ON) { if (n && !(n in G)) { try { Object.defineProperty(G, n, { value: null, writable: true, enumerable: true, configurable: true }); } catch (e) {} } }
    const bar = () => ({ visible: true });
    const misc = {
      closed: false, length: 0, name: "", opener: null, status: "", crossOriginIsolated: ops.op_shared_memory_allowed(),
      isSecureContext: ops.op_is_secure_context(), offscreenBuffering: true, credentialless: false,
      origin: (G.location && G.location.origin) || "https://www.google.com", clientInformation: G.navigator,
      locationbar: bar(), menubar: bar(), personalbar: bar(), scrollbars: bar(), statusbar: bar(), toolbar: bar(),
      // These real Web APIs are FEATURE-DETECTED by page code (`if (window.X)`) which then calls
      // their methods — a bare {} is truthy but methodless, so e.g. `navigation.entries()` throws
      // (before, an undefined `navigation` was skipped). Give each its commonly-called methods.
      speechSynthesis: { getVoices: () => [], speak() {}, cancel() {}, pause() {}, resume() {}, pending: false, speaking: false, paused: false, addEventListener() {}, removeEventListener() {} },
      viewport: {}, launchQueue: { setConsumer() {} },
      external: {}, fence: null, crashReport: {}, documentPictureInPicture: {}, event: undefined,
      styleMedia: { type: "screen", matchMedium: nativize(() => false, "matchMedium") }, screenLeft: 0, screenTop: 0,
      webkitURL: G.URL, webkitMediaStream: G.MediaStream, webkitRTCPeerConnection: G.RTCPeerConnection,
    };
    for (const k in misc) { if (!(k in G)) { try { G[k] = misc[k]; } catch (e) {} } }
    // The realm's actual agent cluster keying, from the response that created it.
    const originAgentCluster = __documentFunction(function(){
      if(!ops.op_surf_is_window(this))throw new TypeError("Illegal invocation");
      return ops.op_origin_agent_cluster(this);
    }, "get originAgentCluster", 0);
    Object.defineProperty(G,"originAgentCluster",{__proto__:null,get:originAgentCluster,configurable:true,enumerable:true});
    if (!ops.op_native_window_proxy()) {
      const closed = __documentFunction(function(){
        if(!ops.op_surf_is_window(this))throw new TypeError("Illegal invocation");
        return !ops.op_window_active(this);
      }, "get closed", 0);
      Object.defineProperty(G,"closed",{__proto__:null,get:closed,configurable:true,enumerable:true});
    }
    const METHODS = ("alert blur captureEvents close confirm createImageBitmap fetchLater find focus " +
      "getScreenDetails moveBy moveTo open print prompt queryLocalFonts releaseEvents reportError requestResize " +
      "resizeBy resizeTo showDirectoryPicker showOpenFilePicker showSaveFilePicker stop webkitCancelAnimationFrame " +
      "webkitRequestAnimationFrame webkitRequestFileSystem webkitResolveLocalFileSystemURL " +
      "webkitSpeechGrammar webkitSpeechGrammarList webkitSpeechRecognition " +
      "webkitSpeechRecognitionError webkitSpeechRecognitionEvent").split(/\s+/);
    for (const n of METHODS) { if (typeof G[n] !== "function") { try { G[n] = nativize(() => undefined, n); } catch (e) {} } }
  });

  guard(() => {
    for (const name of ["Navigator","Performance","Permissions","Storage","Request","Response","Headers","URL","URLSearchParams","DOMException","MessageEvent","StorageEvent","Event","CustomEvent","SubmitEvent","UIEvent","MouseEvent","KeyboardEvent","InputEvent","FocusEvent","PointerEvent","WheelEvent"]) {
      const ctor=G[name];if(typeof ctor!=="function")continue;
      Object.defineProperty(G,name,{value:ctor,writable:true,configurable:true,enumerable:false});
      const descriptor=Object.getOwnPropertyDescriptor(ctor,"prototype");
      if(descriptor && descriptor.writable)Object.defineProperty(ctor,"prototype",{writable:false});
    }
    Object.setPrototypeOf(G.Performance,G.EventTarget);
    Object.setPrototypeOf(G.DOMException,Function.prototype);
    tag(G.Request.prototype,"Request");tag(G.Response.prototype,"Response");
  });

  if (!canonicalSubmitEvent) {
  const submitEventRecords = __interfaceMap("SubmitEvent");
  G.SubmitEvent = class SubmitEvent extends G.Event {
    constructor(type, init = {}) {
      if (!arguments.length) throw new TypeError("A type is required");
      super(type, init);
      const submitter = (init || {}).submitter || null;
      if (submitter !== null && !(submitter instanceof G.HTMLElement)) throw new TypeError("submitter must be an HTMLElement");
      submitEventRecords.set(this, submitter);
    }
    get submitter() {
      if (!submitEventRecords.has(this)) throw new TypeError("Illegal invocation");
      return submitEventRecords.get(this);
    }
  };
  Object.defineProperty(G.SubmitEvent.prototype, "submitter", {...Object.getOwnPropertyDescriptor(G.SubmitEvent.prototype, "submitter"), enumerable: true});
  Object.defineProperty(G.SubmitEvent.prototype, Symbol.toStringTag, {value: "SubmitEvent", configurable: true});

  }

  // Bind the implemented JS interfaces through genuine native callbacks. The
  // class bridge uses Reflect.construct captured by the embedder, preserving
  // private state, subclass new.target and the original exception behavior.
  if (typeof factory === "function") {
    const replacements = new Map();
    const constructors = ["Date", "DOMParser", "Navigator", "NavigatorUAData", "Performance", "Permissions", "PermissionsPolicy", "PermissionStatus", "Storage", "Headers",
      "Request", "Response", "URL", "URLSearchParams", "DOMException", "MessageEvent", "ErrorEvent",
      "Event", "SecurityPolicyViolationEvent", "CustomEvent", "SubmitEvent", "FormDataEvent", "UIEvent", "MouseEvent", "KeyboardEvent", "InputEvent", "FocusEvent", "PointerEvent", "WheelEvent", "MessageChannel", "MessagePort", "BroadcastChannel",
      "Blob", "File", "FormData", "XMLHttpRequest", "AbortController", "AbortSignal",
      "TextEncoder", "TextDecoder", "Screen", "Window", "Crypto", "SubtleCrypto",
      "IntersectionObserver", "ResizeObserver", "MutationObserver", "PerformanceObserver",
      "PerformanceEntry", "PerformanceMark", "PerformanceMeasure", "PerformanceNavigationTiming", "EventCounts", "DOMPointReadOnly", "DOMPoint", "DOMMatrixReadOnly", "DOMMatrix", "DOMQuad",
      "Worker"];
    const bindProperties = (object, skip = []) => {
      if (!object) return;
      for (const key of Reflect.ownKeys(object)) {
        if (skip.includes(key)) continue;
        const descriptor = Object.getOwnPropertyDescriptor(object, key);
        if (!descriptor || !descriptor.configurable) continue;
        if (typeof descriptor.value === "function") descriptor.value = nativize(descriptor.value, typeof key === "string" ? key : descriptor.value.name);
        if (typeof descriptor.get === "function") descriptor.get = nativize(descriptor.get, "get " + String(key), 0);
        if (typeof descriptor.set === "function") descriptor.set = nativize(descriptor.set, "set " + String(key), 1);
        Object.defineProperty(object, key, descriptor);
      }
    };
    for (const name of constructors) {
      const original = G[name];
      if (typeof original !== "function" || !original.prototype) continue;
      bindProperties(original.prototype, ["constructor"]);
      bindProperties(original, ["prototype", "name", "length", "arguments", "caller"]);
      if (orig.call(original).includes("[native code]")) continue;
      // A call without `new` throws Blink's message (the factory's default, turbo-surf#86).
      const wrapper = factory(original, name, original.length, true, true, name !== "Date");
      Object.defineProperty(wrapper, "prototype", {value: original.prototype, writable: false});
      for (const key of Reflect.ownKeys(original)) {
        if (["prototype", "name", "length", "arguments", "caller"].includes(key)) continue;
        Object.defineProperty(wrapper, key, Object.getOwnPropertyDescriptor(original, key));
      }
      Object.defineProperty(original.prototype, "constructor", {value: wrapper, writable: true, configurable: true});
      Object.defineProperty(G, name, {value: wrapper, writable: true, enumerable: false, configurable: true});
      replacements.set(original, wrapper);
    }
    for (const [original, wrapper] of replacements) {
      const parent = Object.getPrototypeOf(original);
      Object.setPrototypeOf(wrapper, replacements.get(parent) || parent);
    }
    for (const key of Object.getOwnPropertyNames(G)) {
      const descriptor = Object.getOwnPropertyDescriptor(G, key);
      if (!descriptor || !descriptor.configurable || typeof descriptor.value !== "function") continue;
      const fn = descriptor.value;
      if (replacements.has(fn)) descriptor.value = replacements.get(fn);
      else if (!Object.hasOwn(fn, "prototype")) descriptor.value = nativize(fn, key);
      else if (native.has(fn) && orig.call(fn).includes("[native code]") === false && !["Date"].includes(key)) descriptor.value = nativize(fn, key);
      Object.defineProperty(G, key, descriptor);
    }
    for (const name of ["UIEvent", "StorageEvent", "SubmitEvent", "FormDataEvent"]) {
      if (typeof G[name] === "function") Object.setPrototypeOf(G[name], G.Event);
    }
    for (const object of [G.HTMLElement?.prototype, G.HTMLScriptElement?.prototype, G.Navigator?.prototype, G.Performance?.prototype,
      G.Permissions?.prototype, G.HTMLCanvasElement?.prototype, G.CSS, G.console,
      nav?.clipboard, G.trustedTypes, G.crypto, G.crypto?.subtle]) bindProperties(object, ["constructor"]);
  }

})();
"##,
    include_str!("font_loading.js"),
    include_str!("observers.js"),
    include_str!("interface_shapes.js"),
    include_str!("canvas_media_stubs.js"),
    include_str!("user_activation.js"),
    include_str!("host_keyboard_modifiers.js"),
    include_str!("human_input_plans.js"),
    include_str!("host_human_input.js"),
    include_str!("host_input.js"),
    include_str!("window_named_properties.js"),
    r##"
__hostErrorEvent=globalThis.ErrorEvent;
})"##
);

/// Initialize the V8 platform ONCE, on a dedicated thread that lives for the whole
/// process. Since V8 11.6 every `JsRuntime` must share the thread that first initialized
/// the platform; deno_core does this lazily on whichever thread creates the FIRST runtime
/// (jsruntime.rs: "all runtimes must have a common parent thread that initialized the V8
/// platform"). This engine creates isolates on many threads — the `evaluate` pool,
/// `render`'s per-call thread, the pooled render worker, each live session's thread — and
/// `render` SPAWNS-then-JOINS its thread, so if that transient thread parents the platform
/// and then exits, a runtime later created on another thread faults (SIGBUS on Linux;
/// macOS tolerates it).
///
/// The parent must be both STABLE (outlives every runtime) and NOT the napi addon's Node
/// main thread (which already runs Node's own V8 — initializing deno_core's V8 platform
/// there interferes). So spawn a dedicated "v8-platform" keeper thread that calls
/// `init_platform` and then parks forever; the platform is parented on a thread that
/// never dies and never touches Node's V8. Blocks until init is done so the first runtime
/// can't race ahead of it.
pub fn ensure_platform() {
    use std::sync::mpsc::channel;
    use std::sync::OnceLock;
    static KEEPER: OnceLock<()> = OnceLock::new();
    KEEPER.get_or_init(|| {
        pin_timezone();
        let (ready_tx, ready_rx) = channel::<()>();
        std::thread::Builder::new()
            .name("v8-platform".into())
            .spawn(move || {
                JsRuntime::init_platform(None);
                let _ = ready_tx.send(());
                // Park forever: the platform's parent thread must outlive every runtime.
                loop {
                    std::thread::park();
                }
            })
            .expect("spawn v8 platform keeper");
        let _ = ready_rx.recv(); // platform initialized before any runtime is built
    });
}

// Pin a coherent timezone for the synthetic browser — OPT-IN via `TURBO_SURF_TZ`. An isolate that
// reports the host machine's zone (leaked via `Intl.DateTimeFormat().resolvedOptions().timeZone` +
// `Date.getTimezoneOffset`, incoherent with the en-US identity) is a fingerprint tell, but ICU
// reads the timezone from the `TZ` env, and mutating a process-global env var is a data race with
// other threads + would silently change the HOST process's timezone when this crate is embedded in
// the napi addon / PyO3 wheel. So we set `TZ` ONLY when the operator explicitly opts in with
// `TURBO_SURF_TZ` (e.g. `America/New_York`), once, before the platform initializes; we never touch
// it by default. The per-isolate `date_time_configuration_change_notification(Redetect)` (see
// make_runtime) then re-reads it. Without the opt-in, the isolate uses the host zone.
fn pin_timezone() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Ok(tz) = std::env::var("TURBO_SURF_TZ") {
            if !tz.is_empty() {
                std::env::set_var("TZ", tz);
            }
        }
    });
}

// Deno supplies its template argument, but the producer constructor owns the
// native Window layout and access checks required by canonical auxiliary roots.
fn auxiliary_root_template<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
    _template: v8::Local<'s, v8::ObjectTemplate>,
) -> v8::Local<'s, v8::ObjectTemplate> {
    turbo_dom_browser_env::host_internals::auxiliary_window_template(scope)
}

fn make_runtime(base: &str, cookies: &str, ua: &str) -> OwnedRuntime {
    make_runtime_with_hints(base, cookies, ua, ClientHints::default())
}

fn make_runtime_with_hints(
    base: &str,
    cookies: &str,
    ua: &str,
    client_hints: ClientHints,
) -> OwnedRuntime {
    make_runtime_with_storage(base, cookies, ua, client_hints, BrowserStorage::default())
}
fn make_runtime_with_storage(
    base: &str,
    cookies: &str,
    ua: &str,
    client_hints: ClientHints,
    storage: BrowserStorage,
) -> OwnedRuntime {
    make_runtime_with_storage_and_options(
        base,
        cookies,
        ua,
        client_hints,
        storage,
        PageSessionOptions::default(),
    )
}

fn make_runtime_with_storage_and_options(
    base: &str,
    cookies: &str,
    ua: &str,
    client_hints: ClientHints,
    storage: BrowserStorage,
    options: PageSessionOptions,
) -> OwnedRuntime {
    #[cfg(turbo_surf_native_proxy)]
    assert_eq!(v8::V8::get_version(), env!("TURBO_SURF_EXPECTED_NATIVE_V8"), "the exact-engine runtime requires its verified native SDK; use the matching engine build helper");
    pin_timezone();
    let client_hints = storage.client_hints(client_hints);
    // Build the shared cookie jar first so it backs BOTH page `fetch` (op_state) and the
    // ES-module loader (`<script type=module>` import graphs) — same session, one jar.
    let jar: Jar = Rc::new(RefCell::new(if cookies.is_empty() {
        CookieJar::new()
    } else {
        CookieJar::from_storage_state(cookies)
    }));
    let inline_sources = InlineModules::default();
    let module_credentials = ModuleCredentials::default();
    let blob_store = blob_urls::Store::default();
    let module_origins = Rc::new(ModuleOrigins::new(
        turbo_surf_core::request_context::origin(base).is_none(),
        turbo_surf_core::request_context::origin(base).is_none(),
    ));
    let csp = CspHandle::new(base, &[], "");
    let module_network = ModuleNetworkLog(Rc::new(RefCell::new(NetworkLog::default())));
    let module_stages = ModuleStages::default();
    let mut rt = JsRuntime::new(RuntimeOptions {
        inspector: std::env::var_os("TURBO_SURF_JS_TRACE").is_some(),
        extensions: {
            let extension = turbo_dom::init();
            let extension = {
                let mut extension = extension;
                extension.global_template_middleware = Some(auxiliary_root_template);
                extension
            };
            let mut extensions = crate::crypto_backend::extensions();
            extensions.push(crate::crypto_clone::extension());
            extensions.push(crate::message_ports::extension());
            extensions.push(crate::audio_backend::extension());
            extensions.push(crate::geometry_backend::extension());
            extensions.push(crate::remote_handles::extension());
            extensions.push(extension);
            extensions
        },
        // Registered native Pages own their maps; no guest context falls back to E.
        validate_import_attributes_cb: Some(Box::new(|scope, _attributes, _context| {
            let current = scope.get_current_context();
            if current.get_slot::<FrameRetired>().is_some()
                || current
                    .get_slot::<FrameSandbox>()
                    .is_some_and(|policy| policy.scripts_blocked)
                || ((current.get_slot::<FrameContextMarker>().is_some()
                    || current
                        .get_slot::<private_infrastructure::GuestDocument>()
                        .is_some())
                    && !cfg!(turbo_surf_native_proxy)
                    && current.get_slot::<NativePageModuleContext>().is_none())
            {
                let message = v8::String::new(
                    scope,
                    "ES module imports in child frames are not supported by the native runtime",
                )
                .unwrap();
                let error = v8::Exception::type_error(scope, message);
                scope.throw_exception(error);
            }
        })),
        module_loader: Some(Rc::new(NetModuleLoader {
            network: module_network.clone(),
            max_resource_bytes: options.max_resource_bytes,
            base: base.to_string(),
            source: base.to_string(),
            top_level_source: base.to_string(),
            origins: module_origins.clone(),
            jar: jar.clone(),
            ua: ua.to_string(),
            client_hints: client_hints.clone(),
            http_cache: storage.http_cache(),
            storage_effects: storage.partition_response_effects(
                csp.partition.as_ref().map_or(0, |partition| partition.id),
            ),
            emulation: storage.4.clone(),
            inline_sources: inline_sources.clone(),
            credentials: module_credentials.clone(),
            csp: csp.clone(),
            worker_blob_key: None,
            blob_store: blob_store.clone(),
            module_stages: Some(module_stages.clone()),
        })),
        ..Default::default()
    });
    // Force ICU to re-detect the timezone from the (now-pinned) TZ env for THIS isolate, so
    // Date/Intl report the coherent zone rather than a cached host default.
    rt.v8_isolate()
        .date_time_configuration_change_notification(v8::TimeZoneDetection::Redetect);
    rt.v8_isolate()
        .set_failed_access_check_callback(window_proxy::failed_access);
    // Install the JS wasm-streaming handler before we delete `Deno` from the
    // global. deno_core panics the process if a page triggers
    // `WebAssembly.*Streaming` without a handler registered. See turbo-surf#247.
    rt.execute_script(
        "turbo-surf:wasm-streaming",
        include_str!("wasm_streaming.js"),
    )
    .expect("wasm streaming bootstrap must install before page scripts run");
    {
        deno_core::scope!(scope, &mut rt);
        let context = scope.get_current_context();
        context.set_slot(Rc::new(module_credentials));
        context.set_slot(module_origins);
        context.set_slot(Rc::new(csp.clone()));
        let global = context.global(scope);
        let name = v8::String::new(scope, "Deno").unwrap();
        let deno = global
            .get(scope, name.into())
            .and_then(|value| value.to_object(scope))
            .expect("Deno core initialization must provide its private bootstrap object");
        let name = v8::String::new(scope, "core").unwrap();
        let core = deno
            .get(scope, name.into())
            .and_then(|value| value.to_object(scope))
            .expect("Deno core initialization must provide its private op table");
        context.set_slot(Rc::new(RuntimeCore(
            crate::context_ownership::object(scope, core)
                .expect("new runtime owns its private core before guest execution"),
        )));
        for name in ["Deno", "__bootstrap"] {
            let key = v8::String::new(scope, name).unwrap();
            global.delete(scope, key.into());
        }
    }
    let state = rt.op_state();
    let mut state = state.borrow_mut();
    state.put(ResourceBudget(options.max_resource_bytes));
    let network = module_network.0.borrow().clone();
    state.put(module_network);
    state.put(network.own_world());
    state.put(network);
    state.put(driver_sync::Revision::default());
    state.put(blob_store);
    state.put(form_submission::Queue::default());
    state.put(crate::animation_policy::Selected(
        options
            .animation_policy
            .unwrap_or(storage.animation_policy()),
    ));
    state.put(storage);
    state.put(ResponseHeaders::default());
    state.put(crate::DocumentResponseMetadata::default());
    state.put(CspContexts(std::collections::HashMap::from([(
        csp.id, csp,
    )])));
    state.put(inline_sources);
    state.put(module_stages);
    state.put(ClassicScripts::default());
    state.put(FrameContexts::default());
    state.put(auxiliary_pages::Pages::default());
    state.put(input_documents::InitialCursor(options.initial_cursor));
    state.put(GestureDefaults(options.gesture_defaults.clone()));
    state.put(auxiliary_navigation::State::default());
    state.put(crate::document_facts::AgentClusters::default());
    state.put(crate::live_layout_backend::InitialViewport(
        options.viewport,
    ));
    state.put(TimerClock {
        mode: options.window_timer_mode,
        ..TimerClock::default()
    });
    state.put::<Base>(Base(base.to_string()));
    let root_cookie_target = Rc::downgrade(&jar);
    state.put(ReportCookieTargets(std::collections::HashMap::from([(
        0,
        root_cookie_target,
    )])));
    state.put::<Jar>(jar);
    state.put::<Ua>(Ua(ua.to_string()));
    state.put::<ClientHints>(client_hints);
    drop(state);
    {
        deno_core::scope!(scope, &mut rt);
        crate::storage_gc::install(scope);
    }
    let key = ActivationKey::new(rt.v8_isolate());
    OwnedRuntime(rt, false, key)
}

/// Graft the native DOM binding onto the runtime's context (parsing `html` into the
/// tree), then layer the non-DOM env globals over the ops. After this the page
/// script runs against a real `document`.
/// Refresh the per-context CSP / permissions-policy / sandbox / shared-memory
/// state from the current response's headers. Split from [`install_dom`] so
/// that function stays under the complexity gate.
fn install_dom_csp_handle<'a, 'b>(
    scope: &mut v8::PinScope<'a, 'b>,
    context: v8::Local<'a, v8::Context>,
    base: &str,
    html: &str,
) {
    let Some(csp) = context.get_slot::<CspHandle>() else {
        return;
    };
    let headers = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<ResponseHeaders>()
        .0
        .clone();
    let response_metadata = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<crate::DocumentResponseMetadata>()
        .clone();
    csp.response_metadata.replace(response_metadata);
    csp.dictionaries
        .replace(compression_dictionary::Discovery::new(base, &headers));
    *csp.policy.borrow_mut() = crate::csp::DocumentPolicy::new(base, &headers, html);
    context.remove_slot::<FrameSandbox>();
    install_csp_sandbox_flags(scope, context, &csp);
    user_activation::reject_opaque_seed(scope, context);
    if let Some(origins) = context.get_slot::<ModuleOrigins>() {
        origins.opaque.set(window_is_opaque(scope, context));
        origins
            .cookie_site_opaque
            .set(frame_cookie_site_is_opaque(scope, context));
    }
    let origin = window_origin(scope, context);
    csp.policy.borrow_mut().permissions_policy =
        crate::permissions_policy::PermissionsPolicy::from_headers(&origin, &headers);
    let allowed = cross_origin_isolated_allowed(&csp, headers.as_slice(), base, &origin);
    context.set_slot(Rc::new(SharedMemoryCapability {
        allowed,
        group: csp.id,
        origin,
    }));
}

/// Apply the document's sandbox CSP header: install a [`FrameSandbox`] slot
/// reflecting the opaque / origin-restricted state, and default the context's
/// security token when the policy demands an opaque origin.
fn install_csp_sandbox_flags<'a, 'b>(
    scope: &mut v8::PinScope<'a, 'b>,
    context: v8::Local<'a, v8::Context>,
    csp: &CspHandle,
) {
    if csp.policy.borrow().header.sandbox_restrictions().is_none() {
        return;
    }
    let mut flags = FrameSandbox {
        opaque: !context.get_security_token(scope).is_string(),
        ..Default::default()
    };
    flags.apply_csp(&csp.policy.borrow().header);
    if flags.origin_restricted {
        context.use_default_security_token();
    }
    context.set_slot(Rc::new(flags));
}

/// True when this document may use SharedArrayBuffer (cross-origin isolated):
/// trustworthy url, isolated opener, non-UnsafeNone embedder policy, and the
/// permissions-policy grants `cross-origin-isolated` to `self`.
fn cross_origin_isolated_allowed(
    csp: &CspHandle,
    headers: &[(String, String)],
    base: &str,
    origin: &str,
) -> bool {
    let policy = csp.policy.borrow();
    trustworthy_url(base)
        && crate::resource_policy::isolated_opener(headers)
        && policy.embedder_policy != crate::resource_policy::EmbedderPolicy::UnsafeNone
        && policy
            .permissions_policy
            .allows_self("cross-origin-isolated", origin)
}

fn install_dom(rt: &mut JsRuntime, html: &str, base: &str) -> Result<(), String> {
    {
        let state = rt.op_state();
        let mut state = state.borrow_mut();
        let frames = state.borrow_mut::<FrameContexts>();
        let init_script = std::mem::take(&mut frames.init_script);
        let engine_init_script = std::mem::take(&mut frames.engine_init_script);
        *frames = FrameContexts {
            init_script,
            engine_init_script,
            ..Default::default()
        };
        // A new top-level document starts a new browsing context group.
        state.put(crate::document_facts::AgentClusters::default());
        let queue = state.borrow_mut::<ClassicScripts>();
        queue.html = html.to_string();
        queue.used_inline_offsets.clear();
        queue.jobs.clear();
    }
    install_dom_document(rt, html, base)?;
    let actual_origin = {
        let selected = private_infrastructure::context(rt)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        window_origin(scope, context)
    };
    private_infrastructure::set_origin(rt, &actual_origin)?;
    install_dom_environment(rt, base)?;
    finish_dom_window(rt, base)?;
    Ok(())
}

fn install_dom_document(rt: &mut JsRuntime, html: &str, base: &str) -> Result<(), String> {
    let context = private_infrastructure::context(rt)?;
    {
        let scope = v8::HandleScope::new(rt.v8_isolate());
        let scope = std::pin::pin!(scope);
        let mut scope = scope.init();
        let context = v8::Local::new(&scope, context);
        let mut scope = v8::ContextScope::new(&mut scope, context);
        set_origin_token(&mut scope, context, base);
        install_dom_csp_handle(&mut scope, context, base, html);
        window_proxy::seed_location(&mut scope, base);
        let source_positions = context.get_slot::<CspHandle>().is_some_and(|handle| {
            let policy = handle.policy.borrow();
            policy.initial_base.has_policy() || policy.report_only.has_policy()
        });
        // Chrome's interface key order is applied once Surf's own interfaces exist too.
        crate::browser_env::defer_key_order(&mut scope);
        auxiliary_host::install_root_document_html(&mut scope, html, source_positions);
        install_css_authorization(&mut scope).map_err(|error| error.to_string())?;
        // Before the environment bootstrap, which already creates the parsed iframes.
        let headers = JsRuntime::op_state_from(&scope)
            .borrow()
            .borrow::<ResponseHeaders>()
            .0
            .clone();
        let facts = DocumentFacts::response(&mut scope, context, base, &headers);
        install_document_facts(&mut scope, facts);
        auxiliary_navigation::install_opener_policy(context, &headers, base);
        auxiliary_host::install_root(&mut scope, base)?;
        window_proxy::install_location(&mut scope, base);
        private_infrastructure::configure_guest(&mut scope, context, base)?;
    }
    Ok(())
}

fn install_dom_environment(rt: &mut JsRuntime, base: &str) -> Result<(), String> {
    {
        let guest = private_infrastructure::context(rt)?;
        deno_core::scope!(scope, rt);
        let guest = v8::Local::new(scope, guest);
        if guest
            .get_slot::<private_infrastructure::GuestDocument>()
            .is_some()
        {
            if let Some(csp) = guest.get_slot::<CspHandle>() {
                if let Some(images) = JsRuntime::op_state_from(scope)
                    .borrow_mut()
                    .try_borrow_mut::<initial_document_images::PromotionImages>()
                {
                    images.bind(csp.id, base);
                }
            }
        }
    }
    {
        let selected = private_infrastructure::context(rt)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        let core = context
            .get_slot::<RuntimeCore>()
            .ok_or("Native crypto core unavailable")?;
        let core = crate::context_ownership::local(scope, &core.0);
        crate::crypto_backend::capture_shared(scope, core)?;
        install_environment(scope, core.into())?;
        crate::crypto_backend::install(scope, core, trustworthy_url(base))?;
        crate::audio_backend::install(scope, core)?;
        crate::geometry_backend::install(scope, core)?;
        native_history::activate(scope, context)?;
        native_history::materialize(scope, context)?;
    }
    Ok(())
}

fn finish_dom_window(rt: &mut JsRuntime, base: &str) -> Result<(), String> {
    {
        let context = private_infrastructure::context(rt)?;
        let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
        let mut scope = scope.init();
        let context = v8::Local::new(&scope, context);
        let scope = &mut v8::ContextScope::new(&mut scope, context);
        window_proxy::capture_exception(scope);
    }
    {
        let selected = private_infrastructure::context(rt)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        crate::browser_env::finish_key_order(scope);
        auxiliary_host::install_root(scope, base)?;
        input_documents::initialize_root_cursor(scope)?;
        let context = scope.get_current_context();
        if turbo_dom_browser_env::host_internals::auxiliary_context_identity(context).is_some() {
            turbo_dom_browser_env::host_internals::run_auxiliary_init_scripts(scope, context);
        }
    }
    Ok(())
}

/// An argument for [`namespace_call`].
enum HostArg {
    Number(f64),
    Bool(bool),
    Null,
    Value(v8::Global<v8::Value>),
}

/// Calls a function of the main realm's bootstrap namespace natively (turbo-surf#87).
/// Host turns never compile namespace-reading source: any method called on a looked-up
/// result is page-replaceable, while [`call_frame_helper`] resolves the function natively.
fn namespace_call(
    rt: &mut JsRuntime,
    name: &str,
    args: &[HostArg],
) -> Result<v8::Global<v8::Value>, String> {
    let context = private_infrastructure::context(rt)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let values: Vec<v8::Local<v8::Value>> = args
        .iter()
        .map(|arg| match arg {
            HostArg::Number(value) => v8::Number::new(scope, *value).into(),
            HostArg::Bool(value) => v8::Boolean::new(scope, *value).into(),
            HostArg::Null => v8::null(scope).into(),
            HostArg::Value(value) => v8::Local::new(scope, value),
        })
        .collect();
    if let Some(value) = async_owner::with_document(scope, context, |scope| {
        call_frame_helper(scope, name, &values)
    })? {
        return Ok(v8::Global::new(scope, value));
    }
    if scope.is_execution_terminating() {
        return Err(format!("Namespace function {name} execution terminated"));
    }
    if let Some(error) = scope.exception() {
        return Err(error.to_rust_string_lossy(scope));
    }
    Err(format!("Namespace function {name} failed"))
}

/// Runs an embedder (driver) script in the main realm as a function body whose `__tsNs`
/// parameter is the engine namespace (turbo-dom#222); returns the body's `return` value.
pub(crate) fn execute_engine_script(
    rt: &mut JsRuntime,
    source: &str,
) -> Result<v8::Global<v8::Value>, String> {
    let context = private_infrastructure::context(rt)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    if let Some(value) = async_owner::with_document(scope, context, |scope| {
        crate::browser_env::run_engine_script(scope, source)
    })? {
        return Ok(v8::Global::new(scope, value));
    }
    Err(scope
        .exception()
        .map(|error| error.to_rust_string_lossy(scope))
        .unwrap_or_else(|| "Engine script failed".into()))
}

/// Reads a data property of the main realm's bootstrap namespace natively
/// (turbo-surf#87); `undefined` when the namespace is unavailable.
fn namespace_value(rt: &mut JsRuntime, name: &str) -> Result<v8::Global<v8::Value>, String> {
    let context = private_infrastructure::context(rt)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let value = frame_namespace(scope).and_then(|namespace| {
        let key = v8::String::new(scope, name)?;
        namespace.get(scope, key.into())
    });
    let value = value.unwrap_or_else(|| v8::undefined(scope).into());
    Ok(v8::Global::new(scope, value))
}

fn read_string(rt: &mut JsRuntime, global: v8::Global<v8::Value>) -> Result<String, String> {
    let context = private_infrastructure::context(rt)?;
    let scope = v8::HandleScope::new(rt.v8_isolate());
    let scope = std::pin::pin!(scope);
    let mut scope = scope.init();
    let context = v8::Local::new(&scope, context);
    let scope = v8::ContextScope::new(&mut scope, context);
    let local = v8::Local::new(&scope, global);
    Ok(local.to_rust_string_lossy(&scope))
}

fn read_json(rt: &mut JsRuntime, global: v8::Global<v8::Value>) -> Result<String, String> {
    let context = private_infrastructure::context(rt)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope,scope);
    let local = v8::Local::new(scope, global);
    // Use the engine serializer rather than a page-replaceable JSON method.
    if let Some(value) = v8::json::stringify(scope, local) {
        let json = value.to_rust_string_lossy(scope);
        if json != "undefined" {
            return Ok(json);
        }
    }
    if !scope.is_execution_terminating() {
        if let Some(error) = scope.exception() {
            return Err(error.to_rust_string_lossy(scope));
        }
    }
    Err("Expression result is not JSON serializable".into())
}

thread_local! {
    /// A document's repeated evaluations retain its runtime and native DOM. Changing
    /// the supplied HTML discards the isolate, including global lexical bindings and
    /// mutated intrinsics that cannot be removed by deleting global-object properties.
    static EVAL_RT: RefCell<Option<(OwnedRuntime, String)>> = const { RefCell::new(None) };
}

fn sync_task_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        // deno_core captures this handle for delayed V8 foreground tasks (GC,
        // compilation). It must remain driven between synchronous calls and
        // outlive the thread-local isolate, independently of a caller's runtime.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("v8-sync-tasks")
            .enable_all()
            .build()
            .expect("create V8 synchronous task runtime")
    })
}

/// Evaluate `script` against `html`'s DOM, returning its result as a string
/// (Playwright `page.evaluate`-ish; synchronous, no event loop). Reuses a
/// thread-persistent isolate AND the installed DOM across calls on the SAME page
/// (see [`EVAL_RT`]): the page is parsed + installed once, then repeated
/// `page.evaluate`s on it just run script (~0.5 ms) instead of re-parsing the
/// document (~5 ms). Changed HTML receives a fresh isolate, DOM, lexical environment
/// and intrinsics. Same-HTML evaluates share the page's globals/DOM, which matches
/// Playwright's page-scoped `evaluate` semantics.
pub fn run_with_dom(html: &str, script: &str) -> Result<String, String> {
    run_with_dom_in(html, script, false)
}

/// [`run_with_dom`] for an embedder script that needs the engine namespace: `script` is a
/// function body whose `__tsNs` parameter is the namespace; its `return` value is read.
pub fn run_engine_with_dom(html: &str, script: &str) -> Result<String, String> {
    run_with_dom_in(html, script, true)
}

fn run_with_dom_in(html: &str, script: &str, engine: bool) -> Result<String, String> {
    let _task_context = sync_task_runtime().enter();
    EVAL_RT.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.as_ref().is_none_or(|(_, installed)| installed != html) {
            if let Some((previous, _)) = slot.take() {
                drop(previous);
            }
            let mut rt = make_runtime("about:blank", "", "");
            {
                let _activation = rt.activation_key().enter();
                if let Err(error) = install_dom(&mut rt, html, "about:blank") {
                    crate::browser_env::reset_isolate(rt.v8_isolate());
                    crate::browser_env::clear_interface_records(rt.v8_isolate());
                    return Err(error);
                }
            }
            rt.park();
            *slot = Some((rt, html.to_string()));
        }
        let (rt, _) = slot.as_mut().expect("eval runtime present");
        let _activation = rt.activation_key().enter();
        let global = if engine {
            execute_engine_script(rt, script)?
        } else {
            rt.execute_script(page_script_name("about:blank"), script.to_string())
                .map_err(|e| e.to_string())?
        };
        let result = read_string(rt, global);
        crate::storage_gc::boundary(rt.v8_isolate());
        result
    })
}

/// Run page `script` against `html`, drain virtual timers, and return the hydrated
/// document HTML. The Lane B render contract: JS-gated page in, HTML after the
/// page's own scripts ran out. (Sync; no event loop — see [`render_page`].)
pub fn render_html(html: &str, script: &str) -> Result<String, String> {
    let _task_context = sync_task_runtime().enter();
    let mut rt = make_runtime("about:blank", "", "");
    let _activation = rt.activation_key().enter();
    let out = run_sync(&mut rt, html, script);
    crate::storage_gc::boundary(rt.v8_isolate());
    crate::browser_env::reset_isolate(rt.v8_isolate());
    out
}

fn run_sync(rt: &mut JsRuntime, html: &str, script: &str) -> Result<String, String> {
    install_dom(rt, html, "about:blank")?;
    rt.execute_script(page_script_name("about:blank"), script.to_string())
        .map_err(|e| e.to_string())?;
    run_window_timers(rt, 100000)?;
    Ok(crate::browser_env::document_html())
}

struct ClassicScriptFailure {
    interrupted: bool,
    deadline_cancelled: bool,
    deferred_interruption: bool,
    error: Option<v8::Global<v8::Value>>,
    message: String,
    line: usize,
    column: usize,
}

impl ClassicScriptFailure {
    fn host(message: &str) -> Self {
        Self {
            interrupted: false,
            deadline_cancelled: false,
            deferred_interruption: false,
            error: None,
            message: message.into(),
            line: 0,
            column: 0,
        }
    }
}

fn execute_frame_script(
    rt: &mut JsRuntime,
    context: v8::Global<v8::Context>,
    source_url: &str,
    code: &[u16],
) -> Result<(), ClassicScriptFailure> {
    let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
    let mut scope = scope.init();
    let context = v8::Local::new(&scope, context);
    if context.get_slot::<FrameRetired>().is_some() {
        return Err(ClassicScriptFailure::host(
            "iframe document has been replaced",
        ));
    }
    let mut scope = v8::ContextScope::new(&mut scope, context);
    let guard = match auxiliary_navigation::start_frame_context_deadline(&mut scope, context) {
        Ok(guard) => guard,
        Err(auxiliary_navigation::FrameStartError::Cancelled) => {
            let mut failure =
                ClassicScriptFailure::host("Frame script navigation deadline expired");
            failure.deadline_cancelled = true;
            return Err(failure);
        }
        Err(auxiliary_navigation::FrameStartError::Authority(error)) => {
            return Err(ClassicScriptFailure::host(&error))
        }
    };
    let result = async_owner::with_document(&mut scope, context, |scope| {
        execute_frame_script_active(scope, source_url, code)
    })
    .map_err(|error| ClassicScriptFailure::host(&error))
    .and_then(|result| result);
    let outcome = guard
        .map(|guard| guard.finish(&mut scope))
        .unwrap_or(auxiliary_navigation::FrameExecutionOutcome::Completed);
    if outcome == auxiliary_navigation::FrameExecutionOutcome::Interrupted
        || scope.is_execution_terminating()
        || result
            .as_ref()
            .err()
            .is_some_and(|failure| failure.interrupted)
    {
        auxiliary_navigation::queue_interrupted_frame(&mut scope, context, None);
        let mut failure = ClassicScriptFailure::host("Frame script execution was interrupted");
        failure.interrupted = true;
        failure.deferred_interruption = true;
        return Err(failure);
    }
    if outcome == auxiliary_navigation::FrameExecutionOutcome::Cancelled {
        retire_failed_frame_tree(&mut scope, context);
        let mut failure = ClassicScriptFailure::host("Frame script navigation deadline expired");
        failure.deadline_cancelled = true;
        return Err(failure);
    }
    result
}

fn execute_frame_script_active(
    scope: &mut v8::PinScope,
    source_url: &str,
    code: &[u16],
) -> Result<(), ClassicScriptFailure> {
    let scope = std::pin::pin!(v8::TryCatch::new(scope));
    let scope = &mut scope.init();
    let source = v8::String::new_from_two_byte(scope, code, v8::NewStringType::Normal)
        .ok_or_else(|| ClassicScriptFailure::host("script source allocation failed"))?;
    let resource = v8::String::new(scope, source_url)
        .ok_or_else(|| ClassicScriptFailure::host("script URL allocation failed"))?;
    let origin = v8::ScriptOrigin::new(
        scope,
        resource.into(),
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
    if let Some(script) = v8::Script::compile(scope, source, Some(&origin)) {
        if script.run(scope).is_some() {
            return Ok(());
        }
    }
    if scope.has_terminated() || scope.is_execution_terminating() {
        let mut failure = ClassicScriptFailure::host("script execution was interrupted");
        failure.interrupted = true;
        return Err(failure);
    }
    let Some(error) = scope.exception() else {
        return Err(ClassicScriptFailure::host(
            "script execution was interrupted",
        ));
    };
    let message = scope.message();
    Err(ClassicScriptFailure {
        interrupted: false,
        deadline_cancelled: false,
        deferred_interruption: false,
        error: Some(v8::Global::new(scope, error)),
        message: message
            .map(|message| message.get(scope).to_rust_string_lossy(scope))
            .unwrap_or_else(|| "Uncaught exception".into()),
        line: message
            .and_then(|message| message.get_line_number(scope))
            .unwrap_or(0),
        column: message
            .map(|message| message.get_start_column() + 1)
            .unwrap_or(0),
    })
}

async fn drain_event_loop(rt: &mut JsRuntime) -> Result<(), String> {
    drain_event_loop_until(rt, None).await
}

// Parsing/deferred scripts gate DOMContentLoaded; unrelated image requests do not.
// Returning as soon as their promise settles preserves that distinction while
// leaving other ops alive for the later load/interaction drain.
fn deliver_window_message(rt: &mut JsRuntime, item: WindowMessage) -> Result<(), String> {
    let scope = v8::HandleScope::new(rt.v8_isolate());
    let scope = std::pin::pin!(scope);
    let mut scope = scope.init();
    let target = v8::Local::new(&scope, item.target);
    if target.get_slot::<FrameRetired>().is_some() {
        return Ok(());
    }
    let scope = &mut v8::ContextScope::new(&mut scope, target);
    if !item.target_origin.matches(scope, target) {
        return Ok(());
    }
    let source = v8::Local::new(scope, item.source);
    let source_window = source.global(scope);
    let crate::crypto_clone::MessageClone {
        value: data,
        ports,
        failed,
    } = crate::crypto_clone::deserialize_message(scope, &item.data)
        .map_err(|error| error.to_string())?;
    let port_values = ports
        .into_iter()
        .map(|port| port.into())
        .collect::<Vec<_>>();
    let port_array = v8::Array::new_with_elements(scope, &port_values);
    let origin = v8::String::new(scope, &item.origin).unwrap();
    let failed = v8::Boolean::new(scope, failed);
    let activation = v8::Integer::new(scope, item.activation);
    let due = v8::Number::new(scope, item.due);
    let sequence = v8::Number::new(scope, item.sequence);
    call_frame_helper(
        scope,
        "deliverWindowMessage",
        &[
            data,
            source_window.into(),
            origin.into(),
            port_array.into(),
            failed.into(),
            activation.into(),
            due.into(),
            sequence.into(),
        ],
    )
    .ok_or("message dispatch failed")?;
    Ok(())
}

async fn drain_event_loop_until(rt: &mut JsRuntime, condition: Option<&str>) -> Result<(), String> {
    drain_event_loop_until_completion(rt, condition, None).await
}

fn promise_settled(rt: &mut JsRuntime, value: &v8::Global<v8::Value>) -> bool {
    deno_core::scope!(scope, rt);
    let value = v8::Local::new(scope, value);
    v8::Local::<v8::Promise>::try_from(value)
        .map(|promise| promise.state() != v8::PromiseState::Pending)
        .unwrap_or(true)
}

/// Decide what to do next once due timers have run: with real-time timers and
/// something to await we park on the next deadline, otherwise (fake clock) we
/// let the queue tick forward one more step. Returns `Some(Poll)` when the
/// caller must surface it; `None` to fall through.
#[allow(clippy::too_many_arguments)]
fn select_next_window_timer(
    rt: &mut JsRuntime,
    cx: &mut std::task::Context<'_>,
    window_timer_wake: &mut Option<(tokio::time::Instant, std::pin::Pin<Box<tokio::time::Sleep>>)>,
    window_deadline: Option<tokio::time::Instant>,
    frame_timer_budget: &mut u32,
    real_timers: bool,
    await_window_timer: bool,
    event_loop_pending: bool,
) -> Option<std::task::Poll<Option<Result<(), String>>>> {
    if *frame_timer_budget == 0 {
        return None;
    }
    if event_loop_pending || await_window_timer {
        return park_on_window_timer_deadline(cx, window_timer_wake, window_deadline);
    }
    if !real_timers {
        *window_timer_wake = None;
        if let WindowTimerStep::Fired(outcome) = run_due_window_timers(rt, frame_timer_budget, true)
        {
            return Some(outcome);
        }
    }
    None
}

/// Arrange a precise wake-up for the next Window-timer `deadline`. Allocates
/// (or refreshes) a `tokio::time::sleep_until` future; when the sleep is
/// already ready the loop forces another turn to run the timer. Returns
/// `Some(Poll)` when the caller must surface that Poll result; `None` to
/// continue falling through.
fn park_on_window_timer_deadline(
    cx: &mut std::task::Context<'_>,
    window_timer_wake: &mut Option<(tokio::time::Instant, std::pin::Pin<Box<tokio::time::Sleep>>)>,
    window_deadline: Option<tokio::time::Instant>,
) -> Option<std::task::Poll<Option<Result<(), String>>>> {
    let Some(deadline) = window_deadline else {
        *window_timer_wake = None;
        return None;
    };
    if window_timer_wake
        .as_ref()
        .is_none_or(|(previous, _)| *previous != deadline)
    {
        *window_timer_wake = Some((deadline, Box::pin(tokio::time::sleep_until(deadline))));
    }
    let sleep = window_timer_wake.as_mut().unwrap();
    if std::future::Future::poll(sleep.1.as_mut(), cx).is_ready() {
        cx.waker().wake_by_ref();
        return Some(std::task::Poll::Ready(None));
    }
    None
}

/// Outcome of one [`run_due_window_timers`] slice.
enum WindowTimerStep {
    /// A timer fired: the loop should return this Poll outcome.
    Fired(std::task::Poll<Option<Result<(), String>>>),
    /// Nothing fired; the attached deadline (if any) is the earliest wake-up.
    Idle(Option<tokio::time::Instant>),
}

/// Run one slice of the Window-timer queue: fire any due timers (observing the
/// remaining `frame_timer_budget`), checkpoint microtasks, and report the next
/// deadline so the outer loop can arrange a precise wake-up. `advance_clock`
/// controls whether the fake-clock timers tick when the queue is otherwise
/// idle.
fn run_due_window_timers(
    rt: &mut JsRuntime,
    frame_timer_budget: &mut u32,
    advance_clock: bool,
) -> WindowTimerStep {
    if *frame_timer_budget == 0 {
        return WindowTimerStep::Idle(None);
    }
    let turn = run_next_window_timer(rt, advance_clock);
    *frame_timer_budget = frame_timer_budget.saturating_sub(turn.fired);
    if turn.fired == 0 {
        return WindowTimerStep::Idle(turn.deadline);
    }
    match checkpoint_window_timer_turn(rt, &turn) {
        Ok(()) => WindowTimerStep::Fired(std::task::Poll::Ready(None)),
        Err(error) => WindowTimerStep::Fired(std::task::Poll::Ready(Some(Err(error)))),
    }
}

/// Run one native background resource task (image load, font decode, …) and
/// finish its microtasks. Returns `Some(Poll::Ready)` to yield back; `None`
/// when no background task was available.
fn drain_next_background_resource_task(
    rt: &mut JsRuntime,
) -> Option<std::task::Poll<Option<Result<(), String>>>> {
    if run_next_background_resource_task(rt) == 0 {
        return None;
    }
    rt.v8_isolate().perform_microtask_checkpoint();
    if rt.v8_isolate().is_execution_terminating() {
        return Some(std::task::Poll::Ready(Some(Err(
            "Resource task microtasks were interrupted".into(),
        ))));
    }
    Some(std::task::Poll::Ready(None))
}

/// True when the loop must park the future: an awaited Window timer keeps
/// going, a shared storage inbox wakes the host future, or long-lived unref'd
/// sockets / event streams keep the awaited operation live.
fn should_keep_pending(
    rt: &mut JsRuntime,
    storage_waiter: &Option<crate::storage_inbox::Waiter>,
    completion: Option<&v8::Global<v8::Value>>,
    await_window_timer: bool,
    has_window_timer_wake: bool,
    result: &std::task::Poll<Result<(), String>>,
) -> bool {
    if await_window_timer && has_window_timer_wake {
        return true;
    }
    let settled = matches!(result, std::task::Poll::Ready(Ok(())));
    if completion.is_some() && storage_waiter.is_some() && settled {
        return true;
    }
    if completion.is_some() && settled && context_geolocation::observing(rt) {
        return true;
    }
    completion.is_some() && settled && network_transports::live(&rt.op_state().borrow())
}

/// Dispatch one pending storage event (if any). Returns `Some(Poll::Ready)` to
/// surface an error or yield back to the outer loop; `None` when nothing was
/// delivered and the caller should fall through.
fn drain_pending_storage_event(
    rt: &mut JsRuntime,
) -> Option<std::task::Poll<Option<Result<(), String>>>> {
    if storage_events::pending(&rt.op_state().borrow()) == 0 {
        return None;
    }
    let delivered = {
        deno_core::scope!(scope, rt);
        storage_events::deliver_next(scope)
    };
    match delivered {
        Ok(0) => None,
        Ok(_) => {
            rt.v8_isolate().perform_microtask_checkpoint();
            if rt.v8_isolate().is_execution_terminating() {
                return Some(std::task::Poll::Ready(Some(Err(
                    "Microtask execution was interrupted".into(),
                ))));
            }
            Some(std::task::Poll::Ready(None))
        }
        Err(error) => Some(std::task::Poll::Ready(Some(Err(error.to_string())))),
    }
}

/// Evaluate the namespace-predicate `condition` (turbo-surf#87): return
/// `Some(Poll::Ready(Ok(())))` when the gate reports `"true"`, propagate an
/// error, or `None` to let the loop continue selecting work.
fn evaluate_completion_condition(
    rt: &mut JsRuntime,
    condition: Option<&str>,
) -> Option<std::task::Poll<Option<Result<(), String>>>> {
    let condition = condition?;
    let value = namespace_call(rt, condition, &[]);
    match value.and_then(|value| read_string(rt, value)) {
        Ok(value) if value == "true" => Some(std::task::Poll::Ready(Some(Ok(())))),
        Err(error) => Some(std::task::Poll::Ready(Some(Err(error)))),
        _ => None,
    }
}

/// True when the event loop should yield back to the outer loop because a
/// native-proxy module stage, a window message, or a pending classic-script
/// job is queued.
fn drive_pending_document_task(rt: &mut JsRuntime, owner: Option<u64>) -> Result<bool, String> {
    if indexeddb_store::run_task_for(rt, owner)? {
        return Ok(true);
    }
    let history_task = match owner {
        Some(owner) => native_history::run_task_for(rt, Some(owner)),
        None => native_history::run_task(rt),
    }?;
    if history_task {
        return Ok(true);
    }
    drive_pending_module_stage_for(rt, owner)
}

fn has_pending_frame_work(rt: &JsRuntime, owner: Option<u64>) -> bool {
    if indexeddb_store::has_tasks_for(rt, owner)
        || native_history::has_tasks_for(&rt.op_state().borrow(), owner)
    {
        return true;
    }
    if rt
        .op_state()
        .borrow()
        .borrow::<ModuleStages>()
        .0
        .borrow()
        .iter()
        .any(|stage| owner.is_none_or(|owner| stage.owner == Some(owner)))
    {
        return true;
    }
    if !rt
        .op_state()
        .borrow()
        .borrow::<FrameContexts>()
        .messages
        .is_empty()
    {
        return true;
    }
    // Polling may resume an async fetch and enqueue its script. Yield to Rust
    // immediately rather than waiting on the script's JS promise.
    !rt.op_state()
        .borrow()
        .borrow::<ClassicScripts>()
        .jobs
        .is_empty()
}

/// Drain one pending module-graph completion stage: call the bootstrap
/// `completeModuleGraph` helper on the staged realm, skipping retired frames.
/// Returns `true` when a stage was handled (the loop should `continue`).
fn drive_pending_module_stage(rt: &mut JsRuntime) -> Result<bool, String> {
    drive_pending_module_stage_for(rt, None)
}

fn drive_pending_module_stage_for(rt: &mut JsRuntime, owner: Option<u64>) -> Result<bool, String> {
    let stage = {
        let state = rt.op_state();
        let state = state.borrow();
        let mut stages = state.borrow::<ModuleStages>().0.borrow_mut();
        stages
            .iter()
            .position(|stage| owner.is_none_or(|owner| stage.owner == Some(owner)))
            .and_then(|index| stages.remove(index))
    };
    let Some(stage) = stage else {
        return Ok(false);
    };
    run_module_stage(rt, stage)?;
    Ok(true)
}

fn run_module_stage(rt: &mut JsRuntime, stage: ModuleStage) -> Result<(), String> {
    let context = stage.context;
    let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
    let mut scope = scope.init();
    let context = v8::Local::new(&scope, context);
    let scope = &mut v8::ContextScope::new(&mut scope, context);
    if context.get_slot::<FrameRetired>().is_some() {
        return Ok(());
    }
    let specifier = v8::String::new(scope, &stage.specifier).unwrap();
    let ready = v8::Boolean::new(scope, stage.ready);
    let details: v8::Local<v8::Value> = match stage.exception {
        Some((error, filename, line, column)) => {
            build_module_error_details(scope, error, &filename, line, column)
        }
        None => v8::null(scope).into(),
    };
    async_owner::with_document(scope, context, |scope| {
        call_frame_helper(
            scope,
            "completeModuleGraph",
            &[specifier.into(), ready.into(), details],
        )
    })?
    .ok_or("module completion failed")?;
    Ok(())
}

/// Shape the `{error, filename, lineno, colno}` details object the bootstrap
/// helper expects when a module graph entry raised a parse / eval exception.
fn build_module_error_details<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: v8::Global<v8::Value>,
    filename: &str,
    line: u32,
    column: u32,
) -> v8::Local<'s, v8::Value> {
    let details = v8::Object::new(scope);
    for (name, value) in [
        ("error", v8::Local::new(scope, error)),
        ("filename", v8::String::new(scope, filename).unwrap().into()),
        ("lineno", v8::Integer::new_from_unsigned(scope, line).into()),
        (
            "colno",
            v8::Integer::new_from_unsigned(scope, column).into(),
        ),
    ] {
        let key = v8::String::new(scope, name).unwrap();
        details.set(scope, key.into(), value);
    }
    details.into()
}

/// Run one pending classic-script job: set its `document.currentScript` slot,
/// evaluate the code, restore the slot, then resolve / reject the waiter's
/// promise (reporting the error through the `reportClassicScriptError`
/// bootstrap helper on failure). Split from [`drain_event_loop_until_completion`]
/// to keep that function under the complexity gate.
fn run_pending_classic_script(rt: &mut JsRuntime, job: ClassicScriptJob) -> Result<(), String> {
    let ClassicScriptJob {
        resolver,
        source,
        code,
        context: script_context,
        waiter_context,
        document,
        muted_errors,
        element,
    } = job;
    let previous_script = capture_current_script(rt, &script_context, &document, element.as_ref());
    let result = execute_frame_script(rt, script_context.clone(), &source, &code);
    if result
        .as_ref()
        .err()
        .is_some_and(|failure| failure.deferred_interruption)
    {
        let shared = rt.op_state();
        let mut state = shared.borrow_mut();
        if !state.has::<DeferredClassicInterruptions>() {
            state.put(DeferredClassicInterruptions::default());
        }
        state
            .borrow_mut::<DeferredClassicInterruptions>()
            .0
            .push(DeferredClassicInterruption {
                script_context,
                document,
                previous_script,
                waiter_context,
                resolver,
            });
        return Err("Classic script execution was interrupted".into());
    }
    if result
        .as_ref()
        .err()
        .is_some_and(|failure| failure.deadline_cancelled)
    {
        reject_classic_script_as_interrupted(
            rt,
            &script_context,
            &document,
            previous_script,
            &waiter_context,
            &resolver,
        )?;
        return Ok(());
    }
    if script_execution_interrupted(rt, result.as_ref()) {
        rt.v8_isolate().cancel_terminate_execution();
        reject_classic_script_as_interrupted(
            rt,
            &script_context,
            &document,
            previous_script,
            &waiter_context,
            &resolver,
        )?;
        rt.v8_isolate().terminate_execution();
        return Err("Classic script execution was interrupted".into());
    }
    let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
    let mut scope = scope.init();
    let failure =
        report_classic_script_result(&mut scope, &script_context, result, &source, muted_errors)?;
    if let Some(previous) = previous_script {
        let context = v8::Local::new(&scope, &script_context);
        let scope = &mut v8::ContextScope::new(&mut scope, context);
        let previous = v8::Local::new(scope, previous);
        let document = v8::Local::new(scope, &document);
        resource_lifecycle::restore_current_script(scope, document, previous);
    }
    settle_classic_script_waiter(&mut scope, &waiter_context, &resolver, failure);
    Ok(())
}

struct DeferredClassicInterruption {
    script_context: v8::Global<v8::Context>,
    document: v8::Global<v8::Object>,
    previous_script: Option<v8::Global<v8::Value>>,
    waiter_context: v8::Global<v8::Context>,
    resolver: v8::Global<v8::PromiseResolver>,
}
#[derive(Default)]
struct DeferredClassicInterruptions(Vec<DeferredClassicInterruption>);

fn settle_deferred_classic_interruptions(rt: &mut JsRuntime) {
    let jobs = rt
        .op_state()
        .borrow_mut()
        .try_borrow_mut::<DeferredClassicInterruptions>()
        .map(|jobs| std::mem::take(&mut jobs.0))
        .unwrap_or_default();
    for job in jobs {
        let _ = reject_classic_script_as_interrupted(
            rt,
            &job.script_context,
            &job.document,
            job.previous_script,
            &job.waiter_context,
            &job.resolver,
        );
    }
}

/// Capture `document.currentScript` before a classic script runs so it can be
/// restored after, returning a global handle to the previous value (or `None`
/// if the slot was never set on this document).
fn capture_current_script(
    rt: &mut JsRuntime,
    script_context: &v8::Global<v8::Context>,
    document: &v8::Global<v8::Object>,
    element: Option<&v8::Global<v8::Object>>,
) -> Option<v8::Global<v8::Value>> {
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, script_context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let document = v8::Local::new(scope, document);
    let value = match element {
        Some(element) => v8::Local::new(scope, element).into(),
        None => v8::null(scope).into(),
    };
    resource_lifecycle::set_current_script(scope, document, value)
        .map(|value| v8::Global::new(scope, value))
}

/// True when the isolate was terminated or the script explicitly surfaced an
/// interruption failure — both mean the loop must bail out.
fn script_execution_interrupted(
    rt: &mut JsRuntime,
    result: Result<&(), &ClassicScriptFailure>,
) -> bool {
    rt.v8_isolate().is_execution_terminating()
        || result.err().is_some_and(|failure| failure.interrupted)
}

/// Reject the waiter promise with a synthesized "interrupted" error and
/// restore `document.currentScript` before the caller terminates the isolate.
fn reject_classic_script_as_interrupted(
    rt: &mut JsRuntime,
    script_context: &v8::Global<v8::Context>,
    document: &v8::Global<v8::Object>,
    previous_script: Option<v8::Global<v8::Value>>,
    waiter_context: &v8::Global<v8::Context>,
    resolver: &v8::Global<v8::PromiseResolver>,
) -> Result<(), String> {
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, script_context);
    let scope = &mut v8::ContextScope::new(scope, context);
    if let Some(previous) = previous_script {
        let document = v8::Local::new(scope, document);
        let previous = v8::Local::new(scope, previous);
        resource_lifecycle::restore_current_script(scope, document, previous);
    }
    let context = v8::Local::new(scope, waiter_context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let resolver = v8::Local::new(scope, resolver);
    let message = v8::String::new(scope, "Classic script execution was interrupted")
        .ok_or("Classic interruption allocation failed")?;
    let error = v8::Exception::error(scope, message);
    resolver.reject(scope, error);
    Ok(())
}

/// Report the outcome of a classic-script run through the bootstrap helper,
/// returning a global handle to the error on failure (or `None` on success).
fn report_classic_script_result<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
    script_context: &v8::Global<v8::Context>,
    result: Result<(), ClassicScriptFailure>,
    source: &str,
    muted_errors: bool,
) -> Result<Option<v8::Global<v8::Value>>, String> {
    let failure = match result {
        Ok(()) => return Ok(None),
        Err(failure) => failure,
    };
    let context = v8::Local::new(scope, script_context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let error = match failure.error {
        Some(error) => v8::Local::new(scope, error),
        None => {
            let message = v8::String::new(scope, &failure.message)
                .ok_or("Classic error allocation failed")?;
            v8::Exception::error(scope, message)
        }
    };
    let details = serde_json::json!({
        "message": failure.message,
        "filename": source,
        "lineno": failure.line,
        "colno": failure.column,
    });
    let json = v8::String::new(scope, &details.to_string())
        .ok_or("Classic error metadata allocation failed")?;
    let details = v8::json::parse(scope, json).ok_or("Invalid classic error metadata")?;
    if muted_errors {
        let json = v8::String::new(
            scope,
            "{\"message\":\"Script error.\",\"filename\":\"\",\"lineno\":0,\"colno\":0}",
        )
        .ok_or("Muted error metadata allocation failed")?;
        let details = v8::json::parse(scope, json).ok_or("Invalid muted error metadata")?;
        let muted = v8::null(scope);
        call_frame_helper(scope, "reportClassicScriptError", &[muted.into(), details]);
    } else {
        call_frame_helper(scope, "reportClassicScriptError", &[error, details]);
    }
    Ok(Some(v8::Global::new(scope, error)))
}

/// Resolve or reject the classic-script waiter promise from the final
/// [`report_classic_script_result`] outcome.
fn settle_classic_script_waiter<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
    waiter_context: &v8::Global<v8::Context>,
    resolver: &v8::Global<v8::PromiseResolver>,
    failure: Option<v8::Global<v8::Value>>,
) {
    let context = v8::Local::new(scope, waiter_context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let resolver = v8::Local::new(scope, resolver);
    match failure {
        Some(error) => {
            let error = v8::Local::new(scope, error);
            resolver.reject(scope, error);
        }
        None => {
            let value = v8::undefined(scope);
            resolver.resolve(scope, value.into());
        }
    }
}

// A collector services one ready turn, never parking on unrelated page IO or
// running the document's hydration/quiescence loops while its host replies wait.
async fn poll_driver_turn(rt: &mut JsRuntime) -> Result<(), String> {
    rt.v8_isolate().perform_microtask_checkpoint();
    drive_pending_module_stage(rt)?;
    let message = rt
        .op_state()
        .borrow_mut()
        .borrow_mut::<FrameContexts>()
        .messages
        .pop_front();
    if let Some(message) = message {
        deliver_window_message(rt, message)?;
    }
    let job = rt
        .op_state()
        .borrow_mut()
        .borrow_mut::<ClassicScripts>()
        .jobs
        .pop_front();
    if let Some(job) = job {
        run_pending_classic_script(rt, job)?;
    }
    std::future::poll_fn(|cx| {
        let result = rt.poll_event_loop(cx, deno_core::PollEventLoopOptions::default());
        if let std::task::Poll::Ready(Err(error)) = result {
            let text = error.to_string();
            if !text.contains("Uncaught (in promise)") && !text.contains("Unhandled") {
                return std::task::Poll::Ready(Err(text));
            }
        }
        if let Some(std::task::Poll::Ready(Some(Err(error)))) = drain_pending_storage_event(rt) {
            return std::task::Poll::Ready(Err(error));
        }
        let mut timer_budget = 1;
        if let WindowTimerStep::Fired(std::task::Poll::Ready(Some(Err(error)))) =
            run_due_window_timers(rt, &mut timer_budget, false)
        {
            return std::task::Poll::Ready(Err(error));
        }
        if let Some(std::task::Poll::Ready(Some(Err(error)))) =
            drain_next_background_resource_task(rt)
        {
            return std::task::Poll::Ready(Err(error));
        }
        std::task::Poll::Ready(Ok(()))
    })
    .await
}

async fn drain_event_loop_until_completion(
    rt: &mut JsRuntime,
    condition: Option<&str>,
    completion: Option<&v8::Global<v8::Value>>,
) -> Result<(), String> {
    let owner = auxiliary_pages::event_log(&rt.op_state().borrow())
        .root()
        .map(|root| {
            root.parse::<u64>()
                .map_err(|_| "Invalid native actor root identity")
        })
        .transpose()?;
    drain_event_loop_until_completion_for(rt, condition, completion, owner).await
}

async fn drain_event_loop_until_completion_for(
    rt: &mut JsRuntime,
    condition: Option<&str>,
    completion: Option<&v8::Global<v8::Value>>,
    owner: Option<u64>,
) -> Result<(), String> {
    if async_owner::enabled(rt) {
        let root = owner.ok_or("Native async root ownership is unavailable")?;
        return async_owner::drain(rt, root, condition, completion).await;
    }
    let real_timers =
        rt.op_state().borrow().borrow::<TimerClock>().mode == WindowTimerMode::RealTime;
    let mut frame_timer_budget = 200000u32;
    let mut window_timer_wake: Option<(
        tokio::time::Instant,
        std::pin::Pin<Box<tokio::time::Sleep>>,
    )> = None;
    let storage_waiter = storage_events::waiter(&rt.op_state().borrow());
    let emulation_changed = rt
        .op_state()
        .borrow()
        .borrow::<BrowserStorage>()
        .with_emulation(|options| options.changed.clone());
    let mut emulation_waiter = Box::pin(emulation_changed.clone().notified_owned());
    // Even a synchronous result ends a script job. Observer and Promise
    // microtasks must run before the operation-completion shortcut can return.
    rt.v8_isolate().perform_microtask_checkpoint();
    if rt.v8_isolate().is_execution_terminating() {
        return Err("Microtask execution was interrupted".into());
    }
    loop {
        // Operation completion is independent of unrelated timers, fetches and scripts.
        // The native Promise stays private, so guest code cannot forge this gate.
        if completion.is_some_and(|promise| promise_settled(rt, promise)) {
            return Ok(());
        }
        if drive_pending_document_task(rt, owner)? {
            continue;
        }
        let message = {
            let state = rt.op_state();
            let mut state = state.borrow_mut();
            state.borrow_mut::<FrameContexts>().messages.pop_front()
        };
        if let Some(message) = message {
            deliver_window_message(rt, message)?;
            continue;
        }

        let job = {
            let state = rt.op_state();
            let mut state = state.borrow_mut();
            state.borrow_mut::<ClassicScripts>().jobs.pop_front()
        };
        if let Some(job) = job {
            run_pending_classic_script(rt, job)?;
            continue;
        }
        let result = std::future::poll_fn(|cx| {
            context_geolocation::register_change_waiter(
                &mut emulation_waiter,
                &emulation_changed,
                cx,
            );
            if let Some(waiter) = &storage_waiter {
                waiter.register(cx);
            }
            let result = rt
                .poll_event_loop(cx, deno_core::PollEventLoopOptions::default())
                .map(|result| result.map_err(|error| error.to_string()));
            if completion.is_some_and(|promise| promise_settled(rt, promise)) {
                return std::task::Poll::Ready(Some(Ok(())));
            }
            if has_pending_frame_work(rt, owner) {
                return std::task::Poll::Ready(None);
            }

            if let Some(outcome) = drain_pending_storage_event(rt) {
                return outcome;
            }
            if let Some(outcome) = evaluate_completion_condition(rt, condition) {
                return outcome;
            }
            // Already-due timer tasks precede background networking tasks; a
            // resource event must not advance the clock to a future timer.
            let window_deadline = match run_due_window_timers(rt, &mut frame_timer_budget, false) {
                WindowTimerStep::Fired(outcome) => return outcome,
                WindowTimerStep::Idle(deadline) => deadline,
            };
            if let Some(outcome) = drain_next_background_resource_task(rt) {
                return outcome;
            }
            if completion.is_none() && crate::shim_bindings::pending(rt) {
                // Poll real IO and due timers, then free the actor for the
                // embedder's reply rather than parking on its external work.
                return std::task::Poll::Ready(Some(Ok(())));
            }
            // Native I/O and official system timers use real monotonic time.
            // Do not leap a Window timer past their earlier wake-up. Keep one
            // precise wake so a stalled native request cannot starve the timer.
            let await_window_timer = real_timers && (completion.is_some() || condition.is_some());
            if let Some(outcome) = select_next_window_timer(
                rt,
                cx,
                &mut window_timer_wake,
                window_deadline,
                &mut frame_timer_budget,
                real_timers,
                await_window_timer,
                result.is_pending(),
            ) {
                return outcome;
            }
            if should_keep_pending(
                rt,
                &storage_waiter,
                completion,
                await_window_timer,
                window_timer_wake.is_some(),
                &result,
            ) {
                return std::task::Poll::Pending;
            }
            result.map(Some)
        })
        .await;
        match result {
            None => continue,
            Some(Ok(())) => return Ok(()),
            Some(Err(e)) => {
                let text = e.to_string();
                if text.contains("Uncaught (in promise)") || text.contains("Unhandled") {
                    eprintln!("[render] nonfatal promise rejection: {text}");
                    return Ok(());
                }
                return Err(text);
            }
        }
    }
}

/// Like [`render_html`] but drives deno_core's event loop, so a page script that
/// hydrates asynchronously (`Promise`/`async`-`await`/microtasks, and timer
/// callbacks that themselves await) resolves before serialization. This is the
/// fidelity step real SPA frameworks need.
pub async fn render_html_async(html: &str, script: &str) -> Result<String, String> {
    render_page(html, "about:blank", script).await
}

/// Default render execution budget (eval-guard). A page script that loops forever
/// (sync) or never settles (async) is terminated past this.
pub const DEFAULT_RENDER_BUDGET_MS: u64 = 10_000;

/// Async render with a page base URL — relative `fetch` resolves against it and
/// the `document.cookie` bridge is scoped to it. Drives the event loop so
/// `fetch`-driven and promise-based hydration completes before serialization.
/// Bounded by [`DEFAULT_RENDER_BUDGET_MS`].
pub async fn render_page(html: &str, base: &str, script: &str) -> Result<String, String> {
    render_page_with_budget(html, base, script, DEFAULT_RENDER_BUDGET_MS).await
}

/// `render_page` with an explicit execution budget (ms). The V8 isolate is a true
/// isolate (host heap unreachable from guest); this adds a runaway-execution guard:
/// a watchdog thread terminates the isolate if the script exceeds `budget_ms`.
pub async fn render_page_with_budget(
    html: &str,
    base: &str,
    script: &str,
    budget_ms: u64,
) -> Result<String, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let mut rt = make_runtime(base, "", "");
    // Trusted DOM setup runs before the guest budget starts (as in
    // `prepare_hydration`): a terminate landing in bootstrap could be swallowed by
    // its native callbacks and leave the guest script unbounded.
    {
        let _activation = rt.activation_key().enter();
        if let Err(error) = install_dom(&mut rt, html, base) {
            crate::browser_env::reset_isolate(rt.v8_isolate());
            return Err(error);
        }
    }
    let handle = rt.v8_isolate().thread_safe_handle();
    let done = Arc::new(AtomicBool::new(false));
    let watch = done.clone();
    let exceeded = Arc::new(AtomicBool::new(false));
    let timeout = exceeded.clone();
    let watchdog = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while !watch.load(Ordering::Relaxed) {
            if start.elapsed() >= std::time::Duration::from_millis(budget_ms) {
                timeout.store(true, Ordering::Relaxed);
                // Setup and nested native callbacks can clear V8's termination state
                // (#98 CI hang): keep enforcing the deadline until the owner finishes.
                handle.terminate_execution();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });

    rt.park();
    let key = rt.activation_key();
    let result = key.during(run_async(&mut rt, base, script)).await;
    let _activation = key.enter();
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    let out = if exceeded.load(Ordering::Relaxed) {
        Err(format!("render budget exceeded ({budget_ms}ms)"))
    } else {
        result.map_err(|e| budget_msg(&e, budget_ms))
    };
    crate::browser_env::reset_isolate(rt.v8_isolate());
    out
}

/// Full async render that ALSO returns the isolate's earned cookies (the shared jar
/// as a storage_state JSON string). Seeds the jar from `cookies` (storage_state or
/// "") and the navigator UA from `ua`, runs the page's own scripts to completion
/// (dynamic `<script>` injection + `op_fetch` + timers), then reads the jar back —
/// the in-isolate anti-bot recon path (did the page's integrity JS set a session
/// cookie, e.g. google's `__Secure-ENID`, with no browser?). Cookie read-back
/// happens even on a budget kill so a partial run's cookies aren't lost.
pub async fn render_capture_cookies(
    html: &str,
    base: &str,
    ua: &str,
    cookies: &str,
    script: &str,
    budget_ms: u64,
) -> Result<(String, String), String> {
    render_capture_cookies_with_request_state(
        html,
        base,
        ua,
        cookies,
        script,
        budget_ms,
        ClientHints::default(),
    )
    .await
}

/// Hydrate authored HTML under its actual response policy, then run an optional
/// host tool script. This preserves nonce/module metadata instead of concatenating
/// fetched page scripts into a second, policy-free program.
#[allow(clippy::too_many_arguments)]
pub async fn render_capture_cookies_with_response_headers(
    html: &str,
    base: &str,
    ua: &str,
    cookies: &str,
    script: &str,
    budget_ms: u64,
    client_hints: ClientHints,
    response_headers: &[(String, String)],
) -> Result<(String, String), String> {
    render_capture_cookies_with_browsing_state(
        html,
        base,
        ua,
        cookies,
        script,
        budget_ms,
        client_hints,
        response_headers,
        BrowserStorage::default(),
    )
    .await
}

/// Hydrate with origin-scoped native storage retained by the owning browser session.
#[allow(clippy::too_many_arguments)]
pub async fn render_capture_cookies_with_browsing_state(
    html: &str,
    base: &str,
    ua: &str,
    cookies: &str,
    script: &str,
    budget_ms: u64,
    client_hints: ClientHints,
    response_headers: &[(String, String)],
    storage: BrowserStorage,
) -> Result<(String, String), String> {
    render_capture_cookies_with_document_response(
        html,
        base,
        ua,
        cookies,
        script,
        budget_ms,
        client_hints,
        response_headers,
        storage,
        crate::DocumentResponseMetadata::default(),
    )
    .await
}

/// Hydrate with the actual navigation response metadata and persistent browser state.
#[allow(clippy::too_many_arguments)]
pub async fn render_capture_cookies_with_document_response(
    html: &str,
    base: &str,
    ua: &str,
    cookies: &str,
    script: &str,
    budget_ms: u64,
    client_hints: ClientHints,
    response_headers: &[(String, String)],
    storage: BrowserStorage,
    response_metadata: crate::DocumentResponseMetadata,
) -> Result<(String, String), String> {
    let mut page = PageSession::open_with_document_response(
        html,
        base,
        cookies,
        ua,
        budget_ms,
        "",
        client_hints,
        response_headers,
        storage,
        response_metadata,
    )
    .await?;
    for program in script.split(SCRIPT_BOUNDARY) {
        if !program.trim().is_empty() {
            page.eval(program).await?;
        }
    }
    let result = (page.serialize_checked()?, page.cookies());
    page.close();
    Ok(result)
}

/// Like [`render_capture_cookies`], sharing the browsing session's Accept-CH state.
pub async fn render_capture_cookies_with_request_state(
    html: &str,
    base: &str,
    ua: &str,
    cookies: &str,
    script: &str,
    budget_ms: u64,
    client_hints: ClientHints,
) -> Result<(String, String), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let mut rt = make_runtime_with_hints(base, cookies, ua, client_hints);
    // Trusted DOM setup runs before the guest budget starts (as in
    // `prepare_hydration`): a terminate landing in bootstrap could be swallowed by
    // its native callbacks and leave the guest script unbounded.
    {
        let _activation = rt.activation_key().enter();
        if let Err(error) = install_dom(&mut rt, html, base) {
            crate::browser_env::reset_isolate(rt.v8_isolate());
            return Err(error);
        }
    }
    let handle = rt.v8_isolate().thread_safe_handle();
    let done = Arc::new(AtomicBool::new(false));
    let watch = done.clone();
    let watchdog = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while !watch.load(Ordering::Relaxed) {
            if start.elapsed() >= std::time::Duration::from_millis(budget_ms) {
                // Setup and nested native callbacks can clear V8's termination state
                // (#98 CI hang): keep enforcing the deadline until the owner finishes.
                handle.terminate_execution();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });

    rt.park();
    let key = rt.activation_key();
    let result = key.during(run_async(&mut rt, base, script)).await;
    let _activation = key.enter();
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    // Read the earned cookies out of the shared jar regardless of run outcome.
    let storage = {
        let state = rt.op_state();
        let st = state.borrow();
        let jar = st.borrow::<Jar>();
        let out = jar.borrow().storage_state();
        out
    };
    let doc = result.map_err(|e| budget_msg(&e, budget_ms));
    crate::browser_env::reset_isolate(rt.v8_isolate());
    Ok((doc?, storage))
}

/// Compatibility entry point for the render worker. Each navigation gets a fresh
/// isolate: deleting global properties cannot reset lexical bindings or mutations
/// to built-in prototypes. The worker thread remains reusable, the page realm does not.
pub async fn render_page_pooled(
    html: &str,
    base: &str,
    script: &str,
    budget_ms: u64,
) -> Result<String, String> {
    render_page_with_budget(html, base, script, budget_ms).await
}

/// The boundary a page-script bundle places between successive `<script>` bodies so
/// the render tier can run each as a SEPARATE top-level program. A browser isolates
/// scripts: an uncaught error in one `<script>` does not abort the rest, while every
/// script's top-level `var`/`function`/`let`/`const` still populate the shared realm
/// scope (successive `execute_script`s reuse the same V8 context). A bundle with no
/// boundary is a single script (arbitrary callers) and runs whole, as before.
pub const SCRIPT_BOUNDARY: &str = "\n/*__ts_script_boundary_9f3a__*/\n";

/// Human-input synthesizer (installer). Evaluating this defines `globalThis.__hi`, a small
/// API that generates a pointer path A→B and dispatches a coherent script-created
/// pointer/mouse/keyboard sequence into the DOM the page's own listeners observe.
/// This models input ordering and scheduled interaction cadence. Two path modes:
/// `"straight"` is a linear A→B at uniform cadence (a baseline / sanity path). `"human"` is a
/// cubic-Bézier arc bowed off the A→B line (curvature) with per-step Gaussian coordinate noise, a
/// slow→fast→slow velocity profile (non-uniform time deltas), and an occasional overshoot+settle
/// near the target.
/// Script-created input events remain untrusted, with origin-relative native-backed
/// timestamps. Writable guest flags cannot mark an event trusted.
///
/// Callers that need to leave no enumerable global should `delete globalThis.__hi` after use;
/// tests read `__hi.path(...)` directly. This is generation + dispatch only — it does NOT defeat
/// GPU/audio/server-side scoring; it addresses the input-entropy + interaction-gate signal.
pub const HUMAN_INPUT_JS: &str = concat!(
    "(() => {",
    include_str!("human_input_plans.js"),
    "const {path,typePlan,pressPlan,keyInfo,delay} = createHumanInputPlans(); const rand = Math.random;",
    r#"
  // Script-created input events remain untrusted. Their native-backed timestamp
  // comes from creation time; scheduled callbacks provide the interaction cadence.
  function ev(name, type, props, ts) {
    const C = globalThis[name] || globalThis.Event;
    const e = new C(type, Object.assign({ bubbles: true, cancelable: true }, props || {}));
    return e;
  }
  const fire = (target, e) => { try { (target || document).dispatchEvent(e); } catch (_) {} };

  // Dispatch a pointer/mouse move stream along `pts`, each stamped base + p.t (human timeline).
  function move(target, pts, buttons, base) {
    const b = base || 0;
    for (const p of pts) {
      const props = { clientX: p.x, clientY: p.y, pageX: p.x, pageY: p.y, buttons: buttons || 0 };
      fire(target, ev("PointerEvent", "pointermove", props, b + p.t));
      fire(target, ev("MouseEvent", "mousemove", props, b + p.t));
    }
    return pts.length ? b + pts[pts.length - 1].t : b;
  }

  // Type `text` into `target` on the human keyboard timeline starting at `base`. Returns end ts.
  function type(target, text, base) {
    const plan = typePlan(text, base);
    for (const k of plan.events) fire(target, ev(k.name, k.type, k.props, k.ts));
    return plan.end;
  }

  // Full human interaction (synchronous dispatch, human-timeline timestamps): optional start
  // delay → curved move to (bx,by) → reaction gap → press/focus → type → release/click.
  function moveAndClick(target, ax, ay, bx, by, text, opts) {
    opts = opts || {};
    const base = (performance.now ? performance.now() : 0) + delay(opts.startDelay || 0, opts.startJitter || 0);
    const pts = path(ax, ay, bx, by, "human");
    let t = move(target, pts, 0, base);
    t += delay(40, 120);                                    // reaction before the click
    const at = { clientX: bx, clientY: by, pageX: bx, pageY: by };
    fire(target, ev("PointerEvent", "pointerdown", Object.assign({ buttons: 1 }, at), t));
    fire(target, ev("MouseEvent", "mousedown", Object.assign({ buttons: 1 }, at), t + 1));
    fire(target, ev("FocusEvent", "focus", {}, t + 2));
    if (text) t = type(target, text, t + delay(120, 180));
    fire(target, ev("PointerEvent", "pointerup", at, t + 30));
    fire(target, ev("MouseEvent", "mouseup", at, t + 31));
    fire(target, ev("MouseEvent", "click", at, t + 32));
    return { points: pts, start: base, end: t + 32 };
  }

  // Async variant: schedule the same interaction over the VIRTUAL event loop via setTimeout, so
  // events are genuinely SPACED in (virtual) time — the collector sees them arrive over ~seconds,
  // not all in one drain — while still stamped on the human timeline. Resolves when done.
  function play(target, o) {
    o = o || {};
    return new Promise((resolve) => {
      const start = delay(o.startDelay == null ? 300 : o.startDelay, o.startJitter == null ? 500 : o.startJitter);
      const perfBase = (performance.now ? performance.now() : 0) + start;
      const pts = path(o.startX || 0, o.startY || 0, o.toX || 0, o.toY || 0, "human");
      const clickAt = pts.length ? pts[pts.length - 1].t : 0;
      const at = { clientX: o.toX || 0, clientY: o.toY || 0, pageX: o.toX || 0, pageY: o.toY || 0 };
      const typeStart = clickAt + delay(150, 200);
      const plan = o.text ? typePlan(o.text, typeStart) : { events: [], end: typeStart };
      const sched = (wait, name, type, props, ts) =>
        setTimeout(() => fire(target, ev(name, type, props, perfBase + ts)), Math.max(0, Math.round(start + wait)));
      for (const p of pts) {
        sched(p.t, "PointerEvent", "pointermove", { clientX: p.x, clientY: p.y, pageX: p.x, pageY: p.y }, p.t);
        sched(p.t, "MouseEvent", "mousemove", { clientX: p.x, clientY: p.y, pageX: p.x, pageY: p.y }, p.t);
      }
      sched(clickAt, "PointerEvent", "pointerdown", Object.assign({ buttons: 1 }, at), clickAt);
      sched(clickAt, "MouseEvent", "mousedown", Object.assign({ buttons: 1 }, at), clickAt);
      sched(clickAt, "FocusEvent", "focus", {}, clickAt);
      for (const k of plan.events) sched(k.ts, k.name, k.type, k.props, k.ts);
      sched(plan.end + 30, "MouseEvent", "click", at, plan.end + 30);
      setTimeout(() => resolve({ start: perfBase, end: perfBase + plan.end + 30 }), Math.max(0, Math.round(start + plan.end + 40)));
    });
  }

  // Composable interaction SEQUENCE — the general API. Plays an ordered list of steps over the
  // virtual event loop, threading the cursor position and a running clock so every event is both
  // temporally spaced (setTimeout) and stamped on one continuous human timeline. Steps:
  //   { move:{toX,toY} }  curved human move from the current cursor to the target
  //   { click:true }      pointerdown+mousedown → a real press DWELL (~60–140ms) → up → click
  //   { focus:true }      a focus event
  //   { type:"text" }     human keyboard typing (per-key rhythm) at the current focus
  //   { wait:ms }         an explicit pause
  // e.g. move → click (search box) → focus → type("query") → move → click (button):
  //   __hi.sequence(document, [ {move:{toX:400,toY:60}}, {click:true}, {focus:true},
  //     {type:"weather"}, {move:{toX:520,toY:62}}, {click:true} ], { startDelay:400, startJitter:600 });
  function sequence(target, steps, o) {
    o = o || {};
    return new Promise((resolve) => {
      let cx = o.startX || 0, cy = o.startY || 0, t = 0;
      let focused = null;                                   // the element currently holding focus
      let hovered = null;                                   // the element currently under the cursor
      const startDelay = delay(o.startDelay == null ? 300 : o.startDelay, o.startJitter == null ? 500 : o.startJitter);
      const perfBase = (performance.now ? performance.now() : 0) + startDelay;
      const jobs = [];
      const at = () => ({ clientX: cx, clientY: cy, pageX: cx, pageY: cy });
      // Events fire at the element when one is given (focus/blur/click target it, and bubble to
      // document/window); otherwise at `target` (document) at the cursor.
      const job = (tgt, name, type, props, ts) => jobs.push({ tgt: tgt || target, name, type, props, ts });
      // Blur fires both blur (non-bubbling) and focusout (bubbling), like real Chrome.
      const blurIfFocused = (ts) => {
        if (focused) {
          job(focused, "FocusEvent", "blur", {}, ts);
          job(focused, "FocusEvent", "focusout", { bubbles: true }, ts + 0.1);
          focused = null;
        }
      };
      for (const step of steps || []) {
        if (step.move) {
          const el = step.move.el || null;
          // Leaving the previously-hovered element: mouseout/pointerout bubble; mouseleave/
          // pointerleave don't (fire on the element), at the OLD cursor position.
          if (hovered && hovered !== el) {
            job(target, "MouseEvent", "mouseout", at(), t);
            job(hovered, "MouseEvent", "mouseleave", at(), t);
            job(hovered, "PointerEvent", "pointerout", at(), t);
            job(hovered, "PointerEvent", "pointerleave", at(), t);
          }
          const pts = path(cx, cy, step.move.toX, step.move.toY, "human");
          for (const p of pts) {
            const mp = { clientX: p.x, clientY: p.y, pageX: p.x, pageY: p.y };
            job(target, "PointerEvent", "pointermove", mp, t + p.t);
            job(target, "MouseEvent", "mousemove", mp, t + p.t);
          }
          t += pts.length ? pts[pts.length - 1].t : 0;
          cx = step.move.toX; cy = step.move.toY;
          // Arriving over a target element: mouseover/pointerover bubble; mouseenter/pointerenter
          // don't (fire on the element), at the NEW cursor position.
          if (el && hovered !== el) {
            job(target, "MouseEvent", "mouseover", at(), t);
            job(el, "MouseEvent", "mouseenter", at(), t);
            job(target, "PointerEvent", "pointerover", at(), t);
            job(el, "PointerEvent", "pointerenter", at(), t);
            hovered = el;
          }
        } else if (step.click) {
          t += delay(60, 120);                              // reaction before press
          // A mousedown elsewhere steals focus — a real user clicking the search button blurs
          // the input first. Blur any prior focus at press time (unless clicking that same el).
          if (focused && focused !== step.click) blurIfFocused(t);
          job(target, "PointerEvent", "pointerdown", Object.assign({ buttons: 1 }, at()), t);
          job(step.click === true ? target : step.click, "MouseEvent", "mousedown", Object.assign({ buttons: 1 }, at()), t + 1);
          t += 60 + rand() * 80;                            // real DWELL between down and up
          job(target, "PointerEvent", "pointerup", at(), t);
          job(step.click === true ? target : step.click, "MouseEvent", "mouseup", at(), t + 1);
          job(step.click === true ? target : step.click, "MouseEvent", "click", at(), t + 2);
          t += 2;
        } else if (step.focus) {
          if (focused && focused !== step.focus) blurIfFocused(t);   // focus change blurs the old
          const el = step.focus === true ? target : step.focus;
          job(el, "FocusEvent", "focus", {}, t);                     // non-bubbling
          job(el, "FocusEvent", "focusin", { bubbles: true }, t + 0.1); // bubbling
          focused = el; t += delay(20, 60);
        } else if (step.blur) {
          blurIfFocused(t); t += delay(10, 40);
        } else if (step.type != null) {
          t += delay(120, 180);
          const el = focused || target;
          const plan = typePlan(step.type, t);
          // Update the focused field's value as each character's `input` event fires — a real
          // browser mutates .value on keystroke (the value the `input` handler and a later form
          // submit read). Without this, typing is cosmetic (events only) and a submitted form
          // carries an empty field.
          const chars = String(step.type);
          let acc = "";
          try { if (el && el !== target && el.value != null) acc = String(el.value); } catch (e) {}
          let ci = 0;
          for (const k of plan.events) {
            const j = { tgt: el, name: k.name, type: k.type, props: k.props, ts: k.ts };
            if (k.type === "input") { acc += chars[ci++] || ""; j.setValue = acc; }
            jobs.push(j);
          }
          t = plan.end;
        } else if (step.press != null) {
          // A named-key press (e.g. Enter to submit a search) at the focused field — fires the
          // real keydown/keypress/keyup so the page's key handler runs (google's Enter handler
          // builds the /search URL); the nav-follow then loads it.
          const plan = pressPlan(String(step.press), t);
          for (const k of plan.events) job(focused || target, k.name, k.type, k.props, k.ts);
          t = plan.end;
        } else if (step.wait != null) {
          t += step.wait;
        }
      }
      blurIfFocused(t);                                     // leave nothing focused at the end
      for (const j of jobs) setTimeout(() => {
        // Apply the typed value just before its `input` event, so the handler + a later
        // form submit see the updated field value (real-browser order).
        if (j.setValue != null) { try { j.tgt.value = j.setValue; } catch (e) {} }
        fire(j.tgt, ev(j.name, j.type, j.props, perfBase + j.ts));
      }, Math.max(0, Math.round(startDelay + j.ts)));
      setTimeout(() => resolve({ start: perfBase, end: perfBase + t }), Math.max(0, Math.round(startDelay + t + 20)));
    });
  }

  globalThis.__hi = { path, typePlan, pressPlan, keyInfo, delay, move, type, moveAndClick, play, sequence, ev };
})()"#
);

/// Run a page-script bundle the browser way: each boundary-delimited part as its own
/// top-level `execute_script`, so a throwing script is isolated from the others
/// (logged + skipped) instead of aborting every later script. Only a real isolate
/// termination (the render-budget watchdog / cancellation) stops the loop and
/// propagates — a plain JS throw leaves the isolate healthy to run the next part.
// Name inline page scripts after the document URL, the way a real Chrome inline <script>
// appears in Error.stack frames (`at https://site/:12:5`). Our old fixed `<page>` name was a
// tell (BotGuard parses stack frame sources). about:blank / empty keep a plausible name.
fn page_script_name(base: &str) -> String {
    if base.is_empty() || base == "about:blank" {
        "about:blank".to_string()
    } else {
        base.to_string()
    }
}

fn exec_page_scripts(rt: &mut JsRuntime, bundle: &str, base: &str) -> Result<(), String> {
    for part in bundle.split(SCRIPT_BOUNDARY) {
        if part.trim().is_empty() {
            continue;
        }
        if let Err(e) = rt.execute_script(page_script_name(base), part.to_string()) {
            if rt.v8_isolate().is_execution_terminating() {
                return Err(e.to_string()); // budget / termination — stop the page
            }
            // Browser semantics: a later `<script>` still runs after one throws.
            eprintln!("script error: {e}");
        }
    }
    Ok(())
}

// Page-load lifecycle phases, driven by the async render loop so the main document/window fire
// the real sequence a browser does — a collector that gates init on these (google's homepage
// registers on DOMContentLoaded/load) otherwise never runs. `document.readyState` reads private
// receiver-local state; each phase updates it and dispatches the matching trusted
// events. All fully guarded so a lifecycle hiccup can't break a render.
fn run_lifecycle(rt: &mut JsRuntime, phase: &str) -> Result<(), String> {
    let context = private_infrastructure::context(rt)?;
    let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
    let mut scope = scope.init();
    let context = v8::Local::new(&scope, context);
    let scope = &mut v8::ContextScope::new(&mut scope, context);
    async_owner::with_document(scope, context, |scope| call_frame_helper(scope, phase, &[]))?
        .map(|_| ())
        .ok_or_else(|| format!("Native lifecycle {phase} failed"))
}

async fn run_async(rt: &mut JsRuntime, base: &str, script: &str) -> Result<String, String> {
    // The caller installs the DOM before arming its budget watchdog.
    run_lifecycle(rt, "documentLoading")?; // readyState "loading" while scripts run
    run_lifecycle(rt, "loadDocumentResources")?; // parser images/sheets load before scripts
    exec_page_scripts(rt, script, base)?;
    run_lifecycle(rt, "dispatchDocumentInteractive")?; // interactive + DOMContentLoaded
    drain_event_loop(rt).await?; // DCL handlers + promises/microtasks + fetch from the page
    run_window_timers(rt, 100000)?;
    drain_event_loop(rt).await?; // promises queued by timer callbacks
    drain_to_quiescence_with_scripts(rt, false).await?;
    run_lifecycle(rt, "dispatchDocumentComplete")?; // complete + window load + pageshow
    drain_event_loop(rt).await?; // load handlers' async work
    Ok(crate::browser_env::document_html())
}

/// Hydrate a page by running ITS OWN scripts the way a browser does — execute each
/// `<script>` (inline + dynamically-injected chunks), fetching + running external
/// `src` and firing `onload` so a webpack-style chunk loader resolves and the app
/// mounts. No bundle concatenation by the caller, no framework runtime from us: the
/// page's own bundle drives itself. Bounded by [`DEFAULT_RENDER_BUDGET_MS`].
pub async fn render_hydrate(html: &str, base: &str) -> Result<String, String> {
    render_hydrate_with_budget(html, base, "", "", DEFAULT_RENDER_BUDGET_MS).await
}

/// [`render_hydrate`] with the page's cookies (a `storageState` JSON string, "" for
/// none) seeded into the jar so session-authenticated hydration works, a custom
/// User-Agent ("" for the default), plus an explicit execution budget (ms) + watchdog.
pub async fn render_hydrate_with_budget(
    html: &str,
    base: &str,
    cookies: &str,
    ua: &str,
    budget_ms: u64,
) -> Result<String, String> {
    let mut rt = make_runtime(base, cookies, ua);
    {
        let _activation = rt.activation_key().enter();
        prepare_hydration(&mut rt, html, base)?;
    }
    let watchdog = Watchdog::start(rt.v8_isolate(), budget_ms);
    rt.park();
    let key = rt.activation_key();
    let result = key
        .during(hydrate_installed_document(
            &mut rt,
            base,
            "",
            InitialHydrationGoal::Quiescent,
        ))
        .await;
    let _activation = key.enter();
    drop(watchdog);
    // Best-effort on a budget-exceed: a dev-mode SPA (Next `next dev`) can loop past the
    // budget without ever reaching idle, yet the partial DOM rendered so far is exactly
    // what a probe (readable-React-error diagnosis) needs. Mirror `PageSession.eval`:
    // clear the terminate state so the isolate is usable, then return the reached DOM
    // instead of discarding it. Genuine non-budget errors (install/parse) still propagate.
    let out = best_effort_on_budget(&mut rt, result, budget_ms);
    crate::browser_env::reset_isolate(rt.v8_isolate());
    out
}

// Resolve a hydrate-path result into best-effort HTML: a clean `Ok` passes through;
// a budget-terminate is downgraded to the partial serialized DOM (terminate state
// cleared first so the read can run); any other error propagates relabeled.
fn best_effort_on_budget(
    rt: &mut JsRuntime,
    result: Result<String, String>,
    budget_ms: u64,
) -> Result<String, String> {
    match result {
        Ok(html) => Ok(html),
        Err(e) if e.contains("terminat") || e.contains("execution") => {
            rt.v8_isolate().cancel_terminate_execution();
            Ok(crate::browser_env::document_html())
        }
        // A genuine JS error mid-hydration (a page script that throws, an unhandled
        // rejection) used to discard everything. But by this point the DOM is
        // installed and partially mutated by the scripts that DID run — partial
        // hydration beats none (e.g. a jQuery site whose skin JS reparents the DOM
        // before a later analytics script throws). Return the reached DOM if there
        // is one; only propagate when nothing was rendered (install/parse failure).
        Err(e) => {
            rt.v8_isolate().cancel_terminate_execution();
            let dom = crate::browser_env::document_html();
            if dom.trim().is_empty() {
                Err(budget_msg(&e, budget_ms))
            } else {
                Ok(dom)
            }
        }
    }
}

/// Run `script` over `html`'s DOM, drive the event loop + hydration drain, then
/// return the string value of `globalThis.__RESULT`. Backs the MCP `run_playwright`
/// tool: the caller frames a program that runs a Playwright-style script and stashes
/// a JSON result in `__RESULT`. Bounded by [`DEFAULT_RENDER_BUDGET_MS`].
pub async fn eval_async(html: &str, base: &str, script: &str) -> Result<String, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut rt = make_runtime(base, "", "");
    // Trusted DOM setup runs before the guest budget starts (as in
    // `prepare_hydration`): a terminate landing in bootstrap could be swallowed by
    // its native callbacks and leave the guest script unbounded.
    {
        let _activation = rt.activation_key().enter();
        if let Err(error) = install_dom(&mut rt, html, base) {
            crate::browser_env::reset_isolate(rt.v8_isolate());
            return Err(error);
        }
    }
    let handle = rt.v8_isolate().thread_safe_handle();
    let done = Arc::new(AtomicBool::new(false));
    let watch = done.clone();
    let watchdog = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while !watch.load(Ordering::Relaxed) {
            if start.elapsed() >= std::time::Duration::from_millis(DEFAULT_RENDER_BUDGET_MS) {
                // Setup and nested native callbacks can clear V8's termination state
                // (#98 CI hang): keep enforcing the deadline until the owner finishes.
                handle.terminate_execution();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });
    rt.park();
    let key = rt.activation_key();
    let result = key
        .during(async {
            rt.execute_script("<script>", script.to_string())
                .map_err(|e| e.to_string())?;
            drain_event_loop(&mut rt).await?;
            run_window_timers(&mut rt, 100000)?;
            drain_event_loop(&mut rt).await?;
            let g = rt
                .execute_script("<result>", "String(globalThis.__RESULT || '')")
                .map_err(|e| e.to_string())?;
            read_string(&mut rt, g)
        })
        .await;
    let _activation = key.enter();
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    let out = result.map_err(|e| budget_msg(&e, DEFAULT_RENDER_BUDGET_MS));
    crate::browser_env::reset_isolate(rt.v8_isolate());
    out
}

// Trusted setup must finish before the guest budget starts. Otherwise a short
// budget can interrupt bootstrap before its private capabilities and hiding run,
// and best-effort hydration would return a half-initialized live session.
fn prepare_hydration(rt: &mut JsRuntime, html: &str, base: &str) -> Result<(), String> {
    let result = install_dom(rt, html, base).and_then(|()| {
        deno_core::scope!(scope, rt);
        let context = scope.get_current_context();
        if context.get_slot::<HostInputDriver>().is_none() {
            return Err("Trusted host input driver initialization failed".into());
        }
        Ok(())
    });
    if result.is_err() {
        crate::browser_env::reset_isolate(rt.v8_isolate());
        crate::browser_env::clear_interface_records(rt.v8_isolate());
    }
    result
}

/// One hydration pass (`hydrate(300, 200000, false)`): runs the document's pending
/// scripts; returns the pass's promise.
fn hydrate_pass(rt: &mut JsRuntime) -> Result<v8::Global<v8::Value>, String> {
    namespace_call(
        rt,
        "hydrate",
        &[
            HostArg::Number(300.0),
            HostArg::Number(200000.0),
            HostArg::Bool(false),
        ],
    )
}

/// Continue post-load hydration while selected native work remains. Timer-only
/// queues hand off to the following full quiescence phase, which also runs any
/// scripts, modules and native work those timers create.
async fn run_post_load_hydration_pumps(rt: &mut JsRuntime, base: &str) -> Result<(), String> {
    const MAX_PUMPS: usize = 500;
    // Host callbacks can only settle after this actor yields back to its driver.
    for round in 0..MAX_PUMPS {
        if crate::shim_bindings::pending(rt) {
            return Ok(());
        }
        hydrate_pass(rt)?;
        // A background frame loop must yield to the bounded hydration pump,
        // not turn its first iteration into an unbounded timer collector.
        let first = drain_quiescence_turn(rt, true).await?;
        if post_load_turn_handoff(rt, &first) {
            return Ok(());
        }
        drain_module_scripts(rt, base).await?;
        let last = drain_quiescence_turn(rt, true).await?;
        if post_load_turn_handoff(rt, &last) {
            return Ok(());
        }
        rt.op_state()
            .borrow_mut()
            .borrow_mut::<HydrationProgress>()
            .completed_pumps = round + 1;
        // Raw timer queues need not become empty (for example, a running CSS
        // animation). Full quiescence still drains them after this native-work phase.
        if !first.busy && !last.busy {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

fn post_load_turn_handoff(rt: &JsRuntime, turn: &async_owner::QuiescenceTurn) -> bool {
    turn.host_reply || crate::shim_bindings::pending(rt)
}

async fn hydrate_installed_document(
    rt: &mut JsRuntime,
    base: &str,
    init_script: &str,
    goal: InitialHydrationGoal,
) -> Result<String, String> {
    rt.op_state().borrow_mut().put(HydrationProgress::default());
    hydration_phase(rt, HydrationPhase::DocumentLoading);
    run_lifecycle(rt, "documentLoading").map_err(|error| error.to_string())?;
    namespace_call(rt, "setCurrentScript", &[HostArg::Null])?;
    hydration_phase(rt, HydrationPhase::InitScript);
    let engine_source = rt
        .op_state()
        .borrow()
        .borrow::<FrameContexts>()
        .engine_init_script
        .clone();
    if !engine_source.is_empty() {
        execute_engine_script(rt, &engine_source)?;
    }
    if !init_script.is_empty() {
        private_infrastructure::execute(rt, init_script).map_err(|e| e.to_string())?;
    }
    hydration_phase(rt, HydrationPhase::ParserAndDeferredScripts);
    namespace_call(rt, "startInitialHydrate", &[])?;
    resume_host_hydration_until(rt, base, goal).await?;
    Ok(crate::browser_env::document_html())
}

async fn resume_host_hydration(rt: &mut JsRuntime, base: &str) -> Result<(), String> {
    resume_host_hydration_until(rt, base, InitialHydrationGoal::Quiescent).await
}
async fn resume_host_hydration_until(
    rt: &mut JsRuntime,
    base: &str,
    goal: InitialHydrationGoal,
) -> Result<(), String> {
    loop {
        let phase = rt.op_state().borrow().borrow::<HydrationProgress>().phase;
        if initial_hydration::load_reached(goal, phase) {
            return Ok(());
        }
        let next = match phase {
            HydrationPhase::ParserAndDeferredScripts => {
                drain_event_loop_until(rt, Some("initialHydrateDone")).await?;
                HydrationPhase::ModuleScripts
            }
            HydrationPhase::ModuleScripts => {
                drain_module_scripts(rt, base).await?;
                HydrationPhase::DocumentInteractive
            }
            HydrationPhase::DocumentInteractive => {
                run_lifecycle(rt, "dispatchDocumentInteractive")?;
                HydrationPhase::LoadResources
            }
            HydrationPhase::LoadResources => {
                drain_event_loop_until(rt, Some("documentLoadReady")).await?;
                HydrationPhase::DocumentComplete
            }
            HydrationPhase::DocumentComplete => {
                run_lifecycle(rt, "dispatchDocumentComplete")?;
                HydrationPhase::PostLoadHydration
            }
            HydrationPhase::PostLoadHydration => {
                run_post_load_hydration_pumps(rt, base).await?;
                run_lifecycle(rt, "dispatchDocumentComplete")?;
                HydrationPhase::PostLoadQuiescence
            }
            HydrationPhase::PostLoadQuiescence => {
                drain_to_quiescence(rt).await?;
                HydrationPhase::Complete
            }
            _ => return Ok(()),
        };
        if initial_hydration::load_reached(goal, next) {
            hydration_phase(rt, next);
            return Ok(());
        }
        if crate::shim_bindings::pending(rt) {
            return Ok(());
        }
        hydration_phase(rt, next);
    }
}

// Compatibility only: evaluate module syntax in classic script elements (claimed via the engine namespace's `takeModuleScript`) through
// deno_core's real module graph: inline modules load from their own code, `src` modules
// load by URL (the `NetModuleLoader` fetches them + their imports over the host net).
// This is the path a Next dev / turbopack build (served as ES modules) needs to hydrate.
async fn drain_module_scripts(rt: &mut JsRuntime, base: &str) -> Result<(), String> {
    for n in 0..1000usize {
        let Some(v) = take_module_descriptor(rt)? else {
            break;
        };
        let src = v.get("src").and_then(|s| s.as_str()).unwrap_or("");
        let code = v
            .get("code")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let spec_str = if src.is_empty() {
            format!("{}#tcmod-{n}", base.split('#').next().unwrap_or(base))
        } else {
            resolve(base, src).unwrap_or_else(|| src.to_string())
        };
        let Ok(spec) = ModuleSpecifier::parse(&spec_str) else {
            continue;
        };
        if private_infrastructure::enabled(rt) {
            #[cfg(not(turbo_surf_native_proxy))]
            {
                let context = private_infrastructure::context(rt)?;
                registered_module_scripts::load_and_evaluate(rt, &context, &spec, code).await?;
                if crate::shim_bindings::pending(rt) {
                    return Ok(());
                }
                continue;
            }
            #[cfg(turbo_surf_native_proxy)]
            return Err("Guest-root module dispatch requires the registered default engine".into());
        }
        // Code in hand (inline module, OR a `<script src>` chunk whose fetched body was
        // ESM — the engine namespace's `execScriptEl` already fetched it and queued it) → evaluate from that
        // code with `spec` as its identity so the import graph still resolves relative to
        // the src URL. Only a bare `src` with no body re-fetches through the loader.
        let loaded = if code.is_empty() {
            rt.load_side_es_module(&spec).await
        } else {
            rt.load_side_es_module_from_code(&spec, code).await
        };
        match loaded {
            Ok(id) => {
                if !evaluate_loaded_module(rt, id, &spec_str).await? {
                    return Ok(());
                }
            }
            Err(e) => eprintln!("module load error ({spec_str}): {e}"),
        }
    }
    Ok(())
}

fn take_module_descriptor(
    rt: &mut JsRuntime,
) -> Result<Option<deno_core::serde_json::Value>, String> {
    namespace_call(rt, "takeModuleScript", &[])?;
    let value = namespace_value(rt, "moduleDescriptor")?;
    let descriptor = read_string(rt, value)?;
    if descriptor.is_empty() || descriptor == "undefined" || descriptor == "null" {
        return Ok(None);
    }
    Ok(Some(
        deno_core::serde_json::from_str(&descriptor).unwrap_or(deno_core::serde_json::Value::Null),
    ))
}

async fn evaluate_loaded_module(
    rt: &mut JsRuntime,
    id: deno_core::ModuleId,
    spec_str: &str,
) -> Result<bool, String> {
    // Point document.currentScript at the chunk's element for the duration of
    // evaluation: turbopack chunks self-register via TURBOPACK.push([document
    // .currentScript, …]) and key the chunk by currentScript.src. Without this
    // an ESM chunk registers under a stale path and the entry's chunk-load
    // Promise.all never resolves (→ the app never hydrates, no error).
    let element = namespace_value(rt, "currentModuleEl")?;
    namespace_call(rt, "setCurrentScript", &[HostArg::Value(element)])?;
    let evaluation = rt.mod_evaluate(id);
    if crate::shim_bindings::pending(rt) {
        drop(evaluation);
        namespace_call(rt, "setCurrentScript", &[HostArg::Null])?;
        return Ok(false);
    }
    let ev = evaluation.await;
    namespace_call(rt, "setCurrentScript", &[HostArg::Null])?;
    if let Err(e) = ev {
        eprintln!("module eval error ({spec_str}): {e}");
    }
    Ok(true)
}

// RAII runaway-execution watchdog: terminates the isolate if an op runs past the
// budget, and is cancelled (thread joined) on drop. Replaces the hand-rolled
// done-flag + spawn + join that each one-shot entry point repeats.
#[derive(Default)]
struct ActiveWatchdogs(Vec<std::sync::Weak<std::sync::atomic::AtomicBool>>);

struct Watchdog {
    exceeded: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(all(test, not(turbo_surf_native_proxy)))]
    termination_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Watchdog {
    fn any_active(isolate: &v8::Isolate) -> bool {
        isolate
            .get_slot::<ActiveWatchdogs>()
            .is_some_and(|active| active.0.iter().any(|flag| flag.strong_count() > 0))
    }
    fn start(isolate: &mut v8::Isolate, budget_ms: u64) -> Self {
        Self::start_clock(isolate, budget_ms, None)
    }
    fn until(isolate: &mut v8::Isolate, deadline: std::time::Instant) -> Self {
        Self::start_clock(isolate, 0, Some(deadline))
    }
    fn start_clock(
        isolate: &mut v8::Isolate,
        budget_ms: u64,
        absolute: Option<std::time::Instant>,
    ) -> Self {
        let handle = isolate.thread_safe_handle();
        use std::sync::atomic::Ordering;
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watch = done.clone();
        let exceeded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if isolate.get_slot::<ActiveWatchdogs>().is_none() {
            isolate.set_slot(ActiveWatchdogs::default());
        }
        let active = isolate.get_slot_mut::<ActiveWatchdogs>().unwrap();
        active.0.retain(|flag| flag.strong_count() > 0);
        active.0.push(std::sync::Arc::downgrade(&done));
        let timed_out = exceeded.clone();
        #[cfg(all(test, not(turbo_surf_native_proxy)))]
        let termination_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(all(test, not(turbo_surf_native_proxy)))]
        let requested = termination_requested.clone();
        let thread = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while !watch.load(Ordering::Relaxed) {
                if absolute.map_or_else(
                    || start.elapsed() >= std::time::Duration::from_millis(budget_ms),
                    |deadline| std::time::Instant::now() >= deadline,
                ) {
                    timed_out.store(true, Ordering::Relaxed);
                    // Nested native callbacks can clear V8's termination state.
                    // Keep the deadline enforced until the owner joins this guard.
                    handle.terminate_execution();
                    #[cfg(all(test, not(turbo_surf_native_proxy)))]
                    requested.store(true, Ordering::Release);
                }
                std::thread::park_timeout(std::time::Duration::from_millis(2));
            }
        });
        Watchdog {
            exceeded,
            #[cfg(all(test, not(turbo_surf_native_proxy)))]
            termination_requested,
            done,
            thread: Some(thread),
        }
    }
}
impl Drop for Watchdog {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod watchdog_cancellation_tests {
    use super::Watchdog;
    use std::sync::{atomic::AtomicBool, mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn dropping_watchdog_wakes_its_waiting_thread() {
        let (ready_tx, ready_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            std::thread::park_timeout(Duration::from_secs(10));
        });
        ready_rx.recv().unwrap();
        let waiting = worker.thread().clone();
        let watchdog = Watchdog {
            exceeded: Arc::new(AtomicBool::new(false)),
            #[cfg(not(turbo_surf_native_proxy))]
            termination_requested: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(false)),
            thread: Some(worker),
        };
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let cancel = std::thread::spawn(move || {
            drop(watchdog);
            cancel_tx.send(()).unwrap();
        });
        let result = cancel_rx.recv_timeout(Duration::from_secs(1));
        // Release only our worker even when the assertion fails.
        waiting.unpark();
        cancel.join().unwrap();
        result.expect("dropping a completed watchdog must wake its deadline wait");
    }
}

#[path = "runtime/execution_budget.rs"]
mod execution_budget;
use execution_budget::PollExecutionBudget;
#[path = "runtime/async_entry_budget.rs"]
mod async_entry_budget;
#[path = "runtime/target_quiescence.rs"]
mod target_quiescence;
use async_entry_budget::AsyncEntryBudget;

// The V8 watchdog interrupts synchronous work; an opted-in async deadline also
// wakes a session awaiting a timer or native I/O beyond that same budget.
async fn with_async_execution_budget<T>(
    enforce_deadline: bool,
    budget_ms: u64,
    exceeded: &std::sync::atomic::AtomicBool,
    future: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if !enforce_deadline {
        return future.await;
    }
    match tokio::time::timeout(std::time::Duration::from_millis(budget_ms), future).await {
        Ok(result) => result,
        Err(_) => {
            exceeded.store(true, std::sync::atomic::Ordering::Relaxed);
            Err(format!("render budget exceeded ({budget_ms}ms)"))
        }
    }
}

// Drive the event loop to quiescence: drain async ops (microtasks + fetches), fire any
// queued virtual timers (React's scheduler posts work through them), and repeat until
// nothing is pending. Used after an interaction event re-enters the running app (the
// handler may setState → schedule a re-render → fetch → schedule more).
async fn drain_to_quiescence(rt: &mut JsRuntime) -> Result<(), String> {
    drain_to_quiescence_with_scripts(rt, true).await
}

async fn drain_to_quiescence_with_scripts(
    rt: &mut JsRuntime,
    execute_document_scripts: bool,
) -> Result<(), String> {
    if crate::shim_bindings::pending(rt) {
        return drain_event_loop(rt).await;
    }
    // Fresh virtual-time window for this interaction so its transitions (e.g. a closing
    // MUI modal's Fade-exit timer) fire + complete even when the clock is already large.
    namespace_call(rt, "resetTimerBudget", &[])?;
    const MAX_ROUNDS: usize = 500;
    // Stop early once the visible tree has been STABLE for this many rounds even though
    // timers keep firing: a real app's analytics/idle-scheduler never stops posting
    // timers, so "no timers queued" alone never holds — wait for the DOM to settle.
    const STABLE_ROUNDS: usize = 6;
    let mut stable = 0usize;
    let mut last_sig = String::new();
    for _ in 0..MAX_ROUNDS {
        tokio::task::yield_now().await;
        let turn = quiescence_pump_scripts(rt, execute_document_scripts).await?;
        if turn.host_reply {
            return Ok(());
        }
        let state = sample_quiescence_state(rt, turn)?;
        if !state.still && !state.fired_any && !state.awaiting_async {
            break; // genuinely idle
        }
        // A request is outstanding: keep pumping (don't let the stable-DOM early-out
        // fire) so the response's re-render — a modal close, a redirect — lands.
        if state.awaiting_async {
            stable = 0;
            continue;
        }
        if state.sig == last_sig {
            stable += 1;
            if stable >= STABLE_ROUNDS {
                break; // render settled; remaining timers are background churn
            }
        } else {
            stable = 0;
            last_sig = state.sig;
        }
    }
    Ok(())
}

/// One round's forward progress: run newly-injected classic + module scripts
/// (when `execute_document_scripts` is set — the interaction path's safety
/// valve), drain the event loop, fire any due Window timers, then drain again.
/// Returns actual Window timer activity and remaining selected native work.
async fn quiescence_pump_scripts(
    rt: &mut JsRuntime,
    execute_document_scripts: bool,
) -> Result<async_owner::QuiescenceTurn, String> {
    // RUN any newly-injected <script>s, then drain. An interaction can pull a chunk at
    // runtime — Next's `dynamic(() => import('…'))` (lazy modals: AddVacationTimeModal,
    // etc.) appends a <script src> when the component first renders. Without running it
    // the chunk never executes, the import() promise never resolves, and the modal never
    // appears. Native script flags and mutation admission prevent repeat execution.
    if execute_document_scripts {
        hydrate_pass(rt)?;
    }
    let first = drain_quiescence_turn(rt, true).await?;
    if first.host_reply {
        return Ok(first);
    }
    tokio::task::yield_now().await;
    if execute_document_scripts {
        let base = rt.op_state().borrow().borrow::<Base>().0.clone();
        drain_module_scripts(rt, &base).await?;
    }
    let allowance = 2000u32
        .checked_sub(first.fired)
        .ok_or("Quiescence timer turn exceeded its native allowance")?;
    let mut rest = run_quiescence_timers(rt, allowance).await?;
    rest.fired += first.fired;
    Ok(rest)
}

async fn run_quiescence_timers(
    rt: &mut JsRuntime,
    allowance: u32,
) -> Result<async_owner::QuiescenceTurn, String> {
    let first = drain_quiescence_turn(rt, false).await?;
    if first.host_reply {
        return Ok(first);
    }
    // Reuse each timer's authenticated selection for native task interleaving,
    // rather than polling the complete VM between otherwise empty callbacks.
    let mut fired = 0;
    for _ in 0..allowance {
        let turn = run_window_timer_tasks(rt, 1, true)?;
        fired += turn.fired;
        if turn.host_reply {
            return Ok(async_owner::QuiescenceTurn { fired, ..turn });
        }
        if turn.fired == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    let mut last = drain_quiescence_turn(rt, false).await?;
    last.fired += fired;
    Ok(last)
}

async fn drain_quiescence_turn(
    rt: &mut JsRuntime,
    timers: bool,
) -> Result<async_owner::QuiescenceTurn, String> {
    if !async_owner::enabled(rt) {
        drain_event_loop(rt).await?;
        return Ok(async_owner::QuiescenceTurn::default());
    }
    let root = auxiliary_pages::event_log(&rt.op_state().borrow())
        .root()
        .ok_or("Native quiescence root is unavailable")?
        .parse::<u64>()
        .map_err(|_| "Native quiescence root is invalid")?;
    async_owner::quiescence_turn(rt, root, timers).await
}

/// Observed state at the end of one quiescence round: whether JS still has
/// work queued, whether this round's Window timers fired, whether a fetch is
/// outstanding, and the DOM signature used to detect render settling.
struct QuiescenceSample {
    still: bool,
    fired_any: bool,
    awaiting_async: bool,
    sig: String,
}

/// Call the namespace predicates `pendingWork` / `domSig` / `pendingFetchCount`
/// and fold them (together with the pump's fired-timer count) into a
/// [`QuiescenceSample`].
fn sample_quiescence_state(
    rt: &mut JsRuntime,
    turn: async_owner::QuiescenceTurn,
) -> Result<QuiescenceSample, String> {
    let pending = namespace_call(rt, "pendingWork", &[])?;
    let fetches = namespace_call(rt, "pendingFetchCount", &[])?;
    let still = read_string(rt, pending)? == "1";
    let awaiting_async = turn.busy || read_string(rt, fetches)? != "0";
    // Idle rounds stop immediately; selected native work and in-flight fetches
    // reset stability regardless of DOM state. Neither path uses the potentially expensive control scan.
    let sig = if (still || turn.fired != 0) && !awaiting_async {
        let sig_v = namespace_call(rt, "domSig", &[])?;
        read_string(rt, sig_v)?
    } else {
        String::new()
    };
    Ok(QuiescenceSample {
        still,
        fired_any: turn.fired != 0,
        awaiting_async,
        sig,
    })
}

/// Stable host lifecycle labels; page scripts cannot replace these diagnostics.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HydrationPhase {
    #[default]
    DocumentLoading,
    InitScript,
    ParserAndDeferredScripts,
    ModuleScripts,
    DocumentInteractive,
    LoadResources,
    DocumentComplete,
    PostLoadHydration,
    PostLoadQuiescence,
    Complete,
}

/// Last host lifecycle gate entered, retained even when guest execution is interrupted.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HydrationProgress {
    pub phase: HydrationPhase,
    pub completed_pumps: usize,
}

fn hydration_phase(rt: &mut JsRuntime, phase: HydrationPhase) {
    let state = rt.op_state();
    let mut state = state.borrow_mut();
    if let Some(progress) = state.try_borrow_mut::<HydrationProgress>() {
        progress.phase = phase;
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HydrationDiagnostics {
    pub budget_exceeded: bool,
    pub progress: HydrationProgress,
    pub open_error: Option<String>,
    pub unsupported_csp: Vec<String>,
    pub unsupported_capabilities: Vec<String>,
}

/// A LIVE page: a persistent [`JsRuntime`] whose hydrated DOM + running JS (React, the
/// app's closures, its delegated event listeners) stay ALIVE across operations. Unlike
/// the one-shot `render_*`/`render_hydrate` paths — which serialize the DOM to a string
/// and `reset()` the binding after each call, destroying the running app — a session
/// keeps the app mounted so interactions dispatch REAL DOM events into it and the
/// re-render is observable. This is the browserless analog of a Playwright page.
///
/// The V8 isolate + the binding's thread-local DOM are NOT `Send`: a session must be
/// created and driven from a single owning thread (the napi layer pins one thread per
/// session). `close()` (or drop) resets the binding while the isolate is still alive.
pub struct PageSession {
    favicon_task: std::cell::RefCell<Option<turbo_surf_page::favicon::IconTask>>,
    favicon_urls: Vec<String>,
    favicon_generation: Option<u64>,
    favicon_skip_generation: Option<u64>,
    favicon_user_agent: String,
    driver_snapshot: Option<driver_sync::Snapshot>,
    driver_cookies: Option<String>,
    script_inventory: Option<crate::script_inventory::ScriptInventory>,
    navigation_count: u64,
    rt: OwnedRuntime,
    hydration_diagnostics: HydrationDiagnostics,
    budget_ms: u64,
    options: PageSessionOptions,
    closed: bool,
}

impl PageSession {
    /// Fetch icons for subsequent document navigations.
    pub fn enable_future_favicon_fetches(&mut self) {
        if !self.options.fetch_favicons {
            self.favicon_skip_generation = Some(self.navigation_snapshot().0);
        }
        self.options.fetch_favicons = true;
    }

    fn reap_favicon(&self) {
        let mut task = self.favicon_task.borrow_mut();
        if task
            .as_ref()
            .is_some_and(turbo_surf_page::favicon::IconTask::finished)
        {
            if let Some(jar) = task.take().and_then(|mut icon| icon.try_finish()) {
                let state = self.rt.op_state();
                let jar_store = state.borrow().borrow::<Jar>().clone();
                jar_store.borrow_mut().merge_request_changes(jar);
            }
        }
    }

    fn schedule_favicon(&mut self) {
        if !self.options.fetch_favicons || self.closed {
            return;
        }
        let (generation, url, _) = self.navigation_snapshot();
        if self.favicon_skip_generation == Some(generation) {
            return;
        }
        self.reap_favicon();
        let Ok(html) = self.serialize_checked() else {
            return;
        };
        let [width, height] = self.options.viewport.unwrap_or([1280, 800]);
        let urls = turbo_surf_page::favicon::candidates(&html, &url, |media| {
            crate::favicon_media_matches(media, width, height).unwrap_or(false)
        });
        if self.favicon_generation == Some(generation) && urls == self.favicon_urls {
            return;
        }
        *self.favicon_task.borrow_mut() = None;
        self.favicon_urls = urls.clone();
        self.favicon_generation = Some(generation);
        let candidates = urls
            .into_iter()
            .take(16)
            .map(|url| (url, turbo_surf_core::fingerprint::default_profile()))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }
        let state = self.rt.op_state();
        let state = state.borrow();
        let jar_store = state.borrow::<Jar>().clone();
        let storage = state.borrow::<BrowserStorage>().clone();
        let mut headers = std::collections::BTreeMap::new();
        if !self.favicon_user_agent.is_empty() {
            headers.insert("user-agent".to_owned(), self.favicon_user_agent.clone());
        }
        let request = turbo_surf_page::favicon::IconRequest {
            document: url,
            candidates,
            headers,
            jar: jar_store.borrow().fork_for_request(),
            hints: state.borrow::<ClientHints>().clone(),
            cache: storage.http_cache(),
            response_headers: state.borrow::<ResponseHeaders>().0.clone(),
            response_effects: storage.response_storage_effects(),
        };
        *self.favicon_task.borrow_mut() = Some(turbo_surf_page::favicon::start(request));
    }

    /// Build the runtime, install + hydrate the page to quiescence, and KEEP IT ALIVE.
    pub async fn open(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
    ) -> Result<Self, String> {
        Self::open_with_init_script(html, base, cookies, ua, budget_ms, "").await
    }

    /// Like [`Self::open`], with a script run after environment installation and before
    /// any page script. Intended for diagnostic instrumentation; no hook runs by default.
    pub async fn open_with_init_script(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
    ) -> Result<Self, String> {
        Self::open_with_request_state(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            ClientHints::default(),
        )
        .await
    }

    /// Open with the session's shared HTTP client-hint negotiation state. This must
    /// be supplied before hydration, because initial page scripts can fetch resources.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_request_state(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
    ) -> Result<Self, String> {
        Self::open_with_response_headers(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            &[],
        )
        .await
    }

    /// Hydrate the actual HTML with the native response headers that delivered it.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_response_headers(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
    ) -> Result<Self, String> {
        Self::open_with_browsing_state(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            BrowserStorage::default(),
        )
        .await
    }

    /// Open with persistent private storage and the response policy for this document.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_browsing_state(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
    ) -> Result<Self, String> {
        Self::open_with_document_response(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            crate::DocumentResponseMetadata::default(),
        )
        .await
    }

    /// Open with the status and selected referrer of the actual host navigation.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
    ) -> Result<Self, String> {
        Self::open_with_document_response_and_activation(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            None,
        )
        .await
    }

    /// Seed same-origin sticky activation before any destination scripts execute.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_activation(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
    ) -> Result<Self, String> {
        Self::open_with_document_response_and_options(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            PageSessionOptions::default(),
        )
        .await
    }

    /// Install host scheduling policy before hydration. Existing constructors retain virtual time.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_options(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
    ) -> Result<Self, String> {
        Self::open_with_document_response_and_host_services(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            options,
            "",
            None,
        )
        .await
    }

    /// Install private driver bindings separately from guest-global init scripts.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_host_script(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
        engine_init_script: &str,
    ) -> Result<Self, String> {
        Self::open_with_document_response_and_host_services(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            options,
            engine_init_script,
            None,
        )
        .await
    }

    /// Install a stable host event queue before initial document hydration.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_event_log(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
        event_log: Option<crate::NetworkEventLog>,
    ) -> Result<Self, String> {
        Self::open_with_document_response_and_host_services(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            options,
            "",
            event_log,
        )
        .await
    }

    /// Install private driver services before authored document scripts execute.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_host_services(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
        engine_init_script: &str,
        event_log: Option<crate::NetworkEventLog>,
    ) -> Result<Self, String> {
        if let Some(log) = &event_log {
            log.retain_host_bodies();
        }
        let mut session = Self::open_with_document_response_unfollowed(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            options,
            engine_init_script,
            event_log,
            AuxiliaryHostServices::default(),
            true,
        )
        .await?;
        session.follow_form_navigation().await?;
        session.schedule_favicon();
        Ok(session)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_with_document_response_and_auxiliary_services(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
        engine_init_script: &str,
        event_log: Option<crate::NetworkEventLog>,
        auxiliary: AuxiliaryHostServices,
    ) -> Result<Self, String> {
        if let Some(log) = &event_log {
            log.retain_host_bodies();
        }
        let mut session = Self::open_with_document_response_unfollowed(
            html,
            base,
            cookies,
            ua,
            budget_ms,
            init_script,
            client_hints,
            response_headers,
            storage,
            response_metadata,
            activation,
            options,
            engine_init_script,
            event_log,
            auxiliary,
            false,
        )
        .await?;
        session.follow_form_navigation().await?;
        session.schedule_favicon();
        Ok(session)
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_with_document_response_unfollowed(
        html: &str,
        base: &str,
        cookies: &str,
        ua: &str,
        budget_ms: u64,
        init_script: &str,
        client_hints: ClientHints,
        response_headers: &[(String, String)],
        storage: BrowserStorage,
        response_metadata: crate::DocumentResponseMetadata,
        activation: Option<NavigationActivationSnapshot>,
        options: PageSessionOptions,
        engine_init_script: &str,
        event_log: Option<crate::NetworkEventLog>,
        auxiliary: AuxiliaryHostServices,
        legacy_frame_bootstrap: bool,
    ) -> Result<Self, String> {
        let options = PageSessionOptions {
            animation_policy: Some(
                options
                    .animation_policy
                    .unwrap_or(storage.animation_policy()),
            ),
            ..options
        };
        crate::live_layout_backend::initialize_system_fonts_async().await?;
        let mut rt = make_runtime_with_storage_and_options(
            base,
            cookies,
            ua,
            client_hints,
            storage,
            options.clone(),
        );
        if let Some(event_log) = event_log {
            if event_log.is_closed() {
                return Err("Page session closed".into());
            }
            let state = rt.op_state();
            let mut state = state.borrow_mut();
            state.put(event_log.own_world());
            state.put(event_log);
        }
        rt.op_state()
            .borrow_mut()
            .put(initial_document_images::PromotionImages::new(
                auxiliary.initial_images,
            ));
        rt.op_state()
            .borrow_mut()
            .borrow_mut::<auxiliary_pages::Pages>()
            .enabled = true;
        {
            let state = rt.op_state();
            let mut state = state.borrow_mut();
            let pages = state.borrow_mut::<auxiliary_pages::Pages>();
            pages.bootstrap = auxiliary.bootstrap;
            pages.legacy_frame_bootstrap = legacy_frame_bootstrap;
            pages.root_bootstrap = if legacy_frame_bootstrap {
                auxiliary_pages::AuxiliaryBootstrap {
                    init_script: init_script.to_owned(),
                    engine_init_script: engine_init_script.to_owned(),
                }
            } else {
                auxiliary.root_bootstrap
            };
            pages.root_history = auxiliary.root_history;
            pages.history_log = auxiliary.history_log;
            pages.events = auxiliary.events;
            pages.policy = auxiliary.policy;
            pages.events.set_limit(auxiliary.policy.max_event_rows);
        }
        {
            let _activation = rt.activation_key().enter();
            deno_core::scope!(scope, rt);
            let context = scope.get_current_context();
            if !turbo_dom_browser_env::host_internals::is_auxiliary_window_context(scope, context) {
                let state = JsRuntime::op_state_from(scope);
                let mut state = state.borrow_mut();
                let pages = state.borrow_mut::<auxiliary_pages::Pages>();
                pages.enabled = false;
                pages
                    .events
                    .set_capability(AuxiliaryCapability::Unsupported {
                        reason: "The active root does not use the producer native Window template"
                            .into(),
                    });
            }
        }
        user_activation::seed(&mut rt, base, activation);
        let mut script_inventory = std::env::var_os("TURBO_SURF_JS_TRACE")
            .map(|root| {
                crate::script_inventory::ScriptInventory::start(
                    &mut rt,
                    std::path::Path::new(&root),
                )
            })
            .transpose()?;
        rt.op_state()
            .borrow_mut()
            .borrow_mut::<FrameContexts>()
            .init_script = init_script.to_owned();
        rt.op_state()
            .borrow_mut()
            .borrow_mut::<FrameContexts>()
            .engine_init_script = engine_init_script.to_owned();
        rt.op_state().borrow_mut().put(response_metadata);
        rt.op_state().borrow_mut().borrow_mut::<ResponseHeaders>().0 = response_headers.to_vec();
        {
            let _activation = rt.activation_key().enter();
            private_infrastructure::prepare(&mut rt, html, base)?;
        }
        let enforce_initial_deadline = options.window_timer_mode == WindowTimerMode::RealTime
            || options.initial_hydration_budget_ms.is_some();
        let initial_budget_ms = options
            .initial_hydration_budget_ms
            .map_or(budget_ms, |limit| limit.min(budget_ms));
        let initial_goal = options.initial_hydration_goal;
        let caller_deadline = options.initial_hydration_deadline;
        initial_hydration::begin(
            &mut rt,
            initial_goal,
            options.initial_hydration_deadline,
            options.initial_hydration_budget_ms,
        )?;
        let options = PageSessionOptions {
            initial_hydration_budget_ms: None,
            initial_cursor: None,
            initial_hydration_goal: InitialHydrationGoal::Quiescent,
            initial_hydration_deadline: None,
            ..options
        };
        rt.op_state().borrow_mut().put(HydrationProgress::default());
        let execution = AsyncEntryBudget::new(rt.v8_isolate(), initial_budget_ms, caller_deadline);
        rt.park();
        let key = rt.activation_key();
        let result = execution
            .run(
                enforce_initial_deadline,
                key.during(hydrate_installed_document(
                    &mut rt,
                    base,
                    init_script,
                    initial_goal,
                )),
            )
            .await;
        let outcome = execution.finish();
        if let Some(inventory) = &mut script_inventory {
            let _activation = key.enter();
            inventory.stop_profile();
            inventory.flush();
        }
        let budget_exceeded = outcome.exceeded;
        let progress = rt.op_state().borrow().borrow::<HydrationProgress>().clone();
        let unsupported_csp = {
            let _activation = rt.activation_key().enter();
            let context = private_infrastructure::context(&mut rt)?;
            let scope = std::pin::pin!(v8::HandleScope::new(rt.v8_isolate()));
            let scope = &mut scope.init();
            let context = v8::Local::new(scope, context);
            context
                .get_slot::<CspHandle>()
                .map_or_else(Vec::new, |handle| handle.policy.borrow().unsupported())
        };
        match result {
            Ok(_) => Ok(PageSession {
                favicon_task: std::cell::RefCell::new(None),
                favicon_urls: Vec::new(),
                favicon_generation: None,
                favicon_skip_generation: None,
                favicon_user_agent: ua.to_owned(),
                driver_snapshot: None,
                driver_cookies: None,
                script_inventory,
                navigation_count: 0,
                rt,
                hydration_diagnostics: HydrationDiagnostics {
                    budget_exceeded,
                    progress,
                    open_error: budget_exceeded.then(|| {
                        outcome.error(format!(
                            "Hydration exceeded its {initial_budget_ms}ms execution budget"
                        ))
                    }),
                    unsupported_csp,
                    unsupported_capabilities: vec![
                        "SharedWorker execution".into(),
                        "ServiceWorker registration and interception".into(),
                    ],
                },
                budget_ms,
                options,
                closed: false,
            }),
            // Best-effort on a budget-exceed: a dev-mode SPA whose hydration never reaches
            // idle still produced a partial DOM and a live app. Clear the terminate state
            // (so later `eval`s run) and KEEP the session alive — discarding it would lose
            // the partial render and force the caller back to the static HTML. Genuine
            // non-budget errors (install/parse) still fail the open.
            Err(e) if budget_exceeded || rt.v8_isolate().is_execution_terminating() => {
                rt.v8_isolate().cancel_terminate_execution();
                auxiliary_navigation::retire_interrupted_frames(&mut rt);
                Ok(PageSession {
                    favicon_task: std::cell::RefCell::new(None),
                    favicon_urls: Vec::new(),
                    favicon_generation: None,
                    favicon_skip_generation: None,
                    favicon_user_agent: ua.to_owned(),
                    driver_snapshot: None,
                    driver_cookies: None,
                    script_inventory,
                    navigation_count: 0,
                    rt,
                    hydration_diagnostics: HydrationDiagnostics {
                        budget_exceeded,
                        progress,
                        open_error: Some(outcome.error(if budget_exceeded {
                            format!("render budget exceeded ({initial_budget_ms}ms): {e}")
                        } else {
                            e
                        })),
                        unsupported_csp,
                        unsupported_capabilities: vec![
                            "SharedWorker execution".into(),
                            "ServiceWorker registration and interception".into(),
                        ],
                    },
                    budget_ms,
                    options,
                    closed: false,
                })
            }
            Err(e) => {
                let _activation = rt.activation_key().enter();
                crate::browser_env::reset_isolate(rt.v8_isolate());
                Err(e)
            }
        }
    }

    /// Resize the trusted layout viewport without replacing the active document.
    pub async fn set_viewport(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.closed {
            return Err("page session is closed".into());
        }
        {
            let _activation = self.rt.activation_key().enter();
            let selected = private_infrastructure::context(&mut self.rt)?;
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, selected);
            let scope = &mut v8::ContextScope::new(scope, context);
            crate::live_layout_backend::set_viewport(scope, width, height)?;
        }
        self.options.viewport = Some([width, height]);
        self.eval_engine("").await.map(|_| ())
    }

    /// Committed IndexedDB summary (#566): database names/versions, their
    /// object-store names and an approximate per-store record count. Read-only;
    /// never advances timers, network work or navigation. An empty array when
    /// the session holds no databases.
    pub fn indexeddb_summary(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        indexeddb_store::summary(&mut self.rt)
    }

    /// Read the live realm without advancing timers, network work or navigation.
    /// Driver-only scripts return a JSON value synchronously under the session budget.
    pub fn read_engine(&mut self, script: &str) -> Result<String, String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        let _activation = self.rt.activation_key().enter();
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let result = execute_engine_script(&mut self.rt, script).and_then(|value| {
            let promise = {
                deno_core::scope!(scope, self.rt);
                v8::Local::new(scope, &value).is_promise()
            };
            if promise {
                Err("Engine read must return a synchronous value".into())
            } else {
                read_json(&mut self.rt, value)
            }
        });
        let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let result = if exceeded {
            Err("Engine read exceeded the session execution budget".into())
        } else {
            result
        };
        self.finish_history_command(result)
    }

    /// Run `script` in the LIVE isolate, then drain the event loop to quiescence so any
    /// work the script triggered (event handlers, re-render, fetch) completes. Returns
    /// `String(globalThis.__RESULT || '')` — scripts that need to return a value stash
    /// it there.
    pub async fn eval(&mut self, script: &str) -> Result<String, String> {
        self.eval_in(script, false).await
    }

    /// [`Self::eval`] for an embedder (driver) script that needs the engine namespace:
    /// `script` runs as a function body whose `__tsNs` parameter is the main realm's
    /// namespace (turbo-dom#222), which page script cannot reach.
    pub async fn eval_engine(&mut self, script: &str) -> Result<String, String> {
        self.eval_in(script, true).await
    }

    /// Collect a driver result without recursively resuming document hydration.
    /// One bounded event-loop turn keeps native IO and due guest tasks moving.
    pub async fn collect_engine(&mut self, script: &str) -> Result<String, String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        let key = self.rt.activation_key();
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let result = key
            .during(async {
                execute_engine_script(&mut self.rt, script)?;
                // Capture before guest tasks run: a page must not overwrite a collected reply.
                let value = private_infrastructure::execute(
                    &mut self.rt,
                    "String(globalThis.__RESULT == null ? '' : globalThis.__RESULT)",
                )
                .map_err(|error| error.to_string())?;
                let result = read_string(&mut self.rt, value)?;
                poll_driver_turn(&mut self.rt).await?;
                Ok(result)
            })
            .await;
        let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let result = if exceeded {
            Err("Driver collection exceeded the session execution budget".into())
        } else {
            result
        };
        self.finish_history_command(result)
    }

    async fn eval_in(&mut self, script: &str, engine: bool) -> Result<String, String> {
        {
            let _activation = self.rt.activation_key().enter();
            let _guest = private_infrastructure::context(&mut self.rt)?;
        }
        // The private runtime's initial guest root is auxiliary too. Its native
        // identity selects the realm, but does not replace the session eval contract.
        let result = if private_infrastructure::enabled(&self.rt) {
            let key = self.rt.activation_key();
            key.during(self.eval_active(script, engine)).await
        } else if let Some(target) = self.replaced_root_target() {
            self.eval_replaced_root(target, script, engine).await
        } else {
            let key = self.rt.activation_key();
            key.during(self.eval_active(script, engine)).await
        };
        self.publish_auxiliary_state();
        if result
            .as_ref()
            .is_err_and(|error| error == "Execution interrupted by the session execution budget")
        {
            return result;
        }
        self.follow_form_navigation().await?;
        self.publish_auxiliary_state();
        result
    }

    async fn eval_replaced_root(
        &mut self,
        target: u64,
        script: &str,
        engine: bool,
    ) -> Result<String, String> {
        if engine {
            return self.eval_target_engine(target, script, false).await;
        }
        let source =
            format!("{script}\n;String(globalThis.__RESULT == null ? '' : globalThis.__RESULT)");
        let result = self
            .eval_target_expression(target, &source, false, false)
            .await?;
        self.eval_target_expression(target, "__tsNs.hydrate(300,200000,true)", true, false)
            .await?;
        Ok(result)
    }

    async fn eval_active(&mut self, script: &str, engine: bool) -> Result<String, String> {
        const READ: &str = "String(globalThis.__RESULT == null ? '' : globalThis.__RESULT)";
        let budget = self.budget_ms;
        let execution = PollExecutionBudget::new(self.rt.v8_isolate(), budget);
        let deadline_exceeded = std::sync::atomic::AtomicBool::new(false);
        let drained = {
            with_async_execution_budget(
                true,
                budget,
                &deadline_exceeded,
                execution.run(async {
                    if engine {
                        execute_engine_script(&mut self.rt, script)?;
                    } else {
                        private_infrastructure::execute(&mut self.rt, script)?;
                    }
                    let base = self.rt.op_state().borrow().borrow::<Base>().0.clone();
                    resume_host_hydration(&mut self.rt, &base).await?;
                    drain_to_quiescence(&mut self.rt).await
                }),
            )
            .await
        };
        let interrupted = execution.interrupted();
        let exceeded = interrupted
            || execution.expired()
            || deadline_exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(execution);
        // Stop only between healthy task turns. A hard guest interruption cannot
        // promise usable framework state; aggregate expiry retains reached state.
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        self.hydration_diagnostics.progress = self
            .rt
            .op_state()
            .borrow()
            .borrow::<HydrationProgress>()
            .clone();
        let history = self.finish_history_command(Ok(()));
        if interrupted {
            return Err("Execution interrupted by the session execution budget".into());
        }
        if let Err(error) = history {
            return Err(drained.err().unwrap_or(error));
        }
        let result = match drained {
            Err(e) if !exceeded && !(e.contains("terminat") || e.contains("execution")) => Err(e),
            _ => private_infrastructure::execute(&mut self.rt, READ)
                .map_err(|e| budget_msg(&e, budget))
                .and_then(|g| read_string(&mut self.rt, g)),
        };
        self.finish_history_command(result)
    }

    /// Evaluate an expression and await its own result without a page-global result slot.
    /// Background page work does not postpone a completed collector Promise.
    pub async fn eval_expression(&mut self, expression: &str) -> Result<String, String> {
        self.eval_expression_result(expression, false, false).await
    }

    /// Await a collector and serialize its actual value with V8's intrinsic JSON.
    pub async fn eval_json_expression(&mut self, expression: &str) -> Result<String, String> {
        self.eval_expression_result(expression, true, false).await
    }

    /// [`Self::eval_expression`] with the engine namespace bound to `__tsNs`.
    pub async fn eval_engine_expression(&mut self, expression: &str) -> Result<String, String> {
        self.eval_expression_result(expression, false, true).await
    }

    /// [`Self::eval_json_expression`] with the engine namespace bound to `__tsNs`.
    pub async fn eval_engine_json_expression(
        &mut self,
        expression: &str,
    ) -> Result<String, String> {
        self.eval_expression_result(expression, true, true).await
    }

    async fn eval_expression_result(
        &mut self,
        expression: &str,
        json: bool,
        engine: bool,
    ) -> Result<String, String> {
        {
            let _activation = self.rt.activation_key().enter();
            let _guest = private_infrastructure::context(&mut self.rt)?;
        }
        let result = if let Some(target) = self.replaced_root_target() {
            self.eval_target_expression(target, expression, engine, json)
                .await
        } else {
            let key = self.rt.activation_key();
            key.during(self.eval_expression_active(expression, json, engine))
                .await
        };
        self.publish_auxiliary_state();
        if result
            .as_ref()
            .is_err_and(|error| error == "Execution interrupted by the session execution budget")
        {
            return result;
        }
        self.follow_form_navigation().await?;
        self.publish_auxiliary_state();
        result
    }

    async fn eval_expression_active(
        &mut self,
        expression: &str,
        json: bool,
        engine: bool,
    ) -> Result<String, String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        let execution = PollExecutionBudget::new(self.rt.v8_isolate(), self.budget_ms);
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(self.budget_ms),
            execution.run(async {
                let value = if engine {
                    let body = format!(
                        "return (\n{}\n)",
                        expression.trim_end().trim_end_matches(';')
                    );
                    execute_engine_script(&mut self.rt, &body)?
                } else {
                    self.rt
                        .execute_script("<session-expression>", expression.to_owned())
                        .map_err(|error| error.to_string())?
                };
                let completion = self.rt.resolve(value.clone());
                namespace_call(&mut self.rt, "resetTimerBudget", &[])?;
                drain_event_loop_until_completion(&mut self.rt, None, Some(&value)).await?;
                let value = self
                    .rt
                    .with_event_loop_promise(completion, Default::default())
                    .await
                    .map_err(|error| error.to_string())?;
                if json {
                    read_json(&mut self.rt, value)
                } else {
                    read_string(&mut self.rt, value)
                }
            }),
        )
        .await;
        let interrupted = execution.interrupted();
        let expired = execution.expired();
        drop(execution);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let result = if interrupted {
            Err("Execution interrupted by the session execution budget".into())
        } else if expired {
            Err("Expression exceeded the session execution budget".into())
        } else {
            result.unwrap_or_else(|_| {
                Err("Expression exceeded the session execution budget".to_owned())
            })
        };
        let result = self.finish_history_command(result);
        if interrupted {
            Err("Execution interrupted by the session execution budget".into())
        } else {
            result
        }
    }

    /// Deliver embedder input through a private native dispatch capability.
    /// Guest dispatchEvent still creates untrusted input; this entry point is
    /// available only to the Rust session owner. Supports the harness step schema.
    pub async fn input(&mut self, steps: &serde_json::Value) -> Result<(), String> {
        let key = self.rt.activation_key();
        let result = key.during(self.input_active(steps)).await;
        self.publish_auxiliary_state();
        if result
            .as_ref()
            .is_err_and(|error| error == "Execution interrupted by the session execution budget")
        {
            return result;
        }
        self.follow_form_navigation().await?;
        self.publish_auxiliary_state();
        self.schedule_favicon();
        result
    }

    async fn input_active(&mut self, steps: &serde_json::Value) -> Result<(), String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        // Cancellation belongs to this operation's document, even if navigation replaces it.
        let selected = private_infrastructure::context(&mut self.rt)?;
        self.input_selected(steps, selected).await
    }

    async fn input_selected(
        &mut self,
        steps: &serde_json::Value,
        selected: v8::Global<v8::Context>,
    ) -> Result<(), String> {
        keyboard_modifiers::validated_steps(steps)?;
        let resolved_steps = keyboard_commands::validated_steps(steps)?;
        let admitted_steps = mouse_commands::validated_steps(&resolved_steps)?;
        let steps = &admitted_steps;
        let owner = {
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, &selected);
            auxiliary_pages::top_level_identity(scope, context)
                .map(|id| id.0)
                .ok_or("Input document Page owner is unavailable")?
        };
        let run = input_runs::begin(&mut self.rt, &selected, owner, self.budget_ms)?;
        let execution = AsyncEntryBudget::new(self.rt.v8_isolate(), self.budget_ms, None);
        let result = execution
            .run(
                true,
                Box::pin(async {
                    let promise = {
                        deno_core::scope!(scope, self.rt);
                        let context = v8::Local::new(scope, &selected);
                        let scope = &mut v8::ContextScope::new(scope, context);
                        let callback = v8::Local::new(scope, &run.callback);
                        let arguments = deno_core::serde_v8::to_v8(scope, steps)
                            .map_err(|error| error.to_string())?;
                        let receiver = v8::undefined(scope).into();
                        let result = async_owner::with_document(scope, context, |scope| {
                            callback.call(scope, receiver, &[arguments])
                        })?
                        .ok_or("Host input dispatch failed")?;
                        v8::Global::new(scope, result)
                    };
                    if execution.interrupted() {
                        return Err("Host input exceeded the session execution budget".into());
                    }
                    let completion = self.rt.resolve(promise.clone());
                    {
                        deno_core::scope!(scope, self.rt);
                        let context = v8::Local::new(scope, &selected);
                        let scope = &mut v8::ContextScope::new(scope, context);
                        call_frame_helper(scope, "resetTimerBudget", &[])
                            .ok_or("Input timer budget unavailable")?;
                    }
                    drain_event_loop_until_completion_for(
                        &mut self.rt,
                        None,
                        Some(&promise),
                        Some(owner),
                    )
                    .await?;
                    self.rt
                        .with_event_loop_promise(completion, Default::default())
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }),
            )
            .await;
        let outcome = execution.finish();
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let result = if outcome.exceeded {
            Err(outcome.error("Host input exceeded the session execution budget".into()))
        } else {
            result
        };
        let result = match self.finish_history_command(Ok(())) {
            Ok(()) => result,
            Err(error) => result.and(Err(error)),
        };
        input_runs::finish(&mut self.rt, run.key, result.is_err());
        let result = self.finish_history_command(result);
        if outcome.interrupted {
            Err(outcome.error("Host input exceeded the session execution budget".into()))
        } else {
            result
        }
    }

    /// Host-only retention diagnostics; never installed on the guest global.
    #[doc(hidden)]
    pub fn native_heap_snapshot_for_testing(&mut self) -> Vec<u8> {
        let _activation = self.rt.activation_key().enter();
        let mut snapshot = Vec::new();
        self.rt.v8_isolate().take_heap_snapshot(|chunk| {
            snapshot.extend_from_slice(chunk);
            true
        });
        snapshot
    }

    /// Host-only queued-task diagnostic for native lifecycle contracts.
    /// Wait for native storage tasks without retaining a VM handle in the signal.
    pub fn storage_event_signal(&self) -> crate::StorageEventSignal {
        storage_events::signal(&self.rt.op_state().borrow())
    }

    #[doc(hidden)]
    pub fn pending_storage_events_for_testing(&self) -> usize {
        storage_events::pending(&self.rt.op_state().borrow())
    }

    /// Host-only deterministic collection for native lifecycle contract tests.
    #[doc(hidden)]
    pub fn collect_message_port_garbage_for_testing(&mut self) {
        let _activation = self.rt.activation_key().enter();
        {
            deno_core::scope!(scope, &mut self.rt);
            crate::message_ports::sweep(scope);
        }
        self.rt.v8_isolate().clear_kept_objects();
        self.rt.v8_isolate().low_memory_notification();
        {
            deno_core::scope!(scope, &mut self.rt);
            crate::message_ports::sweep(scope);
            crate::web_streams_backend::sweep(scope);
        }
        crate::browser_env::sweep_collected_documents();
    }

    /// Host-only blob URL store size for the GC soak controls.
    #[doc(hidden)]
    pub fn blob_url_store_size_for_testing(&self) -> usize {
        blob_urls::store_size(&self.rt.op_state().borrow())
    }

    #[doc(hidden)]
    pub fn native_storage_diagnostics_for_testing(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        crate::storage_gc::diagnostics(self.rt.v8_isolate())
    }

    /// Host-only remote handle ownership accounting; never installed on guest globals.
    #[doc(hidden)]
    pub fn remote_handle_diagnostics_for_testing(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        crate::remote_handles::diagnostics(self.rt.v8_isolate())
    }

    /// Native IDB continuation journal; this read never executes a document callback.
    #[doc(hidden)]
    pub fn indexeddb_diagnostics_for_testing(&self) -> serde_json::Value {
        indexeddb_store::diagnostics(&self.rt)
    }

    /// Host-only private frame-boundary admission probe; never installed on a Window.
    #[doc(hidden)]
    pub fn frame_boundary_admission_for_testing(
        &mut self,
        parent_name: Option<&str>,
        window_name: &str,
    ) -> bool {
        let _activation = self.rt.activation_key().enter();
        let root = match private_infrastructure::context(&mut self.rt) {
            Ok(root) => root,
            Err(_) => return false,
        };
        let infrastructure = self.rt.main_context();
        deno_core::scope!(scope, self.rt);
        let root = v8::Local::new(scope, root);
        let scope = &mut v8::ContextScope::new(scope, root);
        let global = root.global(scope);
        let parent = match parent_name {
            None => root,
            Some(name) => {
                let Some(value) = private_boundary::frame_probe::own_value(scope, global, name)
                else {
                    return false;
                };
                let Ok(window) = v8::Local::<v8::Object>::try_from(value) else {
                    return false;
                };
                let Some(context) = window.get_creation_context(scope) else {
                    return false;
                };
                if !window.strict_equals(context.global(scope).into()) {
                    return false;
                }
                context
            }
        };
        let window = if window_name == "@infrastructure" {
            v8::Local::new(scope, infrastructure).global(scope).into()
        } else {
            let Some(value) = private_boundary::frame_probe::own_value(scope, global, window_name)
            else {
                return false;
            };
            value
        };
        private_boundary::frame_probe::admitted(scope, parent, window)
    }

    /// Host-only context registry accounting; never installed on guest globals.
    #[doc(hidden)]
    pub fn context_registry_diagnostics_for_testing(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        let root = private_infrastructure::context(&mut self.rt).ok();
        deno_core::scope!(scope, self.rt);
        let root = root.map(|root| v8::Local::new(scope, root));
        crate::context_ownership::diagnostics(scope, root)
    }

    /// Inject one native replacement-bootstrap failure before guest publication.
    #[doc(hidden)]
    pub fn fail_next_frame_initialization_for_testing(&mut self) {
        let _activation = self.rt.activation_key().enter();
        let context = private_infrastructure::context(&mut self.rt)
            .expect("active document for frame fault injection");
        deno_core::scope!(scope, self.rt);
        v8::Local::new(scope, context).set_slot(Rc::new(FailFrameInitializationForTesting));
    }

    /// Consume the native test fault receipt without publishing guest state.
    #[doc(hidden)]
    pub fn take_frame_initialization_failure_for_testing(&mut self) -> bool {
        let _activation = self.rt.activation_key().enter();
        let context = private_infrastructure::context(&mut self.rt)
            .expect("active document for frame fault receipt");
        deno_core::scope!(scope, self.rt);
        v8::Local::new(scope, context)
            .remove_slot::<FailedFrameInitializationForTesting>()
            .is_some()
    }

    #[doc(hidden)]
    pub fn frame_lifecycle_diagnostics_for_testing(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        let frames = state.borrow::<FrameContexts>();
        let retired = frames
            .contexts
            .iter()
            .filter(|context| {
                v8::Local::new(scope, *context)
                    .get_slot::<FrameRetired>()
                    .is_some()
            })
            .count();
        serde_json::json!({"hostContexts":frames.contexts.len(),"retiredHostContexts":retired,"queuedWindowMessages":frames.messages.len(),"queuedWindowBytes":frames.messages.iter().map(|message|message.data.size_bytes()).sum::<usize>()})
    }

    /// Replace the execution budget of later operations (turbo-surf#47): a test that has
    /// exercised an interruption under a tiny budget checks the session under a generous one.
    #[doc(hidden)]
    pub fn set_execution_budget_for_testing(&mut self, budget_ms: u64) {
        self.budget_ms = budget_ms;
    }
    #[doc(hidden)]
    pub fn set_window_message_limits_for_testing(&mut self, max_messages: usize, max_bytes: usize) {
        self.rt
            .op_state()
            .borrow_mut()
            .borrow_mut::<FrameContexts>()
            .message_limits = WindowMessageLimits {
            max_messages,
            max_bytes,
        };
    }
    #[doc(hidden)]
    pub fn set_message_port_limits_for_testing(&mut self, max_messages: usize, max_bytes: usize) {
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        crate::message_ports::set_limits(scope, max_messages, max_bytes);
    }
    #[doc(hidden)]
    pub fn message_port_diagnostics_for_testing(&mut self) -> serde_json::Value {
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        crate::message_ports::diagnostics(scope)
    }

    /// Release only host-discarded handles while the isolate owns execution.
    pub fn flush_network_disposals(&mut self) {
        let ids = self.network_event_log().take_disposals();
        if ids.is_empty() {
            return;
        }
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        for id in ids {
            crate::remote_handles::dispose(scope, id);
        }
    }

    /// A Send-only host queue; reading it never enters or borrows the isolate.
    pub fn network_event_log(&self) -> crate::NetworkEventLog {
        self.rt.op_state().borrow().borrow::<NetworkLog>().clone()
    }

    /// Host-only response records; page JS cannot read raw opaque resource bodies.
    pub fn drain_network_log(&mut self) -> String {
        let state = self.rt.op_state();
        let mut state = state.borrow_mut();
        fetch_streams::refresh_logs(&mut state);
        state.borrow::<NetworkLog>().drain_snapshot()
    }

    /// Read the opt-in native debugger script inventory (`TURBO_SURF_JS_TRACE`)
    /// captured in this session — per-script loaded/errored/url/source-hash
    /// execution evidence — or `None` when tracing was not enabled (#562). The
    /// on-disk evidence this same inventory flushes on drop is unaffected.
    pub fn script_inventory_snapshot(&mut self) -> Option<serde_json::Value> {
        self.script_inventory
            .as_mut()
            .map(crate::script_inventory::ScriptInventory::captured)
    }

    /// Snapshot the opt-in interface tracer inside each active native child context.
    pub fn frame_interface_snapshots(&mut self) -> Vec<serde_json::Value> {
        let _activation = self.rt.activation_key().enter();
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let contexts = self
            .rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .clone();
        let mut rows = Vec::new();
        for context in contexts {
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, context);
            if context.get_slot::<FrameRetired>().is_some() {
                continue;
            }
            let scope = &mut v8::ContextScope::new(scope, context);
            let scope = std::pin::pin!(v8::TryCatch::new(scope));
            let scope = &mut scope.init();
            let Some(code)=v8::String::new(scope,"JSON.stringify({url:document.URL,interfaces:globalThis[Symbol.for('turbo-surf.interface-trace')]?.snapshot()||null})")else{rows.push(serde_json::json!({"error":"child snapshot budget exceeded"}));break;};
            let name = v8::String::new(scope, "<turbo-cdp-host>").unwrap();
            let origin = v8::ScriptOrigin::new(
                scope,
                name.into(),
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
            let result = v8::Script::compile(scope, code, Some(&origin))
                .and_then(|script| script.run(scope));
            match result {
                Some(value) => match serde_json::from_str(&value.to_rust_string_lossy(scope)) {
                    Ok(row) => rows.push(row),
                    Err(error) => rows.push(serde_json::json!({"error":error.to_string()})),
                },
                None => rows.push(serde_json::json!({"error":"child interface snapshot failed"})),
            }
        }
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        rows
    }

    /// Per-resource timing (#583): each realm's `PerformanceResourceTiming`
    /// buffer (`performance.getEntriesByType('resource')`), every entry tagged
    /// with its owning frame path — the same dotted per-depth `iframe` index
    /// `network_inventory`'s `frame` field and `frame_map` use, so the rows
    /// join. The top realm's path is `""`; each child frame carries its own.
    /// Read-only: never advances timers, network work or navigation.
    ///
    /// Honest limits: only parser/declarative subresources (script / img /
    /// link / css) are in the buffer — `fetch` / XHR / `sendBeacon` are not
    /// recorded there — and every entry's `encodedBodySize` is `0` (the engine
    /// does not model transfer size; `network_inventory`'s Content-Length size
    /// is the better source). So `startTime` / `duration` / `initiatorType`
    /// are real; sizes are not.
    pub fn resource_timing_snapshots(&mut self) -> Vec<serde_json::Value> {
        const READER: &str = "JSON.stringify((performance.getEntriesByType('resource')||[]).map(e=>({name:e.name,startTime:e.startTime,duration:e.duration,responseEnd:e.startTime+e.duration,initiatorType:e.initiatorType,encodedBodySize:e.encodedBodySize})))";
        let _activation = self.rt.activation_key().enter();
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        // The top realm is not in `FrameContexts` (which holds child frames), so
        // read it first, then every active child frame.
        let mut contexts = Vec::new();
        if let Ok(main) = private_infrastructure::context(&mut self.rt) {
            contexts.push(main);
        }
        contexts.extend(
            self.rt
                .op_state()
                .borrow()
                .borrow::<FrameContexts>()
                .contexts
                .clone(),
        );
        let mut rows = Vec::new();
        for context in contexts {
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, context);
            if context.get_slot::<FrameRetired>().is_some() {
                continue;
            }
            let frame_path = request_frame_metadata(scope, context, None)
                .path
                .map(|path| {
                    path.iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(".")
                });
            let scope = &mut v8::ContextScope::new(scope, context);
            let scope = std::pin::pin!(v8::TryCatch::new(scope));
            let scope = &mut scope.init();
            let Some(code) = v8::String::new(scope, READER) else {
                break;
            };
            let name = v8::String::new(scope, "<turbo-resource-timing>").unwrap();
            let origin = v8::ScriptOrigin::new(
                scope,
                name.into(),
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
            let Some(value) = v8::Script::compile(scope, code, Some(&origin))
                .and_then(|script| script.run(scope))
            else {
                continue;
            };
            let Ok(entries) =
                serde_json::from_str::<Vec<serde_json::Value>>(&value.to_rust_string_lossy(scope))
            else {
                continue;
            };
            let frame = frame_path
                .clone()
                .map_or(serde_json::Value::Null, serde_json::Value::String);
            for mut entry in entries {
                if let Some(object) = entry.as_object_mut() {
                    object.insert("frame".into(), frame.clone());
                }
                rows.push(entry);
            }
        }
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        rows
    }

    /// Native hydration outcome; guest page scripts cannot overwrite this state.
    pub fn hydration_diagnostics(&self) -> &HydrationDiagnostics {
        &self.hydration_diagnostics
    }

    /// Host-owned installed response state; guest URL/referrer getters are never read.
    /// The count includes same-URL form commits and initial-script submissions.
    pub fn navigation_snapshot(&self) -> (u64, String, crate::DocumentResponseMetadata) {
        let state = self.rt.op_state();
        let state = state.borrow();
        (
            self.navigation_count + auxiliary_navigation::root_commits(&state),
            state.borrow::<Base>().0.clone(),
            state.borrow::<crate::DocumentResponseMetadata>().clone(),
        )
    }

    /// Installed native root responses whose actual admitted request was a form submission.
    pub fn form_navigation_count(&self) -> u64 {
        let state = self.rt.op_state();
        let forms = auxiliary_navigation::root_form_commits(&state.borrow());
        self.navigation_count + forms
    }

    /// Activation is captured when a script navigation is admitted, before timers run.
    pub fn script_nav_activation_snapshot(&mut self) -> Option<(String, bool)> {
        let _activation = self.rt.activation_key().enter();
        let selected = private_infrastructure::context(&mut self.rt).ok()?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        script_navigation::snapshot(context)
    }

    /// Native sticky activation and source origin for a subsequent document navigation.
    pub fn navigation_activation_snapshot(&mut self) -> NavigationActivationSnapshot {
        let source = self.rt.op_state().borrow().borrow::<Base>().0.clone();
        let _activation = self.rt.activation_key().enter();
        let Ok(selected) = private_infrastructure::context(&mut self.rt) else {
            return NavigationActivationSnapshot::inactive(source);
        };
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let Some(source) = window_proxy::location_url(context) else {
            return NavigationActivationSnapshot::inactive(source);
        };
        NavigationActivationSnapshot::capture(scope, source, context)
    }

    /// Snapshot the host-owned headers of the installed response after navigation.
    pub fn response_headers_snapshot(&self) -> Vec<(String, String)> {
        self.rt
            .op_state()
            .borrow()
            .borrow::<ResponseHeaders>()
            .0
            .clone()
    }

    /// Serialize the CURRENT live DOM to HTML (no reset — the page stays alive).
    pub fn serialize(&mut self) -> String {
        self.serialize_checked().unwrap_or_default()
    }

    /// Serialize only an owned live document; private infrastructure is never a fallback.
    pub fn serialize_checked(&mut self) -> Result<String, String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        {
            let _activation = self.rt.activation_key().enter();
            let _guest = private_infrastructure::context(&mut self.rt)?;
        }
        if let Some(target) = self.replaced_root_target() {
            return self.serialize_target(target);
        }
        if private_infrastructure::enabled(&self.rt) {
            return Err("Guest root ownership unavailable".into());
        }
        let _activation = self.rt.activation_key().enter();
        Ok(crate::browser_env::document_html())
    }

    /// The page's cookies as a `storageState` JSON string (includes HttpOnly session
    /// cookies the in-isolate `document.cookie` can't see) — so a later navigation can
    /// carry the session established during this page's lifetime (e.g. after login).
    pub fn cookies(&self) -> String {
        self.reap_favicon();
        apply_report_cookies(&mut self.rt.op_state().borrow_mut());
        let op_state = self.rt.op_state();
        let jar = op_state.borrow().borrow::<Jar>().clone();
        let s = jar.borrow().storage_state();
        s
    }

    /// Replace context cookies while preserving the shared jar used by live APIs.
    pub fn set_cookies(&mut self, cookies: &str) {
        apply_report_cookies(&mut self.rt.op_state().borrow_mut());
        let op_state = self.rt.op_state();
        let jar = op_state.borrow().borrow::<Jar>().clone();
        *jar.borrow_mut() = CookieJar::from_storage_state(cookies);
    }

    /// Tear down: reset the binding while the isolate is still alive, then drop it.
    pub fn close(mut self) {
        let _activation = self.rt.activation_key().enter();
        self.script_inventory.take();
        {
            deno_core::scope!(scope, self.rt);
            auxiliary_pages::close_all(scope);
        }
        self.auxiliary_event_log().close();
        self.closed = true;
    }
}

impl Drop for PageSession {
    fn drop(&mut self) {
        let _activation = self.rt.activation_key().enter();
        self.script_inventory.take();
        if !self.closed {
            deno_core::scope!(scope, self.rt);
            auxiliary_pages::close_all(scope);
        }
        self.auxiliary_event_log().close();
    }
}

// A terminated isolate surfaces as a generic execution error; relabel it.
fn budget_msg(e: &str, budget_ms: u64) -> String {
    if e.contains("terminated") || e.contains("execution") {
        format!("render budget exceeded ({budget_ms}ms)")
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod credentialless_partition_tests {
    use super::*;

    #[test]
    fn expired_credentialless_partition_reclaims_only_its_storage_areas() {
        let storage = BrowserStorage::default();
        {
            let mut areas = storage.0.lock().unwrap();
            for (id, partition, session) in [(1, 0, false), (2, 42, false), (3, 42, true)] {
                areas.by_origin.insert(
                    StorageKey {
                        partition,
                        site: "https://top.test".into(),
                        origin: "https://origin.test".into(),
                        cross_site_ancestor: true,
                        session,
                        tab: 0,
                    },
                    id,
                );
            }
            for id in 1..=3 {
                areas.values.insert(
                    id,
                    vec![(
                        "key".encode_utf16().collect(),
                        "value".encode_utf16().collect(),
                    )],
                );
            }
        }
        let partition = CredentiallessPartition {
            id: 42,
            jar: Rc::new(RefCell::new(CookieJar::new())),
            storage: storage.clone(),
        };
        drop(partition);
        let areas = storage.0.lock().unwrap();
        assert_eq!(areas.by_origin.len(), 1);
        assert_eq!(areas.values.len(), 1);
        assert!(areas.values.contains_key(&1));
    }
}

#[cfg(test)]
#[path = "storage_response_tests.rs"]
mod storage_response_tests;

#[cfg(test)]
mod browsing_tab_tests {
    use super::{BrowserStorage, StorageKey};

    #[test]
    fn session_areas_live_until_the_last_tab_clone_and_local_areas_remain_shared() {
        let profile = BrowserStorage::default();
        let tab = profile.new_tab().unwrap();
        let retained = tab.clone();
        {
            let mut areas = profile.0.lock().unwrap();
            for (id, session, tab_id) in [(1, true, 0), (2, true, tab.2.id), (3, false, 0)] {
                areas.by_origin.insert(
                    StorageKey {
                        partition: 0,
                        site: "https://tabs.test".into(),
                        origin: "https://tabs.test".into(),
                        cross_site_ancestor: false,
                        session,
                        tab: tab_id,
                    },
                    id,
                );
                areas.values.insert(id, vec![(vec![1], vec![2])]);
            }
        }
        drop(tab);
        assert!(profile.0.lock().unwrap().values.contains_key(&2));
        drop(retained);
        let areas = profile.0.lock().unwrap();
        assert!(!areas.values.contains_key(&2));
        assert!(areas.values.contains_key(&1));
        assert!(areas.values.contains_key(&3));
        assert_eq!(areas.by_origin.len(), 2);
        drop(areas);
        profile.0.lock().unwrap().next_tab = u64::MAX;
        assert!(profile.new_tab().is_err());
    }
}

#[cfg(test)]
mod window_timer_deadline_tests {
    use super::{window_timer_deadline, TimerClock};
    use std::time::Duration;

    #[test]
    fn unrepresentable_window_timer_deadlines_do_not_panic() {
        let clock = TimerClock::default();
        assert_eq!(
            window_timer_deadline(&clock, 1000.0),
            Some(tokio::time::Instant::from_std(
                clock.started + Duration::from_secs(1)
            ))
        );
        for due in [f64::NAN, f64::INFINITY, f64::MAX, 1e300, 1e22] {
            assert_eq!(window_timer_deadline(&clock, due), None, "deadline {due}");
        }
    }
}

#[cfg(test)]
mod window_timer_task_tests {
    use super::*;

    async fn page(budget: u64) -> PageSession {
        PageSession::open(
            "<body><iframe id=frame></iframe></body>",
            "https://timer.test/",
            "",
            "",
            budget,
        )
        .await
        .unwrap()
    }

    fn guest_script(
        page: &mut PageSession,
        source: &str,
        engine: bool,
    ) -> Result<v8::Global<v8::Value>, String> {
        let target = page.replaced_root_target().expect("actual guest root");
        auxiliary_pages::execute_target(
            &mut page.rt,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
            source,
            engine,
        )
    }

    async fn chain(kind: &str) {
        let mut page = page(5000).await;
        let _activation = page.rt.activation_key().enter();
        guest_script(
            &mut page,
            &format!(
                    r#"(()=>{{
                      const kind={kind:?},frame=document.querySelector('#frame').contentWindow;
                      const rows=globalThis.timerRows=[];
                      let previous=performance.now(),id;
                      const schedule=()=>{{
                        const target=kind.startsWith('crossRealm')&&rows.length%2?frame:window;
                        const created=performance.now();
                        target.setTimeout(()=>{{
                          rows.push(performance.now()-created);
                          if(rows.length===12)return;
                          if(kind==='busy'&&rows.length===6){{const started=performance.now();while(performance.now()-started<8){{}}}}
                          if(kind.endsWith('Promise')||kind==='promise')Promise.resolve().then(schedule);
                          else if(kind.endsWith('QueueMicrotask')||kind==='queueMicrotask')queueMicrotask(schedule);
                          else schedule();
                        }},0);
                      }};
                      if(kind==='interval')id=setInterval(()=>{{
                        const now=performance.now();rows.push(now-previous);previous=now;
                        if(rows.length===12)clearInterval(id);
                      }},0);else schedule();
                    }})()"#
                ),
            false,
        )
        .unwrap();
        checkpoint_window_timer(&mut page.rt).unwrap();
        for index in 0..12 {
            let turn = run_next_window_timer(&mut page.rt, true);
            assert_eq!(turn.fired, 1, "{kind} task {index}");
            let nesting = turn._task.as_ref().unwrap().nesting.clone();
            let expected = if kind.starts_with("crossRealm") {
                1
            } else {
                (index + 1).min(7)
            };
            assert_eq!(nesting.level.get(), expected, "{kind} task {index}");
            checkpoint_window_timer(&mut page.rt).unwrap();
            if !kind.starts_with("crossRealm") && kind != "interval" && (5..11).contains(&index) {
                let base = nesting.published.get().expect("running timer task base");
                deno_core::scope!(scope, page.rt);
                let context = v8::Local::new(scope, &turn._task.as_ref().unwrap().context);
                let active = &mut v8::ContextScope::new(scope, context);
                let next = call_frame_helper(active, "timerNextDue", &[])
                    .and_then(|value| timer_order_key(active, value))
                    .expect("next real nested timer");
                assert!(
                    next.0 >= base + 4.0,
                    "{kind} task {index}: due={} base={base}",
                    next.0
                );
            }
            assert_eq!(nesting.level.get(), expected, "{kind} checkpoint {index}");
            drop(turn);
            assert_eq!(nesting.level.get(), 0, "{kind} finished task {index}");
        }
        let value = guest_script(&mut page, "JSON.stringify(timerRows)", false).unwrap();
        let rows: Vec<f64> =
            serde_json::from_str(&read_string(&mut page.rt, value).unwrap()).unwrap();
        assert_eq!(rows.len(), 12);
        // Virtual timers are clamped from the running task's published deadline,
        // not this live-clock sample after host or callback work. The native due
        // assertions above verify the exact clamp without a wall-time tolerance.
        assert!(
            rows.iter().all(|delay| delay.is_finite() && *delay >= 0.0),
            "{kind}: {rows:?}"
        );
        assert_eq!(run_next_window_timer(&mut page.rt, true).fired, 0);
    }

    async fn retired_task() {
        let mut page = page(5000).await;
        let _activation = page.rt.activation_key().enter();
        guest_script(&mut page, "const frame=document.querySelector('#frame');frame.contentWindow.setTimeout(()=>{frame.remove();Promise.resolve().then(()=>setTimeout(()=>{},0));},0)", false).unwrap();
        let turn = run_next_window_timer(&mut page.rt, true);
        assert_eq!(turn.fired, 1);
        let retired = turn._task.as_ref().unwrap().nesting.clone();
        checkpoint_window_timer(&mut page.rt).unwrap();
        drop(turn);
        assert_eq!(retired.level.get(), 0);
        assert!(page
            .rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .is_empty());
        let next = run_next_window_timer(&mut page.rt, true);
        assert_eq!(next.fired, 1);
        assert_eq!(next._task.as_ref().unwrap().nesting.level.get(), 1);
        checkpoint_window_timer(&mut page.rt).unwrap();
    }

    async fn legacy_reentrancy() {
        let mut page = page(5000).await;
        let _activation = page.rt.activation_key().enter();
        guest_script(
            &mut page,
            "setTimeout(()=>{setTimeout(()=>{},0);__tsNs.runTimers(1);setTimeout(()=>{},0);},0)",
            true,
        )
        .unwrap();
        let turn = run_next_window_timer(&mut page.rt, true);
        assert_eq!(turn.fired, 1);
        assert_eq!(turn._task.as_ref().unwrap().nesting.level.get(), 1);
        checkpoint_window_timer(&mut page.rt).unwrap();
        drop(turn);
        let next = run_next_window_timer(&mut page.rt, true);
        assert_eq!(next.fired, 1);
        assert_eq!(next._task.as_ref().unwrap().nesting.level.get(), 2);
        checkpoint_window_timer(&mut page.rt).unwrap();
    }

    async fn interrupted_checkpoint(legacy: bool) {
        let mut page = page(100).await;
        let expression = if legacy {
            "(()=>{setTimeout(()=>{while(true){}},0);__tsNs.runTimers();return 'unreachable';})()"
        } else {
            "new Promise(()=>setTimeout(()=>Promise.resolve().then(()=>{while(true){}}),0))"
        };
        let error = page
            .eval_engine_json_expression(expression)
            .await
            .unwrap_err();
        assert!(error.contains("budget"), "{error}");
        let _activation = page.rt.activation_key().enter();
        let nesting = {
            deno_core::scope!(scope, page.rt);
            window_timer_nesting(scope.get_current_context())
        };
        assert_eq!(nesting.level.get(), 0);
        guest_script(&mut page, "setTimeout(()=>{},0)", false).unwrap();
        let turn = run_next_window_timer(&mut page.rt, true);
        assert_eq!(turn.fired, 1);
        assert_eq!(turn._task.as_ref().unwrap().nesting.level.get(), 1);
        checkpoint_window_timer(&mut page.rt).unwrap();
    }

    #[test]
    fn timer_nesting_is_per_window_and_survives_only_its_task_checkpoint() {
        const CHILD: &str = "TURBO_SURF_TIMER_TASK_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    for kind in [
                        "direct",
                        "busy",
                        "promise",
                        "queueMicrotask",
                        "crossRealm",
                        "crossRealmPromise",
                        "crossRealmQueueMicrotask",
                        "interval",
                    ] {
                        chain(kind).await;
                    }
                    retired_task().await;
                    legacy_reentrancy().await;
                    interrupted_checkpoint(false).await;
                    interrupted_checkpoint(true).await;
                });
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime::window_timer_task_tests::timer_nesting_is_per_window_and_survives_only_its_task_checkpoint", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "timer task subprocess failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(test)]
mod csp_eval_sample_tests {
    use super::csp_eval_sample;

    fn sample(text: &str) -> String {
        let units = text.encode_utf16().collect::<Vec<_>>();
        String::from_utf16(csp_eval_sample(&units)).unwrap()
    }

    #[test]
    fn eval_samples_trim_ascii_whitespace_after_the_forty_unit_prefix() {
        assert_eq!(sample("\t\n\u{b}\u{c}\r x = 1 \r\n"), "x = 1");
        assert_eq!(sample(" \u{a0}x\u{a0}"), "\u{a0}x\u{a0}");
        assert_eq!(sample(&format!("{}y", " ".repeat(40))), "");
        assert_eq!(sample("   "), "");
        assert_eq!(sample(""), "");
        let long = format!("{}{}", "a".repeat(39), "b c");
        assert_eq!(sample(&long), format!("{}b", "a".repeat(39)));
        assert_eq!(sample(&format!("{}  z", "a".repeat(38))), "a".repeat(38));
    }
}

#[cfg(test)]
mod frame_source_tests {
    use super::{decode_data_document, script_source_bodies};

    #[test]
    fn data_documents_decode_percent_base64_charset_and_plain_text() {
        assert_eq!(
            decode_data_document("data:text/html,%3Cb%3Eok%3C/b%3E%2#frag"),
            Some(("<b>ok</b>%2".into(), "text/html".into()))
        );
        assert_eq!(
            decode_data_document("data:TEXT/HTML;base64,PG I+e Q"),
            Some(("<b>y".into(), "text/html".into()))
        );
        assert_eq!(
            decode_data_document("data:text/html;charset=windows-1252,%E9"),
            Some(("é".into(), "text/html".into()))
        );
        assert_eq!(
            decode_data_document("data:,a<b>&c"),
            Some((
                "<html><head></head><body><pre>a&lt;b&gt;&amp;c</pre></body></html>".into(),
                "text/plain".into()
            ))
        );
        for url in [
            "data:image/png;base64,AAAA",
            "data:text/html;base64,%%%",
            "data:text/html",
            "https://site.test/,x",
        ] {
            assert_eq!(decode_data_document(url), None, "{url}");
        }
    }

    #[test]
    fn script_bodies_skip_comments_raw_text_and_quoted_delimiters() {
        let html = "<!-- <script>no</script> --><style>a{content:'<script>'}</style>\
            <script a=\"x>y\">one</script ><textarea><script>no</textarea>\
            <script>two</scripty></script/><title>t</title><script>three";
        let bodies = script_source_bodies(html)
            .into_iter()
            .map(|(start, end)| &html[start..end])
            .collect::<Vec<_>>();
        assert_eq!(bodies, ["one", "two</scripty>", "three"]);
        let unterminated = "<!-- open <script>x</script>";
        assert!(script_source_bodies(unterminated).is_empty());
        let plaintext = "<script>a</script><plaintext><script>b</script>";
        let bodies = script_source_bodies(plaintext);
        assert_eq!(bodies.len(), 1);
        assert_eq!(&plaintext[bodies[0].0..bodies[0].1], "a");
    }
}

#[cfg(test)]
#[path = "runtime_document_contract_tests.rs"]
mod runtime_document_contract_tests;

#[cfg(test)]
#[path = "security_error_registration_tests.rs"]
mod security_error_registration_tests;

#[cfg(test)]
#[path = "registered_fetch_prepare_tests.rs"]
mod registered_fetch_prepare_tests;

#[cfg(test)]
#[path = "runtime_registered_document_lifecycle_tests.rs"]
mod runtime_registered_document_lifecycle_tests;

#[cfg(test)]
#[path = "runtime_registered_navigation_tests.rs"]
mod runtime_registered_navigation_tests;

#[cfg(test)]
#[path = "runtime_registered_geometry_tests.rs"]
mod runtime_registered_geometry_tests;

#[cfg(test)]
#[path = "runtime_registered_resource_deadline_tests.rs"]
mod registered_resource_deadline_tests;

#[cfg(test)]
#[path = "runtime_queued_classic_interruption_tests.rs"]
mod runtime_queued_classic_interruption_tests;

#[cfg(test)]
#[path = "runtime_registered_host_ops_tests.rs"]
mod runtime_registered_host_ops_tests;

#[cfg(test)]
#[path = "runtime_source_normalization_tests.rs"]
mod runtime_source_normalization_tests;

#[cfg(all(test, not(turbo_surf_native_proxy)))]
#[path = "runtime_provisional_frame_tests.rs"]
mod runtime_provisional_frame_tests;

#[cfg(all(test, not(turbo_surf_native_proxy)))]
#[path = "runtime_admission_cancellation_tests.rs"]
mod admission_cancellation_tests;

#[cfg(test)]
#[path = "module_stage_tests.rs"]
mod module_stage_tests;
pub(crate) fn is_worker_context(context: v8::Local<v8::Context>) -> bool {
    dedicated_workers::is_worker(context)
}
#[cfg(test)]
#[path = "host_input_registration_tests.rs"]
mod host_input_registration_tests;

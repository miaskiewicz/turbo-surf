//! Actor-owned navigation jobs survive cancellation of an individual driver turn.
//! HTTP futures contain native request snapshots, never guest contexts or callbacks.
use super::*;
#[path = "navigation_deadline.rs"]
mod navigation_deadline;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use turbo_dom_browser_env::host_internals::{self as binding, AuxiliaryContextId};
use turbo_surf_core::net::FetchResult;

#[derive(Clone)]
pub(super) struct SourceSnapshot {
    source: String,
    policy: crate::csp::Policy,
    referrer_policy: turbo_surf_core::referrer_policy::ReferrerPolicy,
    user_activation: bool,
    pub(super) self_hyperlink: bool,
    pub(super) download_name: Option<String>,
    pub(super) download_frame: Option<RequestFrameMetadata>,
    request: RequestPlan,
}
impl SourceSnapshot {
    pub(super) fn capture(
        scope: &mut v8::PinScope,
        source: v8::Local<v8::Context>,
        _target: AuxiliaryContextId,
    ) -> Result<Self, String> {
        let url = source
            .get_slot::<FrameDocumentLocation>()
            .map(|url| url.0.clone())
            .or_else(|| {
                source
                    .get_slot::<FrameDocumentUrl>()
                    .map(|url| url.0.clone())
            })
            .unwrap_or_else(|| {
                JsRuntime::op_state_from(scope)
                    .borrow()
                    .borrow::<Base>()
                    .0
                    .clone()
            });
        let policy = source
            .get_slot::<CspHandle>()
            .ok_or("Navigation source policy unavailable")?;
        let policy = policy.policy.borrow();
        Ok(Self {
            source: url,
            policy: policy.active.clone(),
            referrer_policy: policy.referrer_policy,
            user_activation: host_user_activation(source),
            self_hyperlink: false,
            download_name: None,
            download_frame: None,
            request: RequestPlan::default(),
        })
    }
}

#[derive(Clone, Default)]
struct RequestPlan {
    method: Option<String>,
    body: Option<Vec<u8>>,
    headers: BTreeMap<String, String>,
    referer: Option<String>,
    form_action: bool,
    driver_navigation: bool,
}

impl RequestPlan {
    fn initiator(&self, source: &str) -> Option<String> {
        if self.driver_navigation {
            self.referer.clone()
        } else {
            Some(source.into())
        }
    }
}
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct NavigationOptions {
    method: Option<String>,
    body: Option<String>,
    body_bytes: Option<Vec<u8>>,
    headers: BTreeMap<String, String>,
    referer: Option<String>,
    timeout_ms: Option<u64>,
    wait_until: Option<String>,
    content_type: Option<String>,
    reload: bool,
}

impl NavigationOptions {
    fn into_request_plan(self) -> RequestPlan {
        let mut headers = self.headers;
        if let Some(content_type) = self.content_type {
            if !headers
                .keys()
                .any(|name| name.eq_ignore_ascii_case("content-type"))
            {
                headers.insert("content-type".into(), content_type);
            }
        }
        RequestPlan {
            method: self.method.map(|method| method.to_ascii_uppercase()),
            body: self
                .body_bytes
                .or_else(|| self.body.map(String::into_bytes)),
            headers,
            referer: self.referer,
            form_action: false,
            driver_navigation: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoopValue {
    UnsafeNone,
    SameOrigin,
    SameOriginAllowPopups,
}
#[derive(Clone)]
pub(super) struct OpenerPolicy {
    value: CoopValue,
    origin: String,
}
impl OpenerPolicy {
    fn response(headers: &[(String, String)], url: &str) -> Self {
        let value = crate::fetch_cors::header(headers, "cross-origin-opener-policy")
            .and_then(|value| {
                sfv::Parser::new(value)
                    .with_version(sfv::Version::Rfc8941)
                    .parse::<sfv::Item>()
                    .ok()
            })
            .and_then(|item| {
                item.bare_item
                    .as_token()
                    .map(|token| token.as_str().to_owned())
            });
        let value = match value.as_deref() {
            Some("same-origin") => CoopValue::SameOrigin,
            Some("same-origin-allow-popups") => CoopValue::SameOriginAllowPopups,
            _ => CoopValue::UnsafeNone,
        };
        Self {
            value,
            origin: url::Url::parse(url)
                .map(|url| url.origin().ascii_serialization())
                .unwrap_or_else(|_| "null".into()),
        }
    }
}

pub(super) fn install_opener_policy(
    context: v8::Local<v8::Context>,
    headers: &[(String, String)],
    url: &str,
) {
    context.set_slot(Rc::new(OpenerPolicy::response(headers, url)));
}

pub(super) fn inherit_opener_policy(
    scope: &mut v8::PinScope,
    target: v8::Local<v8::Context>,
    source: v8::Local<v8::Context>,
) {
    let policy = source
        .get_slot::<OpenerPolicy>()
        .map(|policy| (*policy).clone())
        .unwrap_or_else(|| OpenerPolicy {
            value: CoopValue::UnsafeNone,
            origin: window_origin(scope, source),
        });
    target.set_slot(Rc::new(policy));
}

fn needs_group_switch(previous: Option<&OpenerPolicy>, next: &OpenerPolicy) -> bool {
    let Some(previous) = previous else {
        return next.value != CoopValue::UnsafeNone;
    };
    if previous.value == CoopValue::UnsafeNone && next.value == CoopValue::UnsafeNone {
        return false;
    }
    previous.value != next.value || previous.origin != next.origin
}

#[derive(Clone, Copy, Default)]
pub(super) enum HistoryMode {
    #[default]
    Push,
    Replace,
    Reload,
    Traverse(u64),
}

struct Fetched {
    response: FetchResult,
    metadata: crate::DocumentResponseMetadata,
    request_id: Option<u64>,
}
enum NavigationFetchError {
    Failed(String),
    Deadline,
}
type FetchFuture = Pin<Box<dyn Future<Output = Result<Fetched, NavigationFetchError>>>>;
struct Job {
    deadline: std::time::Instant,
    download: bool,
    activity: crate::network_activity::RequestActivity,
    generation: u64,
    future: FetchFuture,
    history: HistoryMode,
    driver_navigation: bool,
    form_action: bool,
}

pub(super) struct CommitHistory {
    pub(super) previous_url: String,
    pub(super) operation: &'static str,
    pub(super) driver_navigation: bool,
    pub(super) mode: HistoryMode,
}

fn history_operation(mode: HistoryMode) -> &'static str {
    match mode {
        HistoryMode::Push => "push",
        HistoryMode::Replace => "replace",
        HistoryMode::Reload => "reload",
        HistoryMode::Traverse(_) => "traverse",
    }
}

struct PendingInit {
    context: v8::Weak<v8::Context>,
    document: v8::Weak<v8::Object>,
    document_id: u64,
    job: Job,
    receipt: serde_json::Value,
}

struct Loading {
    deadline: std::time::Instant,
    _activity: crate::network_activity::RequestActivity,
    generation: u64,
    promise: v8::Global<v8::Value>,
    phase: LoadPhase,
}
#[derive(Clone, Copy)]
enum LoadPhase {
    Parsing,
    Resources,
}
pub(super) enum ActionCompletion {
    Released,
    NavigationFailed(String),
}

#[derive(Debug, PartialEq)]
enum NavigationWaitError {
    Navigation(String),
    Driver(String),
}

fn finish_navigation_wait(
    result: Result<String, NavigationWaitError>,
    cleanup: Result<(), String>,
    caller_expired: bool,
) -> Result<String, NavigationWaitError> {
    let interrupted = matches!(&result, Err(NavigationWaitError::Driver(error))
        if error == "Execution interrupted by the session execution budget");
    if caller_expired || interrupted {
        return result;
    }
    match cleanup {
        Ok(()) => result,
        Err(error) => Err(NavigationWaitError::Driver(error)),
    }
}

enum ActionTerminalError {
    Navigation(String),
    Driver(String),
}

#[derive(Default)]
pub(super) struct State {
    sequence: u64,
    root_commits: u64,
    root_form_commits: u64,
    action_commits: BTreeMap<u64, (u64, Result<(), ActionTerminalError>)>,
    jobs: BTreeMap<u64, Job>,
    loading: BTreeMap<u64, Loading>,
    pending_init: BTreeMap<u64, PendingInit>,
    results: BTreeMap<u64, Result<serde_json::Value, String>>,
    waiters: BTreeSet<u64>,
}

pub(super) fn root_commits(state: &OpState) -> u64 {
    state
        .try_borrow::<State>()
        .map_or(0, |state| state.root_commits)
}

pub(super) fn root_form_commits(state: &OpState) -> u64 {
    state
        .try_borrow::<State>()
        .map_or(0, |state| state.root_form_commits)
}

fn adopt_root_response(
    rt: &mut JsRuntime,
    target: u64,
    fetched: &Fetched,
    form: bool,
) -> Result<(), String> {
    let shared = rt.op_state();
    let mut shared = shared.borrow_mut();
    let root = shared.borrow::<auxiliary_pages::Pages>().events.root();
    let target = target.to_string();
    if root.as_deref() != Some(target.as_str()) {
        return Ok(());
    }
    let current = state(&mut shared);
    let count = current
        .root_commits
        .checked_add(1)
        .ok_or("Native navigation counter exhausted")?;
    let forms = current
        .root_form_commits
        .checked_add(u64::from(form))
        .ok_or("Native form navigation counter exhausted")?;
    current.root_commits = count;
    current.root_form_commits = forms;
    shared
        .borrow_mut::<Base>()
        .0
        .clone_from(&fetched.response.final_url);
    shared
        .borrow_mut::<ResponseHeaders>()
        .0
        .clone_from(&fetched.response.headers);
    *shared.borrow_mut::<crate::DocumentResponseMetadata>() = fetched.metadata.clone();
    Ok(())
}

fn state(state: &mut OpState) -> &mut State {
    if !state.has::<State>() {
        state.put(State::default());
    }
    state.borrow_mut::<State>()
}

pub(super) fn pending(state: &OpState) -> bool {
    state.try_borrow::<State>().is_some_and(|state| {
        !state.jobs.is_empty() || !state.loading.is_empty() || !state.pending_init.is_empty()
    })
}

pub(super) fn cancel(state: &mut OpState, target: u64) {
    cancel_with_error(state, target, "Navigation target closed or superseded");
}

pub(super) fn supersede(state: &mut OpState, target: u64) {
    cancel_with_error(
        state,
        target,
        "Navigation interrupted by another navigation",
    );
}

fn cancel_with_error(state: &mut OpState, target: u64, error: &str) {
    let state = self::state(state);
    state.action_commits.remove(&target);
    if let Some(job) = state.jobs.remove(&target) {
        if state.waiters.contains(&job.generation) {
            state.results.insert(job.generation, Err(error.into()));
        }
    }
    if let Some(init) = state.pending_init.remove(&target) {
        if state.waiters.contains(&init.job.generation) {
            state.results.insert(init.job.generation, Err(error.into()));
        }
    }
    state.loading.remove(&target);
}

fn fetch_job(
    state: &OpState,
    navigation: auxiliary_pages::Navigation,
    frame: RequestFrameMetadata,
    deadline: std::time::Instant,
) -> FetchFuture {
    let jar = state.borrow::<Jar>().clone();
    let ua = state.borrow::<Ua>().0.clone();
    let hints = state.borrow::<ClientHints>().clone();
    let storage = state.borrow::<BrowserStorage>().clone();
    let auth_credentials = storage.http_credentials();
    let log = state.borrow::<NetworkLog>().clone();
    Box::pin(async move {
        let mut local = jar.borrow().fork_for_request();
        let mut request = RequestContext::navigation(
            navigation
                .snapshot
                .request
                .initiator(&navigation.snapshot.source),
            navigation.snapshot.user_activation,
        );
        request.referrer = navigation.snapshot.request.referer.clone();
        request.referrer_policy = if navigation.noreferrer {
            turbo_surf_core::referrer_policy::ReferrerPolicy::NoReferrer
        } else {
            navigation.snapshot.referrer_policy
        };
        let metadata = std::sync::Mutex::new(crate::DocumentResponseMetadata::default());
        let response_url = std::sync::Mutex::new(navigation.url.clone());
        let response_policy =
            |request: &RequestContext, target: &str, _headers: &[(String, String)]| {
                *response_url.lock().unwrap() = target.to_owned();
                *metadata.lock().unwrap() =
                    crate::DocumentResponseMetadata::from_request(0, request, target);
                true
            };
        // General navigations are not connect-src resources. The source snapshot is
        // retained for the submitting form-action gate when a form plan supplies one.
        let request_policy = |target: &str, redirected: bool| {
            !navigation.snapshot.request.form_action
                || navigation
                    .snapshot
                    .policy
                    .allows_request("form-action", target, "", redirected)
        };
        let trace = std::sync::Arc::new(FetchResponseTrace::default());
        let context = FetchEventContext {
            frame,
            navigation: true,
            resource_type: "document".into(),
            // A navigation document load is neither a beacon nor a keepalive request.
            keepalive: false,
            beacon: false,
            kind: None,
        };
        let mut completion = RequestCompletion {
            log: log.clone(),
            trace: trace.clone(),
            context: serde_json::to_value(&context).unwrap(),
            url: navigation.url.clone(),
            method: navigation
                .snapshot
                .request
                .method
                .clone()
                .unwrap_or_else(|| "GET".into()),
            finished: false,
        };
        let observer = |hop| {
            trace.observe_download(
                &log,
                &context,
                hop,
                navigation.snapshot.download_name.as_deref(),
            )
        };
        let cache = storage.http_cache();
        let effects = storage.response_storage_effects();
        let mut headers = storage.request_headers(navigation.snapshot.request.headers.clone());
        if !ua.is_empty() {
            headers.insert("user-agent".into(), ua);
        }
        let result = tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            fetch_html(
                &navigation.url,
                FetchOptions {
                    http_credentials: auth_credentials.as_ref(),
                    headers,
                    method: navigation.snapshot.request.method.clone(),
                    body_bytes: navigation.snapshot.request.body.clone(),
                    request_policy: Some(&request_policy),
                    context: Some(request),
                    jar: Some(&mut local),
                    client_hints: Some(&hints),
                    http_cache: Some(&cache),
                    response_side_effects: Some(effects.as_ref()),
                    response_policy: Some(&response_policy),
                    response_observer: Some(&observer),
                    max_redirects: Some(20),
                    allow_attachments: true,
                    allow_non_html: navigation.snapshot.download_name.is_some(),
                    now: cookie_now(),
                    ..Default::default()
                },
            ),
        )
        .await;
        jar.borrow_mut().merge_request_changes(local);
        let mut response = result
            .map_err(|_| NavigationFetchError::Deadline)?
            .map_err(|error| {
                NavigationFetchError::Failed(format!("Native target navigation failed: {error}"))
            })?;
        // The native HTTP client's response URL omits fragments. The admitted
        // response hop retains the document navigation URL, including its fragment.
        response.final_url = response_url.into_inner().unwrap();
        let request_id = trace.last_id();
        if let Some(id) = request_id {
            log.push(
                serde_json::json!({"event":"responsebody","id":id,"bodyBytes":response.body_bytes,
                "body":response.html,"bodyIncomplete":false,"error":null}),
            );
        }
        completion.finished = true;
        let mut metadata = metadata.into_inner().unwrap();
        metadata.status = response.status;
        Ok(Fetched {
            response,
            metadata,
            request_id,
        })
    })
}

fn current_admission(
    state: &OpState,
    target: u64,
    activity: Option<&crate::network_activity::RequestActivity>,
) -> bool {
    // Legacy driver navigation has no queued admission token and is admitted by start().
    activity.is_none_or(|activity| {
        activity.navigation_revision().is_some_and(|revision| {
            state
                .borrow::<NetworkLog>()
                .current_navigation_revision(target)
                == Some(revision)
        })
    })
}

// Hyperlink admission cannot run guest callbacks. Recheck the current target and
// use the existing Location fragment algorithm when the queued action is serviced.
fn navigate_self_hyperlink_fragment(
    rt: &mut OwnedRuntime,
    navigation: &auxiliary_pages::Navigation,
) -> Result<bool, String> {
    if !navigation.snapshot.self_hyperlink {
        return Ok(false);
    }
    let Ok(url) = ModuleSpecifier::parse(&navigation.url) else {
        return Ok(false);
    };
    if url.fragment().is_none() {
        return Ok(false);
    }
    let _activation = rt.activation_key().enter();
    deno_core::scope!(scope, rt);
    let target = auxiliary_pages::context(scope, navigation.target)?;
    v8::tc_scope!(let scope, scope);
    let handled = window_proxy::navigate_hyperlink_fragment(scope, target, &url);
    if scope.has_terminated() {
        return Err("Execution interrupted by the session execution budget".into());
    }
    if let Some(exception) = scope.exception() {
        return Err(exception.to_rust_string_lossy(scope));
    }
    Ok(handled)
}

fn start(
    rt: &mut OwnedRuntime,
    mut navigation: auxiliary_pages::Navigation,
    mode: HistoryMode,
    budget_ms: u64,
) -> Result<u64, String> {
    let _activation = rt.activation_key().enter();
    let target = navigation.target;
    let frame = {
        deno_core::scope!(scope, rt);
        let context = auxiliary_pages::context(scope, target)?;
        navigation
            .snapshot
            .download_frame
            .clone()
            .unwrap_or_else(|| request_frame_metadata(scope, context, None))
    };
    let started = navigation
        .leave_permit
        .as_ref()
        .map_or_else(std::time::Instant::now, |permit| permit.started);
    let deadline = started
        .checked_add(std::time::Duration::from_millis(budget_ms))
        .ok_or("Native navigation deadline is outside the clock range")?;
    {
        let shared = rt.op_state();
        let shared = shared.borrow();
        if navigation.url.len()
            > shared
                .borrow::<auxiliary_pages::Pages>()
                .policy
                .max_navigation_url_bytes
        {
            return Err("Native target navigation URL budget exceeded".into());
        }
        native_history::admit_navigation(&shared, target.0, mode, &navigation.url)?;
    }
    // Downloads do not leave their current document.
    let checked = navigation.leave_permit.take().is_some_and(|permit| {
        deno_core::scope!(scope, rt);
        auxiliary_pages::context(scope, target)
            .is_ok_and(|context| before_unload::permits(scope, context, &permit))
    });
    if navigation.snapshot.download_name.is_none()
        && !checked
        && !before_unload::check_until(rt, target.0, deadline)?
    {
        return Err(before_unload::CANCELED.into());
    }
    if std::time::Instant::now() >= deadline {
        return Err("Native target navigation deadline exceeded".into());
    }
    let shared = rt.op_state();
    let mut shared = shared.borrow_mut();
    // Handlers can change same-document history. Revalidate after dispatch.
    let mode = native_history::admit_navigation(&shared, target.0, mode, &navigation.url)?;
    let activity = navigation.activity.clone().unwrap_or_else(|| {
        shared
            .borrow::<NetworkLog>()
            .begin_page_navigation(&target.0.to_string())
    });
    supersede(&mut shared, target.0);
    let driver_navigation = navigation.snapshot.request.driver_navigation;
    let form_action = navigation.snapshot.request.form_action;
    let download = navigation.snapshot.download_name.is_some();
    let future = fetch_job(&shared, navigation, frame, deadline);
    let state = self::state(&mut shared);
    state.sequence = state
        .sequence
        .checked_add(1)
        .ok_or("Navigation identity exhausted")?;
    let generation = state.sequence;
    state.jobs.insert(
        target.0,
        Job {
            deadline,
            download,
            activity,
            generation,
            future,
            history: mode,
            driver_navigation,
            form_action,
        },
    );
    Ok(generation)
}

fn poll_fetches(
    state: &mut State,
    cx: &mut Context<'_>,
    owner: Option<u64>,
) -> Vec<(u64, Job, Result<Fetched, NavigationFetchError>)> {
    let ready = state
        .jobs
        .iter_mut()
        .filter(|(target, _)| owner.is_none_or(|owner| owner == **target))
        .filter_map(|(target, job)| match job.future.as_mut().poll(cx) {
            Poll::Pending => None,
            Poll::Ready(result) => Some((*target, result)),
        })
        .collect::<Vec<_>>();
    ready
        .into_iter()
        .map(|(target, result)| (target, state.jobs.remove(&target).unwrap(), result))
        .collect()
}

fn install_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    previous: v8::Local<'s, v8::Context>,
    fetched: &Fetched,
    job: &Job,
) -> Result<v8::Global<v8::Context>, String> {
    let history = CommitHistory {
        previous_url: window_proxy::location_url(previous)
            .ok_or("Previous native document Location is unavailable")?,
        operation: history_operation(job.history),
        driver_navigation: job.driver_navigation,
        mode: job.history,
    };
    let response = &fetched.response;
    let next_policy = OpenerPolicy::response(&response.headers, &response.final_url);
    let isolated = needs_group_switch(previous.get_slot::<OpenerPolicy>().as_deref(), &next_policy);
    let activation =
        NavigationActivationSnapshot::capture(scope, history.previous_url.clone(), previous);
    let current = binding::create_auxiliary_window_context(scope, (!isolated).then_some(previous));
    current.set_slot(Rc::new(next_policy));
    let result = install_response_backing(
        scope, previous, current, fetched, isolated, history, activation,
    );
    if let Err(error) = &result {
        // DetachGlobal cannot restore the old lexical realm. A failed backing
        // installation retires this real Page; its peers retain their actor.
        report_scope_error(scope, previous, error);
        if binding::auxiliary_context_identity(current).is_some() {
            auxiliary_pages::close(scope, current);
        } else {
            auxiliary_pages::close(scope, previous);
        }
        auxiliary_pages::retire_owned_resources(scope, current);
        auxiliary_pages::retire_owned_resources(scope, previous);
    }
    result
}

fn install_response_backing<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    previous: v8::Local<'s, v8::Context>,
    current: v8::Local<'s, v8::Context>,
    fetched: &Fetched,
    isolated: bool,
    history: CommitHistory,
    activation: NavigationActivationSnapshot,
) -> Result<v8::Global<v8::Context>, String> {
    let response = &fetched.response;
    current.set_slot(Rc::new(FrameContextMarker));
    let core = previous
        .get_slot::<RuntimeCore>()
        .and_then(|core| core.0.to_local(scope))
        .ok_or("Native auxiliary core unavailable")?;
    for slot in [
        deno_core::CONTEXT_STATE_SLOT_INDEX,
        deno_core::MODULE_MAP_SLOT_INDEX,
    ] {
        let pointer = previous.get_aligned_pointer_from_embedder_data(slot);
        // SAFETY: only the existing actor owns/drops these deno_core pointers.
        unsafe {
            current.set_aligned_pointer_in_embedder_data(slot, pointer);
        }
    }
    crate::script_inventory::register_guest(scope, current);
    let scope = &mut v8::ContextScope::new(scope, current);
    let policy = CspHandle::new(&response.final_url, &response.headers, &response.html);
    policy.response_metadata.replace(fetched.metadata.clone());
    JsRuntime::op_state_from(scope)
        .borrow_mut()
        .borrow_mut::<CspContexts>()
        .0
        .insert(policy.id, policy.clone());
    current.set_slot(Rc::new(policy.clone()));
    set_origin_token(scope, current, &response.final_url);
    install_csp_sandbox_flags(scope, current, &policy);
    crate::browser_env::defer_key_order(scope);
    let units = response.html.encode_utf16().collect::<Vec<_>>();
    binding::try_initialize_auxiliary_utf16_source_positions(scope, &units)
        .map_err(|error| error.to_string())?;
    install_css_authorization(scope).map_err(|e| e.to_string())?;
    let facts = DocumentFacts::response(scope, current, &response.final_url, &response.headers);
    install_document_facts(scope, facts);
    user_activation::carry_navigation(scope, activation, current, &response.final_url);
    current.set_slot(Rc::new(FrameDocumentLocation(response.final_url.clone())));
    current.set_slot(Rc::new(FrameDocumentUrl(response.final_url.clone())));
    auxiliary_storage::carry_navigation(scope, previous, current)
        .map_err(|error| error.to_string())?;
    current.set_slot(Rc::new(FrameScriptPolicy::from_html_units(
        &units,
        &response.final_url,
        &policy.policy.borrow().initial_base,
    )));
    current.set_slot(Rc::new(BootstrapDepth(0)));
    let origin = window_origin(scope, current);
    policy.policy.borrow_mut().permissions_policy =
        crate::permissions_policy::PermissionsPolicy::from_headers(&origin, &response.headers);
    let allowed =
        cross_origin_isolated_allowed(&policy, &response.headers, &response.final_url, &origin);
    current.set_slot(Rc::new(SharedMemoryCapability {
        allowed,
        group: policy.id,
        origin,
    }));
    frame_modules::register_frame_modules(scope, &response.final_url).map_err(|e| e.to_string())?;
    let namespace =
        crate::browser_env::engine_namespace(scope).ok_or("Auxiliary namespace unavailable")?;
    let key = v8::String::new(scope, "isAuxiliary").unwrap();
    let yes = v8::Boolean::new(scope, true);
    namespace.set(scope, key.into(), yes.into());
    current.set_slot(Rc::new(FrameEnvironment(
        crate::context_ownership::object(scope, namespace)
            .ok_or("Auxiliary namespace ownership interrupted")?,
    )));
    auxiliary_host::install_hyperlink_handler(current);
    binding::set_auxiliary_ready_host(current, Some(auxiliary_host::ready));
    binding::install_auxiliary_window_hooks(current, auxiliary_host::hooks());
    if previous
        .remove_slot::<FailAuxiliaryBackingForTesting>()
        .is_some()
    {
        return Err("Injected native auxiliary backing initialization failure".into());
    }
    // Commit identity before ENV can initialize actual nested frame sources.
    let mode = history.mode;
    let mut event = auxiliary_pages::committed(
        scope,
        previous,
        current,
        &response.final_url,
        isolated,
        history,
    )?;
    let active_url = native_history::commit_navigation(scope, current, &response.final_url, mode)?;
    install_response_environment(scope, current, core, &active_url)?;
    if let AuxiliaryPageEvent::Navigated { url, .. } = &mut event {
        *url = active_url;
    }
    JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<auxiliary_pages::Pages>()
        .events
        .push(event);
    auxiliary_pages::retire_owned_resources(scope, previous);
    if let Some(retired) = previous.get_slot::<CspHandle>() {
        JsRuntime::op_state_from(scope)
            .borrow_mut()
            .borrow_mut::<CspContexts>()
            .0
            .remove(&retired.id);
    }
    Ok(v8::Global::new(scope, current))
}

fn install_response_environment<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    current: v8::Local<'s, v8::Context>,
    core: v8::Local<'s, v8::Object>,
    url: &str,
) -> Result<(), String> {
    window_proxy::install_location(scope, url);
    install_environment(scope, core.into())?;
    let secure = secure_context(scope);
    crate::crypto_backend::install(scope, core, secure)?;
    crate::audio_backend::install(scope, core)?;
    crate::geometry_backend::install(scope, core)?;
    native_history::activate(scope, current)?;
    native_history::materialize(scope, current)?;
    binding::capture_auxiliary_window_exception(scope, current);
    crate::browser_env::finish_key_order(scope);
    Ok(())
}

fn attachment(response: &FetchResult) -> bool {
    response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-disposition")
            && value
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("attachment"))
    })
}

fn receipt(fetched: &Fetched) -> serde_json::Value {
    let response = &fetched.response;
    serde_json::json!({"finalUrl":response.final_url,"status":response.status,
        "statusText":response.status_text,"headers":response.headers,"referrer":fetched.metadata.referrer,
        "requestId":fetched.request_id,"html":response.html,"bodyBytes":response.body_bytes,
        "attachment":attachment(response)})
}

fn commit_fetched(
    rt: &mut JsRuntime,
    target: u64,
    job: Job,
    fetched: Fetched,
    execution: &PollExecutionBudget,
) -> Result<Option<serde_json::Value>, String> {
    let mut receipt = receipt(&fetched);
    if job.download {
        receipt["attachment"] = true.into();
    }
    if job.download || attachment(&fetched.response) || matches!(fetched.response.status, 204 | 205)
    {
        return Ok(Some(receipt));
    }
    native_history::admit_navigation(
        &rt.op_state().borrow(),
        target,
        job.history,
        &fetched.response.final_url,
    )?;
    // Staged binding setup runs fixed engine code; authored/frame initialization
    // stays deferred until the owned execution clock has resumed.
    let installed = execution.during_trusted_setup(|| {
        let setup = navigation_deadline::TrustedSetup::enter(rt, target, job.generation)?;
        let installed = {
            deno_core::scope!(scope, rt);
            let previous = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
            let installed = install_response(scope, previous, &fetched, &job)?;
            let current = v8::Local::new(scope, &installed);
            navigation_deadline::capture_source_lease(scope, current, target, job.generation)?;
            installed
        };
        adopt_root_response(rt, target, &fetched, job.form_action)?;
        // This captured host capability resets private lifecycle state without dispatching events.
        auxiliary_pages::target_call(rt, AuxiliaryContextId(target), "documentLoading", &[])?;
        setup.finish()?;
        Ok(installed)
    })?;
    let pending = {
        deno_core::scope!(scope, rt);
        let current = v8::Local::new(scope, installed);
        let document = current
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Navigation document is unavailable")?;
        PendingInit {
            context: v8::Weak::new(scope, current),
            document: v8::Weak::new(scope, document),
            document_id: binding::document_id_of(scope, document),
            job,
            receipt,
        }
    };
    self::state(&mut rt.op_state().borrow_mut())
        .pending_init
        .insert(target, pending);
    Ok(None)
}

fn validate_pending_init(
    rt: &mut JsRuntime,
    target: u64,
    pending: &PendingInit,
) -> Result<(), String> {
    {
        deno_core::scope!(scope, rt);
        let current = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
        let context = pending
            .context
            .to_local(scope)
            .ok_or("Navigation document retired")?;
        let document = pending
            .document
            .to_local(scope)
            .ok_or("Navigation document retired")?;
        let active = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope));
        let admitted = current_admission(
            &JsRuntime::op_state_from(scope).borrow(),
            target,
            Some(&pending.job.activity),
        );
        if !admitted
            || current != context
            || context.get_slot::<FrameRetired>().is_some()
            || active != Some(document)
            || document.get_creation_context(scope) != Some(context)
            || binding::document_id_of(scope, document) != pending.document_id
        {
            return Err("Navigation document closed or superseded".into());
        }
    }
    Ok(())
}

fn finish_pending_init(
    rt: &mut JsRuntime,
    target: u64,
    pending: &PendingInit,
) -> Result<(), String> {
    validate_pending_init(rt, target, pending)?;
    navigation_deadline::run_deferred_frames(rt)?;
    validate_pending_init(rt, target, pending)?;
    {
        deno_core::scope!(scope, rt);
        let current = pending
            .context
            .to_local(scope)
            .ok_or("Navigation document retired")?;
        let scope = &mut v8::ContextScope::new(scope, current);
        let bootstrap = auxiliary_pages::bootstrap_for_context(scope, current);
        run_navigation_init(scope, current, &bootstrap)?;
    }
    validate_pending_init(rt, target, pending)?;
    let id = AuxiliaryContextId(target);
    let promise =
        auxiliary_pages::execute_target(rt, id, "return __tsNs.hydrate(300,200000,false)", true)?;
    validate_pending_init(rt, target, pending)?;
    let shared = rt.op_state();
    let mut shared = shared.borrow_mut();
    let state = self::state(&mut shared);
    state.loading.insert(
        target,
        Loading {
            deadline: pending.job.deadline,
            _activity: pending.job.activity.clone(),
            generation: pending.job.generation,
            promise,
            phase: LoadPhase::Parsing,
        },
    );
    Ok(())
}

fn record_commit(
    rt: &mut JsRuntime,
    target: u64,
    job: &Job,
    result: Result<serde_json::Value, String>,
    terminal: Result<(), ActionTerminalError>,
) {
    record_result(
        rt,
        target,
        job.generation,
        job.activity.navigation_revision(),
        result,
        terminal,
    );
}
fn record_result(
    rt: &mut JsRuntime,
    target: u64,
    generation: u64,
    revision: Option<u64>,
    result: Result<serde_json::Value, String>,
    terminal: Result<(), ActionTerminalError>,
) {
    let shared = rt.op_state();
    let mut shared = shared.borrow_mut();
    let state = self::state(&mut shared);
    if let Some(revision) = revision {
        state.action_commits.insert(target, (revision, terminal));
    }
    if state.waiters.contains(&generation) {
        state.results.insert(generation, result);
    }
}

fn promise_result(
    rt: &mut JsRuntime,
    target: u64,
    value: &v8::Global<v8::Value>,
) -> Result<bool, String> {
    deno_core::scope!(scope, rt);
    let context = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let value = v8::Local::new(scope, value);
    let Ok(promise) = v8::Local::<v8::Promise>::try_from(value) else {
        return Ok(true);
    };
    match promise.state() {
        v8::PromiseState::Pending => Ok(false),
        v8::PromiseState::Fulfilled => Ok(true),
        v8::PromiseState::Rejected => Err(promise.result(scope).to_rust_string_lossy(scope)),
    }
}

fn advance_loads(rt: &mut JsRuntime, owner: Option<u64>) -> Result<(), String> {
    let pending = {
        let shared = rt.op_state();
        let mut shared = shared.borrow_mut();
        self::state(&mut shared)
            .loading
            .iter()
            .filter(|(id, _)| owner.is_none_or(|owner| owner == **id))
            .map(|(id, load)| (*id, load.promise.clone(), load.phase, load.generation))
            .collect::<Vec<_>>()
    };
    for (target, promise, phase, generation) in pending {
        match promise_result(rt, target, &promise) {
            Ok(false) => continue,
            Ok(true) => (),
            Err(error) => {
                report_target_error(rt, target, &error);
                let shared = rt.op_state();
                self::state(&mut shared.borrow_mut())
                    .loading
                    .remove(&target);
                continue;
            }
        }
        let id = AuxiliaryContextId(target);
        let next = match phase {
            LoadPhase::Parsing => {
                auxiliary_pages::target_call(rt, id, "dispatchDocumentInteractive", &[])?;
                navigation_deadline::finish_source_goal(
                    rt,
                    target,
                    generation,
                    navigation_deadline::ExecutionGoal::Interactive,
                );
                Some(auxiliary_pages::execute_target(
                    rt,
                    id,
                    "return __tsNs.waitForDocumentResources()",
                    true,
                )?)
            }
            LoadPhase::Resources => {
                auxiliary_pages::target_call(rt, id, "dispatchDocumentComplete", &[])?;
                navigation_deadline::finish_source_goal(
                    rt,
                    target,
                    generation,
                    navigation_deadline::ExecutionGoal::Complete,
                );
                None
            }
        };
        let shared = rt.op_state();
        let mut shared = shared.borrow_mut();
        let state = self::state(&mut shared);
        if let Some(promise) = next {
            if let Some(load) = state.loading.get_mut(&target) {
                load.promise = promise;
                load.phase = LoadPhase::Resources;
            }
        } else {
            state.loading.remove(&target);
        }
    }
    Ok(())
}

impl PageSession {
    pub fn has_pending_auxiliary_work(&self) -> bool {
        let shared = self.rt.op_state();
        let shared = shared.borrow();
        pending(&shared)
            || shared.borrow::<auxiliary_pages::Pages>().pending_count() > 0
            || native_history::has_tasks(&shared)
    }

    /// One interruptible actor turn. The jobs and hydration phases remain owned
    /// by OpState if the caller is dropped to service another target's command.
    pub(super) async fn service_auxiliary_navigation(&mut self) -> Result<(), String> {
        self.service_auxiliary_navigation_scoped(None, None).await
    }

    async fn service_auxiliary_navigation_scoped(
        &mut self,
        owner: Option<u64>,
        waiter: Option<u64>,
    ) -> Result<(), String> {
        // One service turn must not outlive the caller's navigation deadline:
        // otherwise an iframe init `while(true)` runs the session's 10s guard
        // even though the outer `page.goto({timeout:30})` only budgeted 30ms
        // (playwright-shim navigation-deadline.test.mjs explicitly asserts
        // this). Cap PollExecutionBudget at the deadline remaining for the
        // waiter's generation when we know it.
        let deadline = waiter.and_then(|generation| {
            owner.and_then(|target| {
                let shared = self.rt.op_state();
                let state = shared.borrow();
                state.try_borrow::<State>().and_then(|state| {
                    state
                        .jobs
                        .get(&target)
                        .filter(|job| job.generation == generation)
                        .map(|job| job.deadline)
                        .or_else(|| {
                            state
                                .pending_init
                                .get(&target)
                                .filter(|init| init.job.generation == generation)
                                .map(|init| init.job.deadline)
                        })
                        .or_else(|| {
                            state
                                .loading
                                .get(&target)
                                .filter(|load| load.generation == generation)
                                .map(|load| load.deadline)
                        })
                })
            })
        });
        let budget = deadline.map_or(self.budget_ms, |deadline| {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            self.budget_ms
                .min(u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX))
                .max(1)
        });
        // When the caller is driving a canceled operation forward (waiter is
        // None — a one-shot poll, not a navigate wait) the host cancel flag
        // is signaling the canceled op, not this service turn. Honoring it
        // would terminate the drain before the canceled op observed the
        // flag and reported "canceled", surfacing as "Execution interrupted
        // by the session execution budget" from this path instead.
        let execution = if waiter.is_some() {
            PollExecutionBudget::new(self.rt.v8_isolate(), budget)
        } else {
            PollExecutionBudget::without_cancellation(self.rt.v8_isolate(), budget)
        };
        let deadline_exceeded = std::sync::atomic::AtomicBool::new(false);
        let key = self.rt.activation_key();
        let result = key
            .during(with_async_execution_budget(
                true,
                budget,
                &deadline_exceeded,
                execution.run(self.service_auxiliary_navigation_active(owner, waiter, &execution)),
            ))
            .await;
        let interrupted = execution.interrupted();
        let stopped = execution.stopped_at_boundary()
            || deadline_exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(execution);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let result = if interrupted {
            Err("Execution interrupted by the session execution budget".into())
        } else if stopped {
            // Jobs and phases stay in OpState; only their actual goal publishes a receipt.
            Ok(())
        } else {
            result
        };
        let result = self.finish_history_command(result);
        if interrupted {
            Err("Execution interrupted by the session execution budget".into())
        } else {
            result
        }
    }

    fn has_pending_auxiliary_work_for(&self, owner: Option<u64>) -> bool {
        match owner {
            Some(target) => self
                .rt
                .op_state()
                .borrow()
                .try_borrow::<State>()
                .is_some_and(|state| {
                    state.jobs.contains_key(&target)
                        || state.loading.contains_key(&target)
                        || state.pending_init.contains_key(&target)
                }),
            None => self.has_pending_auxiliary_work(),
        }
    }

    fn start_queued_auxiliary_navigations(&mut self, owner: Option<u64>) -> Result<(), String> {
        loop {
            let navigation = {
                let shared = self.rt.op_state();
                let mut state = shared.borrow_mut();
                match owner {
                    Some(target) => auxiliary_pages::next_navigation_for(&mut state, target),
                    None => auxiliary_pages::next_navigation(&mut state),
                }
            };
            let Some(navigation) = navigation else {
                break;
            };
            if !current_admission(
                &self.rt.op_state().borrow(),
                navigation.target.0,
                navigation.activity.as_ref(),
            ) {
                continue;
            }
            if navigate_self_hyperlink_fragment(&mut self.rt, &navigation)? {
                continue;
            }
            let mode = navigation.history_mode.unwrap_or(if navigation.replace {
                HistoryMode::Replace
            } else {
                HistoryMode::Push
            });
            start(&mut self.rt, navigation, mode, self.budget_ms)?;
        }
        Ok(())
    }

    async fn service_auxiliary_navigation_active(
        &mut self,
        owner: Option<u64>,
        waiter: Option<u64>,
        execution: &PollExecutionBudget,
    ) -> Result<(), String> {
        self.start_queued_auxiliary_navigations(owner)?;
        let init = {
            let shared = self.rt.op_state();
            let mut shared = shared.borrow_mut();
            let state = self::state(&mut shared);
            let target = state
                .pending_init
                .keys()
                .copied()
                .find(|target| owner.is_none_or(|owner| owner == *target));
            target.and_then(|target| {
                state
                    .pending_init
                    .remove(&target)
                    .map(|init| (target, init))
            })
        };
        if let Some((target, init)) = init {
            // Removal before guest entry makes a hard-interrupted initializer non-replayable.
            let result = finish_pending_init(&mut self.rt, target, &init).map(|()| init.receipt);
            let terminal = result
                .as_ref()
                .map(|_| ())
                .map_err(|error| ActionTerminalError::Driver(error.clone()));
            record_commit(&mut self.rt, target, &init.job, result, terminal);
            return Ok(());
        }
        // Graph callbacks must settle the owning document's bootstrap before
        // the next navigation poll; otherwise ready stages cause a busy loop.
        if drive_pending_module_stage_for(&mut self.rt, owner)? {
            return Ok(());
        }
        if !self.has_pending_auxiliary_work_for(owner) {
            return Ok(());
        }
        self.rt.v8_isolate().perform_microtask_checkpoint();
        let mut timer_wake = None;
        let completed = std::future::poll_fn(|cx| {
            // Drain microtasks at the top of every poll iteration so a
            // resolver.resolve queued by a previous iteration (e.g.
            // run_pending_classic_script) runs and wakes hydrate's await
            // before we re-evaluate the load-phase promise state.
            self.rt.v8_isolate().perform_microtask_checkpoint();
            let host_task = background_work::ready_tasks_for(&mut self.rt, owner)?
                || poll_auxiliary_document_tasks(&mut self.rt, owner, cx, &mut timer_wake)?;
            let ready = {
                let shared = self.rt.op_state();
                let mut shared = shared.borrow_mut();
                poll_fetches(self::state(&mut shared), cx, owner)
            };
            let event = self.rt.poll_event_loop(cx, Default::default());
            if let Poll::Ready(Err(error)) = event {
                return Poll::Ready(Err(error.to_string()));
            }
            // Flush microtasks that poll_event_loop queued (e.g. hydrate's
            // await continuation after a classic script's resolver fired).
            // Without this, the load-phase promise observed by advance_loads
            // stays Pending for the whole service budget.
            self.rt.v8_isolate().perform_microtask_checkpoint();
            let loads = {
                let shared = self.rt.op_state();
                let mut shared = shared.borrow_mut();
                self::state(&mut shared)
                    .loading
                    .iter()
                    .filter(|(target, _)| owner.is_none_or(|owner| owner == **target))
                    .map(|(target, load)| (*target, load.promise.clone()))
                    .collect::<Vec<_>>()
            };
            let settled = loads.iter().any(|(target, promise)| {
                !matches!(promise_result(&mut self.rt, *target, promise), Ok(false))
            });
            // Guest callbacks can close a target during either checkpoint. Wake
            // only this driver's result; a peer's result must not settle its wait.
            let terminal = waiter.is_some_and(|generation| {
                self.rt
                    .op_state()
                    .borrow()
                    .borrow::<State>()
                    .results
                    .contains_key(&generation)
            });
            if terminal
                || !self.has_pending_auxiliary_work_for(owner)
                || !ready.is_empty()
                || settled
                || host_task
                || has_pending_frame_work(&self.rt, owner)
            {
                Poll::Ready(Ok(ready))
            } else {
                Poll::Pending
            }
        })
        .await?;
        for (target, job, fetched) in completed {
            match fetched {
                Ok(fetched) => {
                    let generation = job.generation;
                    let revision = job.activity.navigation_revision();
                    let result = commit_fetched(&mut self.rt, target, job, fetched, execution);
                    if let Some(result) = result.transpose() {
                        let terminal = result
                            .as_ref()
                            .map(|_| ())
                            .map_err(|error| ActionTerminalError::Driver(error.clone()));
                        record_result(&mut self.rt, target, generation, revision, result, terminal);
                    }
                }
                Err(error) => {
                    let (error, terminal) = match error {
                        NavigationFetchError::Failed(error) => {
                            (error.clone(), ActionTerminalError::Navigation(error))
                        }
                        NavigationFetchError::Deadline => {
                            let error =
                                "Native target navigation exceeded session budget".to_owned();
                            (error.clone(), ActionTerminalError::Driver(error))
                        }
                    };
                    record_commit(&mut self.rt, target, &job, Err(error), Err(terminal));
                }
            }
        }
        if !navigation_deadline::expired(&self.rt) {
            advance_loads(&mut self.rt, owner)?;
        }
        Ok(())
    }

    pub async fn navigate_target(
        &mut self,
        target: u64,
        url: &str,
        history: &str,
    ) -> Result<String, String> {
        self.navigate_target_with_options(target, url, history, "{}")
            .await
    }

    fn parse_target_navigation_options(
        &mut self,
        target: u64,
        options: &str,
    ) -> Result<NavigationOptions, String> {
        navigation_deadline::reconcile_expired_source_modules(&mut self.rt, target)?;
        serde_json::from_str(options)
            .map_err(|error| format!("Invalid target navigation options: {error}"))
    }

    pub async fn navigate_target_with_options(
        &mut self,
        target: u64,
        url: &str,
        history: &str,
        options: &str,
    ) -> Result<String, String> {
        let options = self.parse_target_navigation_options(target, options)?;
        if options.wait_until.as_deref().is_some_and(|value| {
            !matches!(
                value,
                "commit" | "domcontentloaded" | "load" | "networkidle"
            )
        }) {
            return Err("Unsupported target navigation waitUntil".into());
        }
        let goal = navigation_deadline::ExecutionGoal::requested(options.wait_until.as_deref());
        let budget = options
            .timeout_ms
            .filter(|value| *value > 0)
            .unwrap_or(self.budget_ms);
        let (navigation, mode) = {
            let _activation = self.rt.activation_key().enter();
            deno_core::scope!(scope, self.rt);
            let context = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
            let source = binding::auxiliary_context_identity(context)
                .ok_or("Target identity is unavailable")?
                .id;
            let mut snapshot = SourceSnapshot::capture(scope, context, source)?;
            let reload = options.reload;
            snapshot.request = options.into_request_plan();
            let mode = native_history::resolve_mode(
                &JsRuntime::op_state_from(scope).borrow(),
                target,
                history,
                reload,
            )?;
            let resolved = if let HistoryMode::Traverse(row) = mode {
                native_history::traversal_url(
                    &JsRuntime::op_state_from(scope).borrow(),
                    target,
                    row,
                )?
            } else {
                resolve(&snapshot.source, url).ok_or("Invalid target navigation URL")?
            };
            (
                auxiliary_pages::Navigation {
                    leave_permit: None,
                    target: source,
                    url: resolved,
                    noreferrer: false,
                    replace: false,
                    history_mode: None,
                    snapshot,
                    activity: None,
                },
                mode,
            )
        };
        if let Some(receipt) = self.same_document_history_receipt(target, mode, budget)? {
            return Ok(receipt);
        }
        if let Some(receipt) = self.same_document_fragment_receipt(&navigation, mode, budget)? {
            return Ok(receipt);
        }
        let generation = start(&mut self.rt, navigation, mode, budget)?;
        self.wait_target_navigation(target, generation, budget, None, goal)
            .await
    }

    /// Like [`Self::navigate_target_with_options`], but returns at commit
    /// without awaiting the lifecycle goal. The requested `waitUntil` still
    /// sets the source lease's goal (so a `Complete` clock is installed and
    /// drives the source budget), and control returns as soon as the
    /// navigation commits. Tests use this to observe in-flight loading
    /// sources — e.g. module scripts whose top-level await never settles
    /// on its own.
    #[cfg(test)]
    pub(crate) async fn navigate_target_at_commit(
        &mut self,
        target: u64,
        url: &str,
        history: &str,
        options: &str,
    ) -> Result<String, String> {
        let options = self.parse_target_navigation_options(target, options)?;
        if options.wait_until.as_deref().is_some_and(|value| {
            !matches!(
                value,
                "commit" | "domcontentloaded" | "load" | "networkidle"
            )
        }) {
            return Err("Unsupported target navigation waitUntil".into());
        }
        let goal = navigation_deadline::ExecutionGoal::requested(options.wait_until.as_deref());
        let budget = options
            .timeout_ms
            .filter(|value| *value > 0)
            .unwrap_or(self.budget_ms);
        let (navigation, mode) = {
            let _activation = self.rt.activation_key().enter();
            deno_core::scope!(scope, self.rt);
            let context = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
            let source = binding::auxiliary_context_identity(context)
                .ok_or("Target identity is unavailable")?
                .id;
            let mut snapshot = SourceSnapshot::capture(scope, context, source)?;
            let reload = options.reload;
            snapshot.request = options.into_request_plan();
            let mode = native_history::resolve_mode(
                &JsRuntime::op_state_from(scope).borrow(),
                target,
                history,
                reload,
            )?;
            let resolved = if let HistoryMode::Traverse(row) = mode {
                native_history::traversal_url(
                    &JsRuntime::op_state_from(scope).borrow(),
                    target,
                    row,
                )?
            } else {
                resolve(&snapshot.source, url).ok_or("Invalid target navigation URL")?
            };
            (
                auxiliary_pages::Navigation {
                    leave_permit: None,
                    target: source,
                    url: resolved,
                    noreferrer: false,
                    replace: false,
                    history_mode: None,
                    snapshot,
                    activity: None,
                },
                mode,
            )
        };
        if let Some(receipt) = self.same_document_history_receipt(target, mode, budget)? {
            return Ok(receipt);
        }
        if let Some(receipt) = self.same_document_fragment_receipt(&navigation, mode, budget)? {
            return Ok(receipt);
        }
        let generation = start(&mut self.rt, navigation, mode, budget)?;
        self.wait_target_navigation_commit(target, generation, budget, goal)
            .await
    }

    fn same_document_fragment_receipt(
        &mut self,
        navigation: &auxiliary_pages::Navigation,
        mode: HistoryMode,
        budget: u64,
    ) -> Result<Option<String>, String> {
        if !matches!(mode, HistoryMode::Push | HistoryMode::Replace)
            || navigation.snapshot.request.form_action
            || navigation.snapshot.request.body.is_some()
            || navigation
                .snapshot
                .request
                .method
                .as_deref()
                .is_some_and(|method| method != "GET")
        {
            return Ok(None);
        }
        let url = ModuleSpecifier::parse(&navigation.url).map_err(|error| error.to_string())?;
        let _activation = self.rt.activation_key().enter();
        let watchdog = Watchdog::start(self.rt.v8_isolate(), budget);
        let result = (|| {
            deno_core::scope!(scope, self.rt);
            let context = auxiliary_pages::context(scope, navigation.target)?;
            if !window_proxy::navigate_fragment(
                scope,
                context,
                &url,
                matches!(mode, HistoryMode::Replace),
            ) {
                return Ok(None);
            }
            Ok(Some(serde_json::json!({"sameDocument":true,"finalUrl":window_proxy::location_url(context).ok_or("Native fragment Location unavailable")?}).to_string()))
        })();
        let exceeded = watchdog.exceeded.clone();
        drop(watchdog);
        if exceeded.load(std::sync::atomic::Ordering::Relaxed) {
            if !Watchdog::any_active(self.rt.v8_isolate()) {
                self.rt.v8_isolate().cancel_terminate_execution();
            }
            return Err("Native fragment navigation exceeded its execution deadline".into());
        }
        self.finish_history_command(result)
    }

    fn same_document_history_receipt(
        &mut self,
        target: u64,
        mode: HistoryMode,
        budget: u64,
    ) -> Result<Option<String>, String> {
        match mode {
            HistoryMode::Traverse(row) => self.traverse_same_history_group(target, row, budget),
            _ => Ok(None),
        }
    }

    pub(super) async fn navigate_form_target(
        &mut self,
        target: u64,
        pending: form_submission::Pending,
    ) -> Result<String, String> {
        self.navigate_form_target_scoped(target, pending, false)
            .await
    }

    pub(super) async fn navigate_form_target_scoped(
        &mut self,
        target: u64,
        pending: form_submission::Pending,
        owned_completion: bool,
    ) -> Result<String, String> {
        let generation = self.start_form_target(target, pending)?;
        let receipt = self
            .wait_target_navigation(
                target,
                generation,
                self.budget_ms,
                owned_completion.then_some(target),
                navigation_deadline::ExecutionGoal::Commit,
            )
            .await?;
        while !owned_completion
            && self
                .rt
                .op_state()
                .borrow()
                .borrow::<State>()
                .loading
                .contains_key(&target)
        {
            self.service_auxiliary_navigation_scoped(owned_completion.then_some(target), None)
                .await?;
        }
        Ok(receipt)
    }

    fn start_form_target(
        &mut self,
        target: u64,
        pending: form_submission::Pending,
    ) -> Result<u64, String> {
        let identity = AuxiliaryContextId(target);
        let snapshot = SourceSnapshot {
            source: pending.source,
            policy: pending.policy,
            referrer_policy: pending.referrer_policy,
            user_activation: pending.user_activation,
            self_hyperlink: false,
            download_name: None,
            download_frame: None,
            request: RequestPlan {
                method: Some(pending.plan.method),
                body: pending.plan.body,
                headers: pending.plan.headers,
                referer: None,
                form_action: true,
                driver_navigation: false,
            },
        };
        let navigation = auxiliary_pages::Navigation {
            leave_permit: pending.leave_permit,
            target: identity,
            url: pending.plan.url,
            noreferrer: false,
            replace: false,
            history_mode: None,
            snapshot,
            activity: pending.activity,
        };
        start(&mut self.rt, navigation, HistoryMode::Push, self.budget_ms)
    }

    /// Admit accepted native forms before yielding an interruptible actor turn.
    /// Jobs retain the request; dropping a background poll cannot cancel or replay it.
    pub(super) fn admit_actor_form_navigations(&mut self) -> Result<(), String> {
        self.admit_actor_form_navigations_scoped(None)
    }

    fn admit_actor_form_navigations_scoped(&mut self, owner: Option<u64>) -> Result<(), String> {
        if !self
            .rt
            .op_state()
            .borrow()
            .borrow::<auxiliary_pages::Pages>()
            .enabled
        {
            return Ok(());
        }
        loop {
            let pending = {
                let shared = self.rt.op_state();
                let mut state = shared.borrow_mut();
                let queue = state.borrow_mut::<form_submission::Queue>();
                match owner {
                    Some(_) => queue.take_native_for(owner),
                    None => queue.take_native(),
                }
            };
            let Some((target, pending)) = pending else {
                return Ok(());
            };
            if !current_admission(
                &self.rt.op_state().borrow(),
                target,
                pending.activity.as_ref(),
            ) {
                continue;
            }
            if let Err(error) = self.start_form_target(target, pending) {
                report_target_error(&mut self.rt, target, &error);
                if owner.is_some() {
                    return Err(error);
                }
            }
        }
    }

    async fn wait_target_navigation(
        &mut self,
        target: u64,
        generation: u64,
        budget: u64,
        owner: Option<u64>,
        goal: navigation_deadline::ExecutionGoal,
    ) -> Result<String, String> {
        self.wait_target_navigation_classified(target, generation, budget, owner, None, goal)
            .await
            .map_err(|error| match error {
                NavigationWaitError::Navigation(error) | NavigationWaitError::Driver(error) => {
                    error
                }
            })
    }

    /// Drive a target navigation only until commit (the receipt appears) and
    /// return it, without entering the lifecycle-goal wait. The driver's
    /// [`DriverDeadline`] still installs under the requested goal so the
    /// source lease carries the right goal and clock. Test-only.
    #[cfg(test)]
    async fn wait_target_navigation_commit(
        &mut self,
        target: u64,
        generation: u64,
        budget: u64,
        goal: navigation_deadline::ExecutionGoal,
    ) -> Result<String, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget);
        let shared = self.rt.op_state();
        self::state(&mut shared.borrow_mut())
            .waiters
            .insert(generation);
        let mut waiter = NavigationWaiter {
            state: shared,
            generation,
            completed: false,
        };
        let key = self.rt.activation_key();
        let watchdog = navigation_deadline::DriverDeadline::start(
            &mut self.rt,
            budget,
            generation,
            target,
            goal,
        );
        let result = key
            .during(tokio::time::timeout_at(
                tokio::time::Instant::from_std(deadline),
                async {
                    loop {
                        let result = {
                            let shared = self.rt.op_state();
                            let mut shared = shared.borrow_mut();
                            self::state(&mut shared).results.remove(&generation)
                        };
                        if let Some(result) = result {
                            return result.map(|receipt| receipt.to_string());
                        }
                        self.service_auxiliary_navigation_scoped(None, Some(generation))
                            .await?;
                    }
                },
            ))
            .await;
        let exceeded = watchdog.exceeded();
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let caller_expired = exceeded || result.is_err();
        let result = if exceeded {
            Err(format!("Target navigation timeout after {budget}ms"))
        } else {
            result.unwrap_or_else(|_| Err(format!("Target navigation timeout after {budget}ms")))
        };
        let cleanup = self.finish_history_command(Ok(()));
        let classified = finish_navigation_wait(
            result.map_err(NavigationWaitError::Driver),
            cleanup,
            caller_expired,
        );
        let result = classified.map_err(|error| match error {
            NavigationWaitError::Navigation(error) | NavigationWaitError::Driver(error) => error,
        });
        waiter.completed = result.is_ok();
        result
    }

    async fn await_navigation_goal(
        &mut self,
        target: u64,
        generation: u64,
        owner: Option<u64>,
        goal: navigation_deadline::ExecutionGoal,
        receipt: serde_json::Value,
    ) -> Result<String, NavigationWaitError> {
        if !receipt_needs_lifecycle_goal(&receipt, goal) {
            return Ok(receipt.to_string());
        }
        loop {
            if navigation_deadline::driver_goal_reached(&mut self.rt, target, generation, goal)
                .map_err(NavigationWaitError::Driver)?
            {
                return Ok(receipt.to_string());
            }
            if !self.has_pending_auxiliary_work_for(Some(target)) {
                // The lifecycle event (DOMContentLoaded / load) already
                // dispatched and the loading-state machine already tore
                // down, but deno-core's ModuleMap can still report
                // pending_work true for a residual tick after a TLA
                // module's eval record resolves. Treat a dispatched goal
                // in this state as settled — the navigation is done, only
                // the module-map residue is holding driver_goal_reached
                // false. A truly stuck page never dispatches the goal so
                // this branch does not fire and the outer timeout_at still
                // catches it.
                if navigation_deadline::force_settle_dispatched_goal(
                    &mut self.rt,
                    target,
                    generation,
                    goal,
                )
                .map_err(NavigationWaitError::Driver)?
                {
                    return Ok(receipt.to_string());
                }
                return Err(NavigationWaitError::Driver(
                    "Navigation ended before its requested lifecycle goal".into(),
                ));
            }
            self.service_auxiliary_navigation_scoped(owner, Some(generation))
                .await
                .map_err(NavigationWaitError::Driver)?;
        }
    }

    async fn wait_target_navigation_classified(
        &mut self,
        target: u64,
        generation: u64,
        budget: u64,
        owner: Option<u64>,
        admission: Option<u64>,
        goal: navigation_deadline::ExecutionGoal,
    ) -> Result<String, NavigationWaitError> {
        let deadline = {
            let shared = self.rt.op_state();
            let state = shared.borrow();
            state.try_borrow::<State>().and_then(|state| {
                state
                    .jobs
                    .get(&target)
                    .filter(|job| job.generation == generation)
                    .map(|job| job.deadline)
                    .or_else(|| {
                        state
                            .pending_init
                            .get(&target)
                            .filter(|init| init.job.generation == generation)
                            .map(|init| init.job.deadline)
                    })
                    .or_else(|| {
                        state
                            .loading
                            .get(&target)
                            .filter(|load| load.generation == generation)
                            .map(|load| load.deadline)
                    })
            })
        }
        .unwrap_or_else(|| std::time::Instant::now() + std::time::Duration::from_millis(budget));
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let budget = budget.min(u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX));
        let shared = self.rt.op_state();
        self::state(&mut shared.borrow_mut())
            .waiters
            .insert(generation);
        let mut waiter = NavigationWaiter {
            state: shared,
            generation,
            completed: false,
        };
        let key = self.rt.activation_key();
        let watchdog = navigation_deadline::DriverDeadline::start(
            &mut self.rt,
            budget,
            generation,
            target,
            goal,
        );
        let result = key
            .during(tokio::time::timeout_at(
                tokio::time::Instant::from_std(deadline),
                async {
                    loop {
                        let result = {
                            let shared = self.rt.op_state();
                            let mut shared = shared.borrow_mut();
                            self::state(&mut shared).results.remove(&generation)
                        };
                        if let Some(result) = result {
                            let receipt=result.map_err(|error| {
                                let navigation_failure = owner.zip(admission).is_some_and(|(target, serial)| {
                                    let shared = self.rt.op_state();
                                    let shared = shared.borrow();
                                    matches!(shared.borrow::<State>().action_commits.get(&target),
                                        Some((revision, Err(ActionTerminalError::Navigation(_)))) if *revision == serial)
                                });
                                if navigation_failure { NavigationWaitError::Navigation(error) }
                                else { NavigationWaitError::Driver(error) }
                            })?;
                            return self.await_navigation_goal(target,generation,owner,goal,receipt).await;
                        }
                        self.service_auxiliary_navigation_scoped(owner, Some(generation)).await.map_err(NavigationWaitError::Driver)?;
                    }
                },
            ))
            .await;
        let exceeded = watchdog.exceeded();
        let unfinished = exceeded.then(|| watchdog.unfinished_frames());
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        if let Some(frames) = unfinished {
            let _activation = key.enter();
            frames.retire(&mut self.rt);
        }
        let caller_expired = exceeded || result.is_err();
        let result = if exceeded {
            Err(NavigationWaitError::Driver(format!(
                "Target navigation timeout after {budget}ms"
            )))
        } else {
            result.unwrap_or_else(|_| {
                Err(NavigationWaitError::Driver(format!(
                    "Target navigation timeout after {budget}ms"
                )))
            })
        };
        let cleanup = self.finish_history_command(Ok(()));
        let result = finish_navigation_wait(result, cleanup, caller_expired);
        waiter.completed = result.is_ok();
        result
    }
}

fn receipt_needs_lifecycle_goal(
    receipt: &serde_json::Value,
    goal: navigation_deadline::ExecutionGoal,
) -> bool {
    goal != navigation_deadline::ExecutionGoal::Commit
        && receipt["attachment"] != true
        && !matches!(receipt["status"].as_u64(), Some(204 | 205))
}

struct NavigationWaiter {
    state: Rc<RefCell<OpState>>,
    generation: u64,
    completed: bool,
}
impl Drop for NavigationWaiter {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        let state = self::state(&mut state);
        state.waiters.remove(&self.generation);
        state.results.remove(&self.generation);
        if !self.completed {
            state
                .jobs
                .retain(|_, job| job.generation != self.generation);
            state
                .loading
                .retain(|_, load| load.generation != self.generation);
            state
                .pending_init
                .retain(|_, init| init.job.generation != self.generation);
        }
    }
}

struct RequestCompletion {
    log: NetworkLog,
    trace: std::sync::Arc<FetchResponseTrace>,
    context: serde_json::Value,
    url: String,
    method: String,
    finished: bool,
}
impl Drop for RequestCompletion {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let error = "Native navigation cancelled or failed before body completion";
        if let Some(id) = self.trace.last_id() {
            self.log.push(
                serde_json::json!({"event":"responsebody","id":id,"error":error,
                "bodyIncomplete":false,"bodyUnavailable":true}),
            );
        } else {
            let id = self.log.next_id();
            self.log.push(
                serde_json::json!({"event":"response","id":id,"url":self.url,
                "method":self.method,"context":self.context,"status":0,"ok":false,
                "error":error,"headers":[],"body":"","bodyBytes":[],"bodyIncomplete":false}),
            );
        }
    }
}

fn report_target_error(rt: &mut JsRuntime, target: u64, message: &str) {
    deno_core::scope!(scope, rt);
    let Ok(context) = auxiliary_pages::context(scope, AuxiliaryContextId(target)) else {
        return;
    };
    let frame = request_frame_metadata(scope, context, None);
    let shared = JsRuntime::op_state_from(scope);
    shared
        .borrow()
        .borrow::<NetworkLog>()
        .push(serde_json::json!({
            "event":"pageerror","name":"Error","message":message,"context":{"frame":frame}
        }));
}

fn report_scope_error<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    message: &str,
) {
    let frame = request_frame_metadata(scope, context, None);
    JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<NetworkLog>()
        .push(serde_json::json!({
            "event":"pageerror","name":"Error","message":message,"context":{"frame":frame}
        }));
}

fn check_navigation_init_owner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<(), String> {
    let policy = context
        .get_slot::<CspHandle>()
        .ok_or("Native navigation init CSP owner unavailable")?;
    let known_policy = JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<CspContexts>()
        .0
        .contains_key(&policy.id);
    if scope.get_current_context() != context
        || context
            .get_slot::<private_boundary::Infrastructure>()
            .is_some()
        || context.get_slot::<FrameRetired>().is_some()
        || !known_policy
        || !binding::auxiliary_context_identity(context).is_some_and(|identity| !identity.closed)
    {
        return Err("Native navigation init owner is closed or invalid".into());
    }
    Ok(())
}

fn run_navigation_init<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    bootstrap: &AuxiliaryBootstrap,
) -> Result<(), String> {
    check_navigation_init_owner(scope, context)?;
    v8::tc_scope!(let scope, scope);
    if !binding::run_auxiliary_init_scripts(scope, context) {
        let error = scope
            .exception()
            .map(|error| error.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "Auxiliary document init script failed".into());
        report_scope_error(scope, context, &error);
        scope.reset();
    }
    if !bootstrap.engine_init_script.is_empty() {
        crate::browser_env::run_engine_script(scope, &bootstrap.engine_init_script)
            .ok_or("Auxiliary driver bootstrap failed")?;
    }
    if bootstrap.init_script.is_empty() {
        return Ok(());
    }
    let source = v8::String::new(scope, &bootstrap.init_script)
        .ok_or("Auxiliary init source allocation failed")?;
    if v8::Script::compile(scope, source, None)
        .and_then(|script| script.run(scope))
        .is_none()
    {
        if scope.is_execution_terminating() {
            return Err("Auxiliary init exceeded execution budget".into());
        }
        let error = scope
            .exception()
            .map(|error| error.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "Auxiliary document init script failed".into());
        report_scope_error(scope, context, &error);
        scope.reset();
        if auxiliary_pages::has_configured_guest_init(scope, context) {
            return Err(format!("Configured guest init failed: {error}"));
        }
    }
    Ok(())
}

struct FailAuxiliaryBackingForTesting;
impl PageSession {
    /// Inject a host installation fault after real DOM creation, before backing commit.
    #[doc(hidden)]
    pub fn fail_next_auxiliary_backing_for_testing(&mut self, target: u64) -> Result<(), String> {
        let _activation = self.rt.activation_key().enter();
        deno_core::scope!(scope, self.rt);
        let context = auxiliary_pages::context(scope, AuxiliaryContextId(target))?;
        context.set_slot(Rc::new(FailAuxiliaryBackingForTesting));
        Ok(())
    }
}

impl PageSession {
    pub(super) async fn finish_target_navigation_since(
        &mut self,
        target: u64,
        baseline: u64,
    ) -> Result<ActionCompletion, String> {
        let latest = self
            .rt
            .op_state()
            .borrow()
            .borrow::<NetworkLog>()
            .current_navigation_revision(target)
            .ok_or("Native navigation tracking is invalid")?;
        if latest <= baseline {
            return Ok(ActionCompletion::Released);
        }
        let pending = auxiliary_pages::next_navigation_for_since(
            &mut self.rt.op_state().borrow_mut(),
            target,
            latest - 1,
        );
        if let Some(navigation) = pending {
            if navigation.snapshot.self_hyperlink
                && self.finish_action_hyperlink_fragment(&navigation)?
            {
                return Ok(ActionCompletion::Released);
            }
            let mode = navigation.history_mode.unwrap_or(if navigation.replace {
                HistoryMode::Replace
            } else {
                HistoryMode::Push
            });
            let generation = start(&mut self.rt, navigation, mode, self.budget_ms)?;
            return self
                .wait_action_navigation(target, generation, latest)
                .await;
        }
        let generation = {
            let shared = self.rt.op_state();
            let mut shared = shared.borrow_mut();
            self::state(&mut shared)
                .jobs
                .get(&target)
                .filter(|job| {
                    job.activity
                        .navigation_revision()
                        .is_some_and(|revision| revision == latest)
                })
                .map(|job| job.generation)
                .or_else(|| {
                    self::state(&mut shared)
                        .pending_init
                        .get(&target)
                        .filter(|init| init.job.activity.navigation_revision() == Some(latest))
                        .map(|init| init.job.generation)
                })
        };
        if let Some(generation) = generation {
            return self
                .wait_action_navigation(target, generation, latest)
                .await;
        }
        self.action_terminal_outcome(target, latest)
    }

    fn finish_action_hyperlink_fragment(
        &mut self,
        navigation: &auxiliary_pages::Navigation,
    ) -> Result<bool, String> {
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let result = navigate_self_hyperlink_fragment(&mut self.rt, navigation);
        let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(watchdog);
        if exceeded {
            self.rt.v8_isolate().cancel_terminate_execution();
            auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
            return Err("Execution interrupted by the session execution budget".into());
        }
        self.finish_history_command(result)
    }

    fn action_terminal_outcome(
        &mut self,
        target: u64,
        revision: u64,
    ) -> Result<ActionCompletion, String> {
        let shared = self.rt.op_state();
        let mut shared = shared.borrow_mut();
        match self::state(&mut shared).action_commits.get(&target) {
            Some((serial, Err(ActionTerminalError::Navigation(error)))) if *serial == revision => {
                Ok(ActionCompletion::NavigationFailed(error.clone()))
            }
            Some((serial, Err(ActionTerminalError::Driver(error)))) if *serial == revision => {
                Err(error.clone())
            }
            _ => Ok(ActionCompletion::Released),
        }
    }

    async fn wait_action_navigation(
        &mut self,
        target: u64,
        generation: u64,
        revision: u64,
    ) -> Result<ActionCompletion, String> {
        match self
            .wait_target_navigation_classified(
                target,
                generation,
                self.budget_ms,
                Some(target),
                Some(revision),
                navigation_deadline::ExecutionGoal::Commit,
            )
            .await
        {
            Ok(_) => self.action_terminal_outcome(target, revision),
            Err(NavigationWaitError::Navigation(error)) => {
                Ok(ActionCompletion::NavigationFailed(error))
            }
            Err(NavigationWaitError::Driver(error)) => Err(error),
        }
    }

    pub(super) async fn finish_action_form(
        &mut self,
        target: u64,
        pending: form_submission::Pending,
    ) -> Result<ActionCompletion, String> {
        let revision = pending
            .activity
            .as_ref()
            .and_then(|activity| activity.navigation_revision())
            .ok_or("Native form admission token is unavailable")?;
        let generation = self.start_form_target(target, pending)?;
        self.wait_action_navigation(target, generation, revision)
            .await
    }
}

impl PageSession {
    /// Poll one owning Page's admitted navigation without parking on its IO.
    pub(super) async fn poll_target_navigation_once(&mut self, target: u64) -> Result<(), String> {
        self.admit_actor_form_navigations_scoped(Some(target))?;
        let future = self.service_auxiliary_navigation_scoped(Some(target), None);
        let mut future = std::pin::pin!(future);
        std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
            Poll::Ready(value) => Poll::Ready(value),
            Poll::Pending => Poll::Ready(Ok(())),
        })
        .await
    }

    /// Advance admitted navigation belonging to this session's native root only.
    pub async fn poll_root_navigation_work(&mut self) -> Result<(), String> {
        if self.closed {
            return Err("Page session is closed".to_owned());
        }
        let root = self
            .auxiliary_event_log()
            .root()
            .ok_or("Native root ownership unavailable")?
            .parse::<u64>()
            .map_err(|_| "Invalid native root identity")?;
        {
            let _activation = self.rt.activation_key().enter();
            deno_core::scope!(scope, self.rt);
            let context = auxiliary_pages::context(scope, AuxiliaryContextId(root))?;
            if context.get_slot::<FrameRetired>().is_some()
                || binding::auxiliary_context_identity(context)
                    .is_none_or(|identity| identity.id.0 != root)
            {
                return Err("Native root document is closed or ownership changed".to_owned());
            }
        }
        self.admit_actor_form_navigations_scoped(Some(root))?;
        self.service_auxiliary_navigation_scoped(Some(root), None)
            .await?;
        let shared = self.rt.op_state();
        let state = shared.borrow();
        let revision = state
            .borrow::<NetworkLog>()
            .current_navigation_revision(root)
            .ok_or("Native root navigation ownership unavailable")?;
        let failure = state
            .borrow::<State>()
            .action_commits
            .get(&root)
            .filter(|(serial, _)| *serial == revision)
            .and_then(|(_, result)| result.as_ref().err());
        match failure {
            Some(ActionTerminalError::Navigation(error) | ActionTerminalError::Driver(error)) => {
                Err(error.clone())
            }
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn navigation(page: &mut PageSession, url: &str) -> auxiliary_pages::Navigation {
        let target = page.auxiliary_root_id().unwrap();
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        let target = AuxiliaryContextId(target);
        let context = auxiliary_pages::context(scope, target).unwrap();
        auxiliary_pages::Navigation {
            target,
            url: url.into(),
            noreferrer: false,
            replace: false,
            history_mode: None,
            snapshot: SourceSnapshot::capture(scope, context, target).unwrap(),
            activity: None,
            leave_permit: None,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn admission_errors_preserve_document_and_skip_repeated_leave_dispatch() {
        let mut page = PageSession::open(
            "<script>window.leaves=0;onbeforeunload=()=>{leaves++}</script>",
            "https://admission.test/root",
            "",
            "",
            3000,
        )
        .await
        .unwrap();
        let target = page.auxiliary_root_id().unwrap();
        let before = page
            .network_event_log()
            .target_network_state(&target.to_string());
        let limit = page
            .rt
            .op_state()
            .borrow()
            .borrow::<auxiliary_pages::Pages>()
            .policy
            .max_navigation_url_bytes;
        let too_long = navigation(
            &mut page,
            &format!("https://admission.test/{}", "x".repeat(limit)),
        );
        assert_eq!(
            start(&mut page.rt, too_long, HistoryMode::Push, 3000).unwrap_err(),
            "Native target navigation URL budget exceeded"
        );
        let mut admitted = navigation(&mut page, "https://admission.test/next");
        let admission_clock = Watchdog::start(page.rt.v8_isolate(), 1000);
        admitted.leave_permit = {
            let _activation = page.rt.activation_key().enter();
            deno_core::scope!(scope, page.rt);
            let context = auxiliary_pages::context(scope, AuxiliaryContextId(target)).unwrap();
            before_unload::admit(scope, context).unwrap()
        };
        drop(admission_clock);
        assert!(admitted.leave_permit.is_some());
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert_eq!(
            start(&mut page.rt, admitted, HistoryMode::Push, 1).unwrap_err(),
            "Native target navigation deadline exceeded"
        );
        assert_eq!(
            page.network_event_log()
                .target_network_state(&target.to_string()),
            before
        );
        assert_eq!(
            page.eval_json_expression("[location.href,leaves]")
                .await
                .unwrap(),
            r#"["https://admission.test/root",1]"#
        );
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn fragment_shortcut_keeps_request_semantics_and_downloads_do_not_leave() {
        let mut page = PageSession::open(
            "<script>window.leaves=0;onbeforeunload=()=>{leaves++}</script>",
            "https://fragment.test/root",
            "",
            "",
            3000,
        )
        .await
        .unwrap();
        let target = page.auxiliary_root_id().unwrap();
        let receipt: serde_json::Value = serde_json::from_str(
            &page
                .navigate_target(target, "#marker", "push")
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["sameDocument"], true);
        for request in [
            RequestPlan {
                form_action: true,
                ..Default::default()
            },
            RequestPlan {
                body: Some(vec![1]),
                ..Default::default()
            },
            RequestPlan {
                method: Some("POST".into()),
                ..Default::default()
            },
        ] {
            let mut candidate = navigation(&mut page, "https://fragment.test/root#ignored");
            candidate.snapshot.request = request;
            assert!(page
                .same_document_fragment_receipt(&candidate, HistoryMode::Push, 3000)
                .unwrap()
                .is_none());
        }
        let mut download = navigation(&mut page, "data:text/plain,download");
        download.snapshot.download_name = Some("saved.txt".into());
        let generation = start(&mut page.rt, download, HistoryMode::Push, 3000).unwrap();
        assert!(page.rt.op_state().borrow().borrow::<State>().jobs[&target].download);
        assert!(generation > 0);
        assert_eq!(
            page.eval_json_expression("[location.href,leaves]")
                .await
                .unwrap(),
            r#"["https://fragment.test/root#marker",0]"#
        );
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn staged_navigation_handoffs_keep_the_original_deadline() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for initialized in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let mut used = 0;
                loop {
                    let count = socket.read(&mut request[used..]).await.unwrap();
                    assert!(count > 0, "request ended before its headers");
                    used += count;
                    if request[..used].windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        break;
                    }
                    assert!(used < request.len(), "request headers exceed fixture bound");
                }
                let body = "<script>window.boots=1</script><p>replacement</p>";
                let head=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(body.as_bytes()).await.unwrap();
            });
            let mut page =
                PageSession::open("<p>original</p>", &format!("{base}/root"), "", "", 5000)
                    .await
                    .unwrap();
            let target = page.auxiliary_root_id().unwrap();
            let candidate = navigation(&mut page, &format!("{base}/next"));
            let generation = start(&mut page.rt, candidate, HistoryMode::Push, 2000).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    {
                        let shared = page.rt.op_state();
                        let shared = shared.borrow();
                        let state = shared.borrow::<State>();
                        if state.pending_init.contains_key(&target) {
                            break;
                        }
                        assert!(
                            state.jobs.contains_key(&target),
                            "navigation ended before installing its pending document"
                        );
                    }
                    page.poll_owned_work().await.unwrap();
                }
            })
            .await
            .unwrap();
            server.await.unwrap();
            if initialized {
                page.poll_owned_work().await.unwrap();
            }
            let deadline = {
                let shared = page.rt.op_state();
                let shared = shared.borrow();
                let state = shared.borrow::<State>();
                if initialized {
                    let load = &state.loading[&target];
                    assert_eq!(load.generation, generation);
                    load.deadline
                } else {
                    let init = &state.pending_init[&target];
                    assert_eq!(init.job.generation, generation);
                    init.job.deadline
                }
            };
            tokio::time::sleep_until(tokio::time::Instant::from_std(
                deadline + std::time::Duration::from_millis(5),
            ))
            .await;
            let resumed = std::time::Instant::now();
            let error = page
                .wait_target_navigation(
                    target,
                    generation,
                    5000,
                    None,
                    navigation_deadline::ExecutionGoal::Complete,
                )
                .await
                .unwrap_err();
            assert!(error.to_ascii_lowercase().contains("timeout"), "{error}");
            assert!(
                resumed.elapsed() < std::time::Duration::from_secs(2),
                "handoff restarted its five-second budget"
            );
            page.close();
        }
    }

    #[test]
    fn driver_request_plan_keeps_explicit_header_and_byte_precedence() {
        let cases = [
            (serde_json::json!({}), None, None, None),
            (
                serde_json::json!({"method":"post","body":"text","contentType":"text/plain"}),
                Some("POST"),
                Some(b"text".to_vec()),
                Some("text/plain"),
            ),
            (
                serde_json::json!({"body":"ignored","bodyBytes":[0,255],"contentType":"ignored","headers":{"Content-Type":"explicit"}}),
                None,
                Some(vec![0, 255]),
                Some("explicit"),
            ),
        ];
        for (options, method, body, content_type) in cases {
            let plan: NavigationOptions = serde_json::from_value(options).unwrap();
            let plan = plan.into_request_plan();
            assert_eq!(plan.method.as_deref(), method);
            assert_eq!(plan.body, body);
            assert_eq!(
                plan.headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
                    .map(|(_, value)| value.as_str()),
                content_type
            );
            assert!(plan.driver_navigation);
            assert!(!plan.form_action);
        }
    }

    #[test]
    fn navigation_completion_error_priority_preserves_owned_interruptions() {
        let hard = "Execution interrupted by the session execution budget";
        let cases = [
            (
                Ok("receipt".into()),
                false,
                Err(NavigationWaitError::Driver("cleanup".into())),
            ),
            (
                Err(NavigationWaitError::Navigation("HTTP failed".into())),
                false,
                Err(NavigationWaitError::Driver("cleanup".into())),
            ),
            (
                Err(NavigationWaitError::Driver(
                    "ordinary driver failure".into(),
                )),
                false,
                Err(NavigationWaitError::Driver("cleanup".into())),
            ),
            (
                Err(NavigationWaitError::Driver(hard.into())),
                false,
                Err(NavigationWaitError::Driver(hard.into())),
            ),
            (
                Err(NavigationWaitError::Driver(
                    "Target navigation timeout after 1000ms".into(),
                )),
                true,
                Err(NavigationWaitError::Driver(
                    "Target navigation timeout after 1000ms".into(),
                )),
            ),
        ];
        for (result, caller_expired, expected) in cases {
            assert_eq!(
                finish_navigation_wait(result, Err("cleanup".into()), caller_expired),
                expected
            );
        }
        assert_eq!(
            finish_navigation_wait(Ok("receipt".into()), Ok(()), false),
            Ok("receipt".into())
        );
        assert_eq!(
            finish_navigation_wait(
                Err(NavigationWaitError::Navigation("HTTP failed".into())),
                Ok(()),
                false
            ),
            Err(NavigationWaitError::Navigation("HTTP failed".into()))
        );
    }

    #[test]
    fn receipt_goals_keep_commit_attachments_and_no_document_statuses_immediate() {
        use navigation_deadline::ExecutionGoal::{Commit, Complete, Interactive};
        for goal in [Commit, Interactive, Complete] {
            assert_eq!(
                receipt_needs_lifecycle_goal(&serde_json::json!({"status":200}), goal),
                goal != Commit
            );
            for receipt in [
                serde_json::json!({"attachment":true}),
                serde_json::json!({"status":204}),
                serde_json::json!({"status":205}),
            ] {
                assert!(!receipt_needs_lifecycle_goal(&receipt, goal));
            }
        }
    }

    #[test]
    fn target_history_traversal_and_replacement_preserve_independent_entries() {
        use super::super::session_history::{Change, History, Limits};
        let limits = Limits {
            entries: 8,
            url_bytes: 1024,
            state_bytes: 0,
        };
        let mut state: BTreeMap<u64, History<()>> = BTreeMap::new();
        for (target, url) in [
            (2, "https://local.test/first"),
            (2, "https://local.test/second"),
            (3, "https://local.test/other"),
        ] {
            state
                .entry(target)
                .or_insert_with(|| History::new(target))
                .placeholder(url.into(), None, Change::Push, limits)
                .unwrap();
        }
        let first = state[&2].entries()[0].row;
        let history = state.get_mut(&2).unwrap();
        history.select(first).unwrap();
        history
            .placeholder(
                "https://local.test/replaced".into(),
                None,
                Change::Replace,
                limits,
            )
            .unwrap();
        history
            .placeholder("https://local.test/new".into(), None, Change::Push, limits)
            .unwrap();
        assert_eq!(
            state[&2]
                .entries()
                .iter()
                .map(|entry| entry.url.as_str())
                .collect::<Vec<_>>(),
            ["https://local.test/replaced", "https://local.test/new"]
        );
        assert_eq!(state[&2].index(), 1);
        assert_eq!(
            state[&3]
                .entries()
                .iter()
                .map(|entry| entry.url.as_str())
                .collect::<Vec<_>>(),
            ["https://local.test/other"]
        );
    }

    #[test]
    fn driver_navigation_initiator_uses_only_an_explicit_referrer() {
        let mut plan = RequestPlan {
            driver_navigation: true,
            ..Default::default()
        };
        assert_eq!(plan.initiator("https://current.test/"), None);
        plan.referer = Some("https://explicit.test/".into());
        assert_eq!(plan.initiator("https://current.test/"), plan.referer);
        plan.driver_navigation = false;
        assert_eq!(
            plan.initiator("https://current.test/"),
            Some("https://current.test/".into())
        );
    }

    #[test]
    fn options_keep_binary_body_and_content_type_independent_of_text_fallback() {
        let options: NavigationOptions = serde_json::from_str(r#"{"method":"POST","body":"fallback","bodyBytes":[0,255,10],"contentType":"application/octet-stream","timeoutMs":0}"#).unwrap();
        assert_eq!(options.body_bytes, Some(vec![0, 255, 10]));
        assert_eq!(options.body.as_deref(), Some("fallback"));
        assert_eq!(
            options.content_type.as_deref(),
            Some("application/octet-stream")
        );
        assert_eq!(options.timeout_ms, Some(0));
    }
}

// ENV may create parsed frames, but their authored initialization waits until the
// parent backing is complete and the original driver watchdog is armed again.
pub(super) fn defer_navigation_frame_init(
    scope: &mut v8::PinScope,
    native_init: bool,
) -> Result<bool, JsErrorBox> {
    navigation_deadline::defer_frame_init(scope, native_init).map_err(JsErrorBox::generic)
}

pub(super) fn finish_navigation_frame_init(scope: &mut v8::PinScope) {
    navigation_deadline::finish_frame_init(scope);
}

pub(super) fn new_frame_load_attempt<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    navigation_deadline::new_frame_attempt(scope, parent, host).map_err(JsErrorBox::generic)
}
pub(super) fn check_frame_load_attempt<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    token: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    navigation_deadline::check_frame_attempt(scope, parent, host, token)
        .map_err(JsErrorBox::generic)
}

pub(super) fn frame_load_attempt_active<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    token: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    navigation_deadline::frame_attempt_active(scope, parent, host, token)
        .map_err(JsErrorBox::generic)
}

pub(super) fn complete_frame_load_attempt<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    token: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    navigation_deadline::complete_frame_attempt(scope, parent, host, token)
        .map_err(JsErrorBox::generic)
}
pub(super) fn bind_frame_execution<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    token: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    navigation_deadline::bind_frame_execution(scope, context, parent, host, token)
        .map_err(JsErrorBox::generic)
}

pub(super) struct FrameExecutionDeadline(navigation_deadline::FrameExecutionDeadline);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameExecutionOutcome {
    Completed,
    Cancelled,
    Interrupted,
}
#[derive(Debug)]
pub(super) enum FrameStartError {
    Cancelled,
    Authority(String),
}
impl FrameExecutionDeadline {
    pub(super) fn finish(self, scope: &mut v8::PinScope) -> FrameExecutionOutcome {
        match self.0.finish(scope) {
            navigation_deadline::FrameExecutionOutcome::Completed => {
                FrameExecutionOutcome::Completed
            }
            navigation_deadline::FrameExecutionOutcome::Cancelled => {
                FrameExecutionOutcome::Cancelled
            }
            navigation_deadline::FrameExecutionOutcome::Interrupted => {
                FrameExecutionOutcome::Interrupted
            }
        }
    }
}
fn frame_start_error(error: navigation_deadline::FrameStartError) -> FrameStartError {
    match error {
        navigation_deadline::FrameStartError::Cancelled => FrameStartError::Cancelled,
        navigation_deadline::FrameStartError::Authority(error) => FrameStartError::Authority(error),
    }
}
pub(super) fn start_frame_execution_deadline<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parent: v8::Local<'s, v8::Context>,
    host: v8::Local<'s, v8::Object>,
    token: v8::Local<'s, v8::Object>,
) -> Result<Option<FrameExecutionDeadline>, FrameStartError> {
    navigation_deadline::frame_execution_deadline(scope, parent, host, token)
        .map(|guard| guard.map(FrameExecutionDeadline))
        .map_err(frame_start_error)
}
pub(super) fn start_frame_context_deadline<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<Option<FrameExecutionDeadline>, FrameStartError> {
    navigation_deadline::frame_context_deadline(scope, context)
        .map(|guard| guard.map(FrameExecutionDeadline))
        .map_err(frame_start_error)
}
pub(super) fn queue_interrupted_frame<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    previous: Option<v8::Local<'s, v8::Context>>,
) {
    navigation_deadline::queue_interrupted_frame(scope, context, previous)
}
pub(super) fn finish_canceled_execution(rt: &mut OwnedRuntime) {
    navigation_deadline::finish_canceled_execution(rt)
}

pub(super) fn retire_interrupted_frames(rt: &mut OwnedRuntime) {
    navigation_deadline::retire_interrupted_frames(rt)
}

pub(super) fn reconcile_expired_source_modules(
    rt: &mut OwnedRuntime,
    target: u64,
) -> Result<(), String> {
    navigation_deadline::reconcile_expired_source_modules(rt, target)
}

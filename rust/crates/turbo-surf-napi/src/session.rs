//! Stateful session (G11): a napi `Session` over a retained turbo-dom `Tree` +
//! `CookieJar`, so reads/actions don't reparse and node handles stay stable
//! across calls. The `Tree` is not `Send`, so it lives on a dedicated worker
//! thread (with its own current-thread runtime for `goto`); the napi object
//! holds only a `Send` command channel. One generic `call(tool, argsJson)`
//! dispatches over the session state (mirrors the MCP tool surface).

use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::{json, Value};
use std::sync::mpsc::{sync_channel, Sender, SyncSender};
use std::thread;
use turbo_dom_parser::rtdom::serialize::serialize_inner;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_core::cookies::CookieJar;
use turbo_surf_core::net::{fetch_html, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, RequestContext};
use turbo_surf_view as view;

struct Job {
    tool: String,
    args: Value,
    reply: SyncSender<std::result::Result<String, String>>,
}

#[derive(Default)]
struct State {
    tree: Option<Tree>,
    url: String,
    jar: CookieJar,
    client_hints: ClientHints,
}

/// A retained-DOM browsing session. Methods block on the worker thread.
#[napi]
pub struct Session {
    tx: Sender<Job>,
}

#[napi]
impl Session {
    #[napi(constructor)]
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("session runtime");
            let mut state = State::default();
            for job in rx {
                let res = rt.block_on(dispatch(&mut state, &job.tool, &job.args));
                let _ = job.reply.send(res);
            }
        });
        Self { tx }
    }

    /// Run a tool by name with JSON args → JSON result string. Blocks until the
    /// worker (owning the live `Tree`) replies.
    #[napi]
    pub fn call(&self, tool: String, args_json: Option<String>) -> Result<String> {
        let args: Value = args_json
            .as_deref()
            .map(|s| serde_json::from_str(s).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let (reply, rx) = sync_channel(1);
        self.tx
            .send(Job { tool, args, reply })
            .map_err(|_| Error::from_reason("session worker gone"))?;
        rx.recv()
            .map_err(|_| Error::from_reason("session worker dropped reply"))?
            .map_err(Error::from_reason)
    }
}

fn arg<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k).and_then(Value::as_str)
}

async fn dispatch(st: &mut State, tool: &str, args: &Value) -> std::result::Result<String, String> {
    match tool {
        // Load HTML directly into the session (no network) — test seam + for
        // callers that fetched elsewhere.
        "load" => {
            st.url = arg(args, "url").unwrap_or("about:blank").to_string();
            st.tree = Some(Tree::parse(arg(args, "html").unwrap_or("")));
            Ok(json!({ "ok": true }).to_string())
        }
        "goto" => goto(st, arg(args, "url").ok_or("goto: missing url")?).await,
        "fill" | "check" | "uncheck" | "select_option" | "click" => action(st, tool, args).await,
        _ => read(st, tool, args),
    }
}

async fn goto(st: &mut State, url: &str) -> std::result::Result<String, String> {
    let opts = FetchOptions {
        allow_non_html: true,
        jar: Some(&mut st.jar),
        client_hints: Some(&st.client_hints),
        context: Some(RequestContext::navigation(
            (!st.url.is_empty()).then(|| st.url.clone()),
            true,
        )),
        ..Default::default()
    };
    let res = fetch_html(url, opts).await.map_err(|e| e.to_string())?;
    st.url = res.final_url.clone();
    st.tree = Some(Tree::parse(&res.html));
    let title = st
        .tree
        .as_ref()
        .unwrap()
        .query_selector("title")
        .map(|h| st.tree.as_ref().unwrap().text_content(h).trim().to_string());
    Ok(
        json!({ "url": res.final_url, "status": res.status, "title": title.unwrap_or_default() })
            .to_string(),
    )
}

fn tree(st: &State) -> std::result::Result<&Tree, String> {
    st.tree
        .as_ref()
        .ok_or_else(|| "no page loaded (call goto)".to_string())
}

async fn action(st: &mut State, tool: &str, args: &Value) -> std::result::Result<String, String> {
    let sel = arg(args, "selector").ok_or("missing selector")?.to_string();
    if tool == "click" {
        let intent = {
            let t = tree(st)?;
            let h = t.query_selector(&sel).ok_or("no match")?;
            view::click_intent(t, h, &st.url)
        };
        return match intent {
            view::ClickIntent::Navigate(u) => goto(st, &u).await,
            view::ClickIntent::Submit(s) => {
                let opts = FetchOptions {
                    method: (s.method != "GET").then_some(s.method),
                    body: s.body,
                    allow_non_html: true,
                    jar: Some(&mut st.jar),
                    client_hints: Some(&st.client_hints),
                    context: Some(RequestContext::navigation(Some(st.url.clone()), true)),
                    ..Default::default()
                };
                let res = fetch_html(&s.url, opts).await.map_err(|e| e.to_string())?;
                st.url = res.final_url.clone();
                st.tree = Some(Tree::parse(&res.html));
                Ok(json!({ "url": res.final_url, "status": res.status }).to_string())
            }
            view::ClickIntent::Inert => Ok(json!({ "action": "inert" }).to_string()),
        };
    }
    let value = arg(args, "value").unwrap_or("").to_string();
    let t = st.tree.as_mut().ok_or("no page loaded (call goto)")?;
    let h = t.query_selector(&sel).ok_or("no match")?;
    match tool {
        "fill" => view::fill_value(t, h, &value),
        "check" => view::set_checked(t, h, true),
        "uncheck" => view::set_checked(t, h, false),
        "select_option" => {
            view::select_option(t, h, &value);
        }
        _ => unreachable!(),
    }
    Ok(json!({ "ok": true }).to_string())
}

fn read(st: &State, tool: &str, args: &Value) -> std::result::Result<String, String> {
    let t = tree(st)?;
    let root = t.root();
    let j = |v: Value| Ok(v.to_string());
    match tool {
        "markdown" => Ok(view::markdown(t, root, &st.url)),
        "text" => Ok(view::text(t, root)),
        "html" => Ok(serialize_inner(t, root)),
        "title" => Ok(t
            .query_selector("title")
            .map(|h| t.text_content(h).trim().to_string())
            .unwrap_or_default()),
        "links" => j(json!(view::links(t, &st.url))),
        "interactive_elements" => j(json!(view::interactive_elements(t, &st.url, true))),
        "accessibility_tree" => j(json!(view::accessibility_tree(t))),
        "hydration_state" => j(json!(view::extract_hydration_state(t))),
        "detect" => j(json!(view::detect_js_required(t, None, None))),
        "query" => read_query(t, root, args),
        "cookies" => Ok(st.jar.storage_state()),
        _ => Err(format!("unknown tool: {tool}")),
    }
}

fn read_query(t: &Tree, root: Handle, args: &Value) -> std::result::Result<String, String> {
    let selector = arg(args, "selector").ok_or("query: missing selector")?;
    let ty = match arg(args, "type") {
        Some("css") => view::QueryType::Css,
        Some("xpath") => view::QueryType::Xpath,
        _ => view::QueryType::Auto,
    };
    Ok(json!(view::query(t, root, selector, ty)).to_string())
}

// ── Live JS sessions ─────────────────────────────────────────────────────────
// A LIVE page keeps the hydrated app's JS isolate (`PageSession`) ALIVE across calls so
// interactions dispatch real DOM events into the running app and the re-render is
// observable (the no-JS `Session` above reparses a static Tree and can't run handlers).
// The V8 isolate is `!Send`, so each session owns a dedicated thread; the registry
// holds only `Send` command channels keyed by id.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use tokio::sync::mpsc::UnboundedSender as MpscSender;
use turbo_surf_render::{
    AuxiliaryBootstrap, AuxiliaryCapability, AuxiliaryHostServices, AuxiliaryPageEventLog,
    DocumentHandle, KeyboardCommand, MouseCommand, PageSession, PageSessionOptions,
    WindowTimerMode, DEFAULT_RENDER_BUDGET_MS,
};

/// One typed native trusted-input request delivered over the live actor (#538): the
/// NAPI/Playwright-shim consumer of the merged native mouse/wheel/drag/hover stack.
/// Each variant resolves the connection's addressed target's main document and drives
/// the same host input path the Rust engine and MCP use — never a guest-script
/// `dispatchEvent` recreation and never a second browser process.
#[derive(Debug)]
enum NativeInput {
    /// Trusted pointer stream: move/down/up/click and `deltaMode=0` wheel, as the
    /// merged [`MouseCommand`] protocol. Omitted per-command modifiers inherit the
    /// native held-keyboard state (#542); an explicit list overrides it.
    Mouse(Vec<MouseCommand>),
    /// One native HTML5 drag-and-drop lifecycle (#536), forwarded as a `{"drag": …}`
    /// input step so the render layer validates its `DragCommand` schema and owns the
    /// one operation-scoped `DataTransfer`.
    Drag(serde_json::Value),
    Touch(serde_json::Value),
    /// One owner-scoped native hover reconciliation pass (#544): re-hit-test the
    /// stationary cursor and recommit the shared CSS `:hover` chain after a mutation.
    ReconcileHover,
    /// #570: the same three native inputs, but addressed to a child-frame document the
    /// Playwright-shim named by its DOM frame path (the `querySelectorAll('iframe')`
    /// index at each depth, from the addressed target's main document). The host still
    /// owns the top-level pointer device, so coordinates stay top-level-viewport and
    /// `mouse_input_in_document` / `input_in_document` convert them into the frame's
    /// local coordinates — never a guest-script recreation in the child realm.
    MouseInFrame(Vec<usize>, Vec<MouseCommand>),
    /// One native HTML5 drag lifecycle resolved inside the addressed child-frame
    /// document (its `source`/`target` selectors resolve in that document).
    DragInFrame(Vec<usize>, serde_json::Value),
    /// One owner-scoped hover reconciliation pass over the addressed child-frame
    /// document.
    ReconcileHoverInFrame(Vec<usize>),
    /// Granular native trusted keyboard (#542): the merged [`KeyboardCommand`] protocol
    /// (down/up/press/type) driving the one host keyboard executor — shared modifier/hold
    /// state with the mouse, real `isTrusted` events, chords, repeat, canceled-keydown
    /// editing defaults, UTF-16 selection and configurable cadence. The Playwright-shim's
    /// `page.keyboard` routes here instead of a guest-script `KeyboardEvent` recreation.
    Keyboard(Vec<KeyboardCommand>),
}

/// The child-frame document identity the frame-addressed native inputs resolve against.
/// Abstracted over the three [`DocumentHandle`] accessors so the pure path walk is unit
/// tested without a live V8 session (handles carry no public constructor).
trait FrameDocument {
    fn token(&self) -> u64;
    fn parent_token(&self) -> Option<u64>;
    fn is_main_frame(&self) -> bool;
}

impl FrameDocument for DocumentHandle {
    fn token(&self) -> u64 {
        DocumentHandle::token(self)
    }
    fn parent_token(&self) -> Option<u64> {
        DocumentHandle::parent_token(self)
    }
    fn is_main_frame(&self) -> bool {
        DocumentHandle::is_main_frame(self)
    }
}

/// Walk a DOM frame path to the live child document it names. `path` is the
/// `querySelectorAll('iframe')` index at each depth from the target's main document, the
/// same addressing the shim uses for frame realms; each depth selects the n-th live
/// child of the current parent in `documents()` order (frame creation order, which is
/// DOM order for statically authored frames). An empty path, a missing main document or
/// an index past the live children rejects rather than retargeting the main document.
fn resolve_frame_document<T: FrameDocument + Clone>(
    documents: &[T],
    path: &[usize],
) -> std::result::Result<T, String> {
    if path.is_empty() {
        return Err("Frame input requires a non-empty frame path".into());
    }
    let mut parent = documents
        .iter()
        .find(|document| document.is_main_frame())
        .ok_or("Native Page has no main document")?
        .token();
    let mut selected: Option<&T> = None;
    for &index in path {
        let child = documents
            .iter()
            .filter(|document| document.parent_token() == Some(parent))
            .nth(index)
            .ok_or("Frame path does not name a live child document")?;
        parent = child.token();
        selected = Some(child);
    }
    Ok(selected.expect("non-empty path selects a child").clone())
}

enum LiveJob {
    ContinueInitial(SyncSender<std::result::Result<String, String>>),
    Content(
        String,
        String,
        Option<u64>,
        SyncSender<std::result::Result<String, String>>,
    ),
    Resize(u32, u32, SyncSender<std::result::Result<String, String>>),
    Navigate(
        String,
        String,
        String,
        SyncSender<std::result::Result<String, String>>,
    ),
    Eval(String, SyncSender<std::result::Result<String, String>>),
    EngineEval(String, SyncSender<std::result::Result<String, String>>),
    Interaction(
        String,
        Option<String>,
        SyncSender<std::result::Result<String, String>>,
    ),
    EngineCollect(String, SyncSender<std::result::Result<String, String>>),
    EngineRead(String, SyncSender<std::result::Result<String, String>>),
    EngineReadSnapshot(String, SyncSender<std::result::Result<String, String>>),
    Expression(
        String,
        bool,
        SyncSender<std::result::Result<String, String>>,
    ),
    ExpressionTracked(String, SyncSender<std::result::Result<String, String>>),
    Serialize(SyncSender<std::result::Result<String, String>>),
    ImageAssets(String, SyncSender<std::result::Result<String, String>>),
    Cookies(SyncSender<std::result::Result<String, String>>),
    SetCookies(String, SyncSender<std::result::Result<(), String>>),
    ConfigureTarget(
        AuxiliaryBootstrap,
        SyncSender<std::result::Result<(), String>>,
    ),
    NativeInput(NativeInput, SyncSender<std::result::Result<String, String>>),
    CleanupNetwork,
    Close(SyncSender<std::result::Result<(), String>>),
}

impl LiveJob {
    fn requires_live_target(&self) -> bool {
        !matches!(self, Self::Close(_) | Self::CleanupNetwork)
    }

    fn reject(self, error: String) {
        match self {
            Self::ContinueInitial(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Content(_, _, _, reply)
            | Self::Resize(_, _, reply)
            | Self::Navigate(_, _, _, reply)
            | Self::Eval(_, reply)
            | Self::EngineEval(_, reply)
            | Self::Interaction(_, _, reply)
            | Self::EngineCollect(_, reply)
            | Self::EngineRead(_, reply)
            | Self::EngineReadSnapshot(_, reply)
            | Self::Expression(_, _, reply)
            | Self::ExpressionTracked(_, reply)
            | Self::Serialize(reply)
            | Self::ImageAssets(_, reply)
            | Self::NativeInput(_, reply)
            | Self::Cookies(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::SetCookies(_, reply) | Self::ConfigureTarget(_, reply) | Self::Close(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::CleanupNetwork => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum LiveTarget {
    LegacyRoot,
    Auxiliary(u64),
}

impl LiveTarget {
    fn with_auxiliary<T>(
        self,
        operation: impl FnOnce(u64) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        match self {
            Self::Auxiliary(target) => operation(target),
            Self::LegacyRoot => {
                Err("Auxiliary contexts are unsupported by this actual root context".into())
            }
        }
    }
}

fn initialized_root_target(session: &mut PageSession) -> std::result::Result<LiveTarget, String> {
    match session.auxiliary_event_log().capability() {
        AuxiliaryCapability::Supported => session.auxiliary_root_id().map(LiveTarget::Auxiliary),
        AuxiliaryCapability::Unsupported { .. } => Ok(LiveTarget::LegacyRoot),
        AuxiliaryCapability::Pending => {
            Err("Actual root auxiliary capability was not resolved before initialization".into())
        }
    }
}

async fn poll_actor_work(
    session: &mut PageSession,
    legacy: bool,
) -> std::result::Result<String, String> {
    if legacy {
        session.eval("").await
    } else {
        session.poll_background_work().await
    }
}

enum LiveMessage {
    Target {
        target: LiveTarget,
        job: LiveJob,
    },
    Shutdown(SyncSender<()>),
    ConfigureContext(
        AuxiliaryBootstrap,
        SyncSender<std::result::Result<(), String>>,
    ),
}

fn run_target_job<T>(
    runtime: &tokio::runtime::Runtime,
    mut cancellation: tokio::sync::watch::Receiver<bool>,
    future: impl std::future::Future<Output = std::result::Result<T, String>>,
) -> std::result::Result<T, String> {
    runtime.block_on(async {
        let closed = async {
            loop {
                if *cancellation.borrow_and_update() {
                    return;
                }
                if cancellation.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            biased;
            () = closed => Err("Native auxiliary target closed".into()),
            result = future => result,
        }
    })
}

struct LiveActor {
    id: u32,
    tx: MpscSender<LiveMessage>,
    network: turbo_surf_render::NetworkEventLog,
    auxiliary: AuxiliaryPageEventLog,
    history_log: turbo_surf_render::NativeHistoryLog,
    emulation: turbo_surf_render::ContextEmulationHandle,
    opening: AtomicBool,
    initial_hydration_timeout: Mutex<Option<u32>>,
    initial_hydration_progress: Mutex<Option<turbo_surf_render::HydrationProgress>>,
    started: AtomicBool,
    closing_calls: AtomicUsize,
    finished: Arc<(Mutex<bool>, Condvar)>,
    cancellations: Arc<Mutex<HashMap<LiveTarget, tokio::sync::watch::Sender<bool>>>>,
}

struct LiveConnection {
    actor: Arc<LiveActor>,
    target: LiveTarget,
}

static ACTORS: OnceLock<Mutex<HashMap<u32, Arc<LiveActor>>>> = OnceLock::new();
static LIVE: OnceLock<Mutex<HashMap<u32, LiveConnection>>> = OnceLock::new();
static LIVE_NEXT: AtomicU32 = AtomicU32::new(1);

fn live_registry() -> &'static Mutex<HashMap<u32, LiveConnection>> {
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn actor_registry() -> &'static Mutex<HashMap<u32, Arc<LiveActor>>> {
    ACTORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn live_actor(id: u32) -> Result<Arc<LiveActor>> {
    let live = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?;
    if let Some(connection) = live.get(&id) {
        return Ok(connection.actor.clone());
    }
    drop(live);
    actor_registry()
        .lock()
        .map_err(|_| Error::from_reason("actor registry poisoned"))?
        .get(&id)
        .cloned()
        .ok_or_else(|| Error::from_reason("no such live actor"))
}

pub(crate) fn actor_context_emulation(
    id: u32,
) -> Result<turbo_surf_render::ContextEmulationHandle> {
    let actor = live_actor(id)?;
    if actor.network.is_closed() {
        return Err(Error::from_reason("live actor is closed"));
    }
    Ok(actor.emulation.clone())
}

struct ActiveActorClose(Arc<LiveActor>);

impl ActiveActorClose {
    fn new(actor: Arc<LiveActor>) -> Self {
        actor.closing_calls.fetch_add(1, Ordering::AcqRel);
        Self(actor)
    }
}

impl Drop for ActiveActorClose {
    fn drop(&mut self) {
        self.0.closing_calls.fetch_sub(1, Ordering::AcqRel);
    }
}

struct OpeningActorGuard {
    actor: Arc<LiveActor>,
    committed: bool,
}

impl Drop for OpeningActorGuard {
    fn drop(&mut self) {
        if !self.committed {
            self.actor.network.close();
            if !self.actor.started.load(Ordering::Acquire) {
                finish_actor_without_session(&self.actor);
            } else {
                let (reply, _) = sync_channel(1);
                let _ = self.actor.tx.send(LiveMessage::Shutdown(reply));
            }
        }
    }
}

fn finish_actor_without_session(actor: &LiveActor) {
    LiveWorkerCleanup {
        id: actor.id,
        network: actor.network.clone(),
        auxiliary: actor.auxiliary.clone(),
        finished: actor.finished.clone(),
    }
    .finish();
}

fn prepare_live_actor(
    reserved: Option<u32>,
    emulation: turbo_surf_render::ContextEmulationHandle,
) -> Result<(
    Arc<LiveActor>,
    tokio::sync::mpsc::UnboundedReceiver<LiveMessage>,
    OpeningActorGuard,
)> {
    let id = reserved.unwrap_or_else(|| LIVE_NEXT.fetch_add(1, Ordering::Relaxed));
    let network = if reserved.is_some() {
        opening_networks()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::from_reason("Invalid opening network log"))?
    } else {
        turbo_surf_render::NetworkEventLog::default()
    };
    if network.is_closed() {
        return Err(Error::from_reason("Page session closed"));
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let actor = Arc::new(LiveActor {
        id,
        tx,
        network,
        auxiliary: AuxiliaryPageEventLog::default(),
        history_log: turbo_surf_render::NativeHistoryLog::default(),
        emulation,
        opening: AtomicBool::new(true),
        initial_hydration_timeout: Mutex::new(None),
        initial_hydration_progress: Mutex::new(None),
        started: AtomicBool::new(false),
        closing_calls: AtomicUsize::new(0),
        finished: Arc::new((Mutex::new(false), Condvar::new())),
        cancellations: Arc::new(Mutex::new(HashMap::new())),
    });
    let mut actors = actor_registry()
        .lock()
        .map_err(|_| Error::from_reason("actor registry poisoned"))?;
    if actors.contains_key(&id) {
        return Err(Error::from_reason("opening actor already registered"));
    }
    actors.insert(id, actor.clone());
    let guard = OpeningActorGuard {
        actor: actor.clone(),
        committed: false,
    };
    Ok((actor, rx, guard))
}

fn wait_for_actor_cleanup(actor: &LiveActor) -> Result<()> {
    let (finished, changed) = &*actor.finished;
    let finished = finished
        .lock()
        .map_err(|_| Error::from_reason("actor completion poisoned"))?;
    let (finished, _) = changed
        .wait_timeout_while(finished, std::time::Duration::from_secs(5), |done| !*done)
        .map_err(|_| Error::from_reason("actor completion poisoned"))?;
    if !*finished {
        return Err(Error::from_reason(
            "live actor close exceeded cleanup deadline",
        ));
    }
    Ok(())
}

struct LiveWorkerCleanup {
    id: u32,
    network: turbo_surf_render::NetworkEventLog,
    auxiliary: AuxiliaryPageEventLog,
    finished: Arc<(Mutex<bool>, Condvar)>,
}

impl LiveWorkerCleanup {
    fn finish(&mut self) {
        self.network.close();
        self.auxiliary.close();
        if let Ok(mut live) = live_registry().lock() {
            live.retain(|_, connection| connection.actor.id != self.id);
        }
        if let Ok(mut actors) = actor_registry().lock() {
            actors.remove(&self.id);
        }
        if let Ok(mut opening) = opening_networks().lock() {
            if let Some(log) = opening.remove(&self.id) {
                log.close();
            }
        }
        let (finished, changed) = &*self.finished;
        if let Ok(mut finished) = finished.lock() {
            *finished = true;
            changed.notify_all();
        }
    }
}

impl Drop for LiveWorkerCleanup {
    fn drop(&mut self) {
        self.finish();
    }
}

static OPENING_NETWORKS: OnceLock<Mutex<HashMap<u32, turbo_surf_render::NetworkEventLog>>> =
    OnceLock::new();
fn opening_networks() -> &'static Mutex<HashMap<u32, turbo_surf_render::NetworkEventLog>> {
    OPENING_NETWORKS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn network_log(id: u32) -> Result<turbo_surf_render::NetworkEventLog> {
    let live = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?;
    if let Some(connection) = live.get(&id) {
        return Ok(connection.actor.network.clone());
    }
    drop(live);
    if let Ok(actor) = live_actor(id) {
        return Ok(actor.network.clone());
    }
    opening_networks()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?
        .get(&id)
        .cloned()
        .ok_or_else(|| Error::from_reason("no such live session"))
}

fn dialog_owner(id: u32) -> Result<Option<String>> {
    let live = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?;
    Ok(live.get(&id).map(|connection| match connection.target {
        LiveTarget::LegacyRoot => "legacy-root".to_owned(),
        LiveTarget::Auxiliary(target) => target.to_string(),
    }))
}

/// Read the completed actor bootstrap outcome without entering the guest isolate.
#[napi]
pub fn live_initial_hydration_status(id: u32) -> Result<String> {
    let actor = live_actor(id)?;
    if actor.id != id {
        return Err(Error::from_reason(
            "initial hydration status requires its actor token",
        ));
    }
    if actor.opening.load(Ordering::Acquire) {
        return Err(Error::from_reason("initial hydration is still pending"));
    }
    if actor.network.is_closed() {
        return Err(Error::from_reason("initial hydration actor is closed"));
    }
    let root = initial_hydration_root(&actor)?;
    if actor
        .cancellations
        .lock()
        .map_err(|_| Error::from_reason("actor cancellation registry poisoned"))?
        .get(&root)
        .is_some_and(|cancel| *cancel.borrow())
    {
        return Err(Error::from_reason("initial hydration root is closing"));
    }
    let timeout = actor
        .initial_hydration_timeout
        .lock()
        .map_err(|_| Error::from_reason("initial hydration status poisoned"))?;
    let progress = actor
        .initial_hydration_progress
        .lock()
        .map_err(|_| Error::from_reason("initial hydration progress poisoned"))?;
    let progress = progress
        .as_ref()
        .ok_or_else(|| Error::from_reason("initial hydration progress is unavailable"))?;
    Ok(
        serde_json::json!({"timedOut": timeout.is_some(), "timeoutMs": *timeout,
        "initialProgress":progress})
        .to_string(),
    )
}

fn cache_initial_hydration_progress(
    actor: &LiveActor,
    session: &PageSession,
) -> std::result::Result<(), String> {
    *actor
        .initial_hydration_progress
        .lock()
        .map_err(|_| "initial hydration progress poisoned".to_owned())? =
        Some(session.hydration_diagnostics().progress.clone());
    Ok(())
}

fn initial_hydration_root(actor: &LiveActor) -> Result<LiveTarget> {
    let root = actor
        .auxiliary
        .root()
        .ok_or_else(|| Error::from_reason("initial hydration root ownership is unavailable"))?;
    let info = actor
        .auxiliary
        .info(&root)
        .ok_or_else(|| Error::from_reason("initial hydration root ownership is unavailable"))?;
    if info.closed {
        return Err(Error::from_reason("initial hydration root is closed"));
    }
    let target = root
        .parse()
        .map_err(|_| Error::from_reason("initial hydration root identity is invalid"))?;
    Ok(LiveTarget::Auxiliary(target))
}

// A target-only close needs the partial session to retire its root without
// destroying sibling pages; it does not authorize recovery of the closing Page.
fn initial_root_close_requested(actor: &LiveActor) -> bool {
    let Some(root) = actor.auxiliary.root().and_then(|root| root.parse().ok()) else {
        return false;
    };
    actor
        .cancellations
        .lock()
        .unwrap()
        .get(&LiveTarget::Auxiliary(root))
        .is_some_and(|cancel| *cancel.borrow())
}

/// Configure a host listener without entering the owning (possibly paused) isolate.
#[napi]
pub fn live_dialog_configure(id: u32, enabled: bool, context_wide: Option<bool>) -> Result<()> {
    let broker = network_log(id)?.dialogs();
    let result = if context_wide.unwrap_or(false) {
        broker.configure_context(enabled)
    } else if live_actor(id).is_ok_and(|actor| actor.id != id) {
        broker.configure(
            &dialog_owner(id)?.ok_or_else(|| Error::from_reason("Dialog target closed"))?,
            enabled,
        )
    } else {
        broker.configure_primary(enabled)
    };
    result.map_err(Error::from_reason)
}

/// A reply must bypass the ordinary actor queue: guest JavaScript is paused in it.
#[napi]
pub fn live_dialog_respond(
    id: u32,
    dialog: String,
    accepted: bool,
    prompt_text: Option<Vec<u16>>,
) -> Result<()> {
    let parsed = dialog
        .parse::<u64>()
        .map_err(|_| Error::from_reason("Invalid dialog ID"))?;
    if parsed.to_string() != dialog {
        return Err(Error::from_reason("Invalid dialog ID"));
    }
    let broker = network_log(id)?.dialogs();
    let reply = turbo_surf_render::DialogReply {
        accepted,
        prompt_text,
    };
    match dialog_owner(id)? {
        Some(owner) => broker.respond(&owner, parsed, reply),
        None => broker.respond_primary(parsed, reply),
    }
    .map_err(Error::from_reason)
}
#[napi]
pub fn live_dialog_cancel(id: u32) -> Result<()> {
    let broker = match network_log(id) {
        Ok(log) => log.dialogs(),
        Err(error) if error.reason == "no such live session" => return Ok(()),
        Err(error) => return Err(error),
    };
    if live_actor(id).is_ok_and(|actor| actor.id != id) {
        broker.cancel_owner(
            &dialog_owner(id)?.ok_or_else(|| Error::from_reason("Dialog target closed"))?,
        );
    } else {
        broker.cancel_primary();
    }
    Ok(())
}

/// Reserve a host event queue before initial hydration starts.
#[napi]
pub fn live_network_log_create() -> Result<u32> {
    let id = LIVE_NEXT.fetch_add(1, Ordering::Relaxed);
    opening_networks()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?
        .insert(id, turbo_surf_render::NetworkEventLog::default());
    Ok(id)
}

fn live_send(id: u32, job: LiveJob) -> std::result::Result<(), String> {
    let reg = live_registry()
        .lock()
        .map_err(|_| "session registry poisoned")?;
    let tx = reg.get(&id).ok_or("no such live session")?;
    if tx.actor.opening.load(Ordering::Acquire) {
        return Err("live actor is opening".into());
    }
    if tx.actor.network.is_closed() {
        return Err("live actor is closed".into());
    }
    tx.actor
        .cancellations
        .lock()
        .map_err(|_| "actor cancellation registry poisoned")?
        .entry(tx.target)
        .or_insert_with(|| tokio::sync::watch::channel(false).0);
    tx.actor
        .tx
        .send(LiveMessage::Target {
            target: tx.target,
            job,
        })
        .map_err(|_| "live session worker gone".to_string())
}

struct TargetWorker<'a> {
    rt: &'a tokio::runtime::Runtime,
    session: &'a mut PageSession,
    target: LiveTarget,
    primary: bool,
    logical_root: bool,
    cancellation: tokio::sync::watch::Receiver<bool>,
    final_close: &'a mut Option<SyncSender<std::result::Result<(), String>>>,
    storage_work: &'a mut bool,
}

impl TargetWorker<'_> {
    fn execute(&mut self, job: LiveJob) -> bool {
        match job {
            LiveJob::Content(html, wait_until, timeout, reply) => {
                let result = if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.set_content(&html, &wait_until, timeout),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session.set_target_content(
                                native_target,
                                &html,
                                &wait_until,
                                timeout,
                            ),
                        )
                    })
                };
                *self.storage_work |= wait_until == "domcontentloaded" && result.is_ok();
                let _ = reply.send(result);
            }
            LiveJob::Navigate(url, history, options, reply) => {
                let _ = reply.send(self.target.with_auxiliary(|native_target| {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        // The shim waits for lifecycle events itself and serializes at
                        // commit; holding the actor longer would block that read.
                        self.session.navigate_target_at_commit(
                            native_target,
                            &url,
                            &history,
                            &options,
                        ),
                    )
                }));
            }
            LiveJob::ConfigureTarget(bootstrap, reply) => {
                let _ = reply.send(self.target.with_auxiliary(|native_target| {
                    self.session
                        .configure_target_bootstrap(native_target, bootstrap)
                }));
            }
            LiveJob::CleanupNetwork => {}
            LiveJob::Resize(width, height, reply) => {
                let result = if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.set_viewport(width, height),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session.resize_target(native_target, width, height),
                        )
                    })
                }
                .map(|_| String::new());
                let _ = reply.send(result);
            }
            LiveJob::Serialize(reply) => {
                let _ = reply.send(if self.primary {
                    self.session.serialize_for_driver_checked()
                } else {
                    self.target.with_auxiliary(|native_target| {
                        self.session.serialize_target_for_driver(native_target)
                    })
                });
            }
            LiveJob::ImageAssets(query, reply) => {
                let _ = reply.send(if self.primary {
                    self.session.screenshot_image_assets(&query)
                } else {
                    self.target.with_auxiliary(|native_target| {
                        self.session
                            .screenshot_target_image_assets(native_target, &query)
                    })
                });
            }
            LiveJob::SetCookies(cookies, reply) => {
                self.session.set_cookies(&cookies);
                let _ = reply.send(Ok(()));
            }
            LiveJob::Cookies(reply) => {
                let _ = reply.send(if self.primary {
                    Ok(self.session.cookies_for_driver())
                } else {
                    self.target.with_auxiliary(|native_target| {
                        self.session.cookies_target_for_driver(native_target)
                    })
                });
            }
            LiveJob::NativeInput(input, reply) => {
                let _ = reply.send(self.native_input(input));
            }
            LiveJob::Close(reply) => return self.close(reply),
            job => self.execute_script(job),
        }
        true
    }
    /// Drive one typed native trusted-input request against the addressed target's main
    /// document. Mouse dispatches non-waiting (#576) and the actor loop drains any
    /// navigation it admits; drag follows its admitted navigation to commit; hover
    /// reconciliation runs its own bounded maintenance pass.
    /// A legacy root with no auxiliary document rejects explicitly rather than claiming
    /// an action occurred.
    fn native_input(&mut self, input: NativeInput) -> std::result::Result<String, String> {
        self.target.with_auxiliary(|native_target| {
            let document = self
                .session
                .documents(native_target)?
                .into_iter()
                .next()
                .ok_or("Native Page has no document")?;
            match input {
                // page.mouse is non-waiting in Playwright (#576): dispatch the trusted
                // pointer events and return, leaving any admitted navigation for the
                // actor loop below to drain. Drag keeps the follow-navigation default.
                NativeInput::Mouse(commands) => run_target_job(
                    self.rt,
                    self.cancellation.clone(),
                    self.session
                        .mouse_input_in_document_no_follow(&document, &commands),
                )
                .map(|()| String::from("null")),
                NativeInput::Drag(step) => run_target_job(
                    self.rt,
                    self.cancellation.clone(),
                    self.session.input_in_document(&document, &step),
                )
                .map(|()| String::from("null")),
                NativeInput::Touch(step) => run_target_job(
                    self.rt,
                    self.cancellation.clone(),
                    self.session.input_in_document_no_follow(&document, &step),
                )
                .map(|()| String::from("null")),
                NativeInput::ReconcileHover => {
                    self.session
                        .reconcile_hover(&document)
                        .and_then(|reconcile| {
                            serde_json::to_string(&reconcile).map_err(|error| error.to_string())
                        })
                }
                // #570: the frame-addressed inputs ignore the resolved main `document`
                // and pick the named child instead, then drive the identical per-document
                // host path (#537) the main-document arms use.
                NativeInput::MouseInFrame(path, commands) => {
                    let frame =
                        resolve_frame_document(&self.session.documents(native_target)?, &path)?;
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.mouse_input_in_document(&frame, &commands),
                    )
                    .map(|()| String::from("null"))
                }
                NativeInput::DragInFrame(path, step) => {
                    let frame =
                        resolve_frame_document(&self.session.documents(native_target)?, &path)?;
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.input_in_document(&frame, &step),
                    )
                    .map(|()| String::from("null"))
                }
                NativeInput::ReconcileHoverInFrame(path) => {
                    let frame =
                        resolve_frame_document(&self.session.documents(native_target)?, &path)?;
                    self.session.reconcile_hover(&frame).and_then(|reconcile| {
                        serde_json::to_string(&reconcile).map_err(|error| error.to_string())
                    })
                }
                NativeInput::Keyboard(commands) => run_target_job(
                    self.rt,
                    self.cancellation.clone(),
                    self.session
                        .keyboard_input_in_document(&document, &commands),
                )
                .map(|()| String::from("null")),
            }
        })
    }
    fn execute_script(&mut self, job: LiveJob) {
        match job {
            LiveJob::ContinueInitial(reply) => {
                let result = if self.logical_root {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.continue_initial_hydration(),
                    )
                    .map(|outcome| outcome.as_str().to_owned())
                } else {
                    Err("Initial hydration requires the actor root".into())
                };
                let _ = reply.send(result);
            }
            LiveJob::Eval(script, reply) => {
                // The logical Page root can live in an auxiliary V8 context.
                // Legacy liveEval retains the full session drain contract there.
                let _ = reply.send(if self.logical_root {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval(&script),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session.eval_target_script(native_target, &script),
                        )
                    })
                });
            }
            LiveJob::Interaction(script, baseline, reply) => {
                let result = if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval_engine(&script),
                    )
                } else {
                    self.target.with_auxiliary(|target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session.dispatch_target_engine_since(
                                target,
                                &script,
                                baseline.as_deref(),
                            ),
                        )
                    })
                };
                let _ = reply.send(result);
            }
            LiveJob::EngineEval(script, reply) => {
                let _ = reply.send(if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval_engine(&script),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session
                                .eval_target_engine(native_target, &script, false),
                        )
                    })
                });
            }
            LiveJob::EngineCollect(script, reply) => {
                let _ = reply.send(if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.collect_engine(&script),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session
                                .eval_target_engine(native_target, &script, true),
                        )
                    })
                });
            }
            LiveJob::EngineRead(script, reply) => {
                let _ = reply.send(if self.primary {
                    self.session.read_engine(&script)
                } else {
                    self.target.with_auxiliary(|native_target| {
                        self.session.read_target_engine(native_target, &script)
                    })
                });
            }
            LiveJob::EngineReadSnapshot(script, reply) => {
                let _ = reply.send(self.read_snapshot(&script));
            }
            LiveJob::Expression(script, engine, reply) => {
                let result = if !self.primary {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session.eval_target_expression(
                                native_target,
                                &script,
                                engine,
                                false,
                            ),
                        )
                    })
                } else if engine {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval_engine_expression(&script),
                    )
                } else {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval_expression(&script),
                    )
                };
                let _ = reply.send(result);
            }
            LiveJob::ExpressionTracked(script, reply) => {
                let _ = reply.send(if self.primary {
                    run_target_job(
                        self.rt,
                        self.cancellation.clone(),
                        self.session.eval_expression_tracked(&script),
                    )
                } else {
                    self.target.with_auxiliary(|native_target| {
                        run_target_job(
                            self.rt,
                            self.cancellation.clone(),
                            self.session
                                .eval_target_expression_tracked(native_target, &script),
                        )
                    })
                });
            }
            _ => unreachable!("control jobs are dispatched before script jobs"),
        }
    }
    fn read_snapshot(&mut self, script: &str) -> std::result::Result<String, String> {
        let (value, html) = if self.primary {
            let value = self.session.read_engine(script)?;
            (value, self.session.serialize_checked()?)
        } else {
            self.target.with_auxiliary(|target| {
                let value = self.session.read_target_engine(target, script)?;
                Ok((value, self.session.serialize_target(target)?))
            })?
        };
        driver_snapshot(&html, &value)
    }

    fn close(&mut self, reply: SyncSender<std::result::Result<(), String>>) -> bool {
        if self.target == LiveTarget::LegacyRoot {
            *self.final_close = Some(reply);
            return false;
        }
        match self
            .target
            .with_auxiliary(|native_target| self.session.close_target(native_target))
        {
            Ok(alive) => {
                if !alive {
                    *self.final_close = Some(reply);
                    return false;
                }
                let _ = reply.send(Ok(()));
            }
            Err(error) => {
                let _ = reply.send(Err(error));
            }
        }

        true
    }
}

fn finish_actor_target_close(
    rt: &tokio::runtime::Runtime,
    session: PageSession,
    actor: &LiveActor,
    target: LiveTarget,
    cleanup: &mut LiveWorkerCleanup,
    reply: Option<SyncSender<std::result::Result<(), String>>>,
) {
    session.close();
    let completed = match target {
        LiveTarget::LegacyRoot => true,
        LiveTarget::Auxiliary(_) => rt.block_on(
            actor
                .network
                .wait_all_response_completion_async(std::time::Duration::from_secs(5)),
        ),
    };
    cleanup.finish();
    if let Some(reply) = reply {
        let _ = reply.send(
            completed
                .then_some(())
                .ok_or_else(|| "Native target response cancellation did not complete".to_owned()),
        );
    }
}

fn run_actor_loop(
    rt: &tokio::runtime::Runtime,
    mut session: PageSession,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<LiveMessage>,
    root_target: LiveTarget,
    actor: &LiveActor,
    cleanup: &mut LiveWorkerCleanup,
) {
    let legacy = root_target == LiveTarget::LegacyRoot;
    let mut storage_work = session.has_pending_auxiliary_work();
    loop {
        enum Ready {
            Job(Option<LiveMessage>),
            Storage,
        }
        let ready = if !legacy && !session.has_owned_pages() {
            Ready::Job(rt.block_on(rx.recv()))
        } else if storage_work || !legacy {
            rt.block_on(async {
                tokio::select! {
                    biased;
                    job = rx.recv() => Ready::Job(job),
                    _ = poll_actor_work(&mut session, legacy) => Ready::Storage,
                }
            })
        } else {
            let signal = session.storage_event_signal();
            rt.block_on(async {
                tokio::select! {
                    biased;
                    job = rx.recv() => Ready::Job(job),
                    () = signal => Ready::Storage,
                }
            })
        };
        let message = match ready {
            Ready::Job(Some(job)) => job,
            Ready::Job(None) => break,
            Ready::Storage => {
                // Drive continuations while IO is pending, but let host
                // commands interrupt the drain (Close cancels transport).
                storage_work = !storage_work;
                continue;
            }
        };
        // Synchronous guest callbacks may create transports, but a read
        // must not poll the runtime or advance the page event loop.
        let _runtime_context = rt.enter();
        session.flush_network_disposals();
        let (target, job) = match message {
            LiveMessage::Target { target, job } => (target, job),
            LiveMessage::ConfigureContext(bootstrap, reply) => {
                let result = if actor.network.is_closed() {
                    Err("live actor is closed".into())
                } else {
                    session.configure_auxiliary_bootstrap(bootstrap)
                };
                let _ = reply.send(result);
                continue;
            }
            LiveMessage::Shutdown(reply) => {
                session.close();
                cleanup.finish();
                let _ = reply.send(());
                break;
            }
        };
        let primary_result = match target {
            LiveTarget::LegacyRoot => Ok(true),
            LiveTarget::Auxiliary(id) => session.target_is_primary(id),
        };
        let primary = match primary_result {
            Ok(primary) => primary,
            Err(error) if job.requires_live_target() => {
                job.reject(error);
                continue;
            }
            Err(_) => false,
        };
        let cancellation = actor
            .cancellations
            .lock()
            .unwrap()
            .entry(target)
            .or_insert_with(|| tokio::sync::watch::channel(false).0)
            .subscribe();
        if *cancellation.borrow() && job.requires_live_target() {
            job.reject("Native auxiliary target closed".into());
            continue;
        }
        let mut final_close = None;
        let mut worker = TargetWorker {
            rt,
            session: &mut session,
            target,
            primary,
            logical_root: target == root_target,
            cancellation,
            final_close: &mut final_close,
            storage_work: &mut storage_work,
        };
        if !worker.execute(job) {
            finish_actor_target_close(rt, session, actor, target, cleanup, final_close);
            break;
        }
        storage_work |= session.has_pending_auxiliary_work();
    }
}

/// Spawn a session thread, hydrate the page on it, and register it. Returns the id.
/// Async (hydration fetches chunks from a possibly same-process server, so Node's loop
/// must stay free).
pub struct LiveOpenTask {
    fetch_favicons: bool,
    initial_images: turbo_surf_render::InitialDocumentImages,
    receiver: Option<tokio::sync::mpsc::UnboundedReceiver<LiveMessage>>,
    opening_guard: OpeningActorGuard,
    max_resource_bytes: Option<u32>,
    initial_timeout_ms: Option<u32>,
    initial_deadline: Option<std::time::Instant>,
    window_timer_mode: WindowTimerMode,
    response: crate::document_response::DocumentResponse,
    init_script: String,
    engine_init_script: String,
    html: String,
    base_url: String,
    cookies: String,
    user_agent: String,
    client_hints: ClientHints,
    storage: turbo_surf_render::BrowserStorage,
}

#[napi]
impl Task for LiveOpenTask {
    type Output = u32;
    type JsValue = u32;

    fn compute(&mut self) -> Result<u32> {
        let actor = self.opening_guard.actor.clone();
        let mut rx = self
            .receiver
            .take()
            .ok_or_else(|| Error::from_reason("live actor already started"))?;
        actor.started.store(true, Ordering::Release);
        if actor.network.is_closed() {
            finish_actor_without_session(&actor);
            return Err(Error::from_reason("Page session closed"));
        }
        let tx = actor.tx.clone();
        let (open_tx, open_rx) =
            sync_channel::<std::result::Result<(LiveTarget, AuxiliaryPageEventLog), String>>(1);
        let html = std::mem::take(&mut self.html);
        let base = std::mem::take(&mut self.base_url);
        let cookies = std::mem::take(&mut self.cookies);
        let ua = std::mem::take(&mut self.user_agent);
        let client_hints = self.client_hints.clone();
        let storage = self.storage.clone();
        let initial_images = std::mem::take(&mut self.initial_images);
        let response = self.response.clone();
        let fetch_favicons = self.fetch_favicons;
        let reserved = response.host_network_log;
        let id = actor.id;
        let network = actor.network.clone();
        let worker_network = network.clone();
        let init_script = std::mem::take(&mut self.init_script);
        let engine_init_script = std::mem::take(&mut self.engine_init_script);
        let initial_timeout_ms = self.initial_timeout_ms;
        let window_timer_mode = self.window_timer_mode;
        let viewport = response.viewport;
        let max_resource_bytes = self.max_resource_bytes;
        let auxiliary = actor.auxiliary.clone();
        let history_log = actor.history_log.clone();
        let worker_actor = actor.clone();
        let initial_goal = self.response.initial_hydration_goal;
        let initial_deadline = self.initial_deadline;
        let retain_initial_timeout = self.response.retain_initial_hydration_timeout;
        let auxiliary_policy = self.response.auxiliary_policy.unwrap_or_default();
        let root_bootstrap = AuxiliaryBootstrap {
            init_script: self.response.page_init_script.clone(),
            engine_init_script: self.response.page_engine_init_script.clone(),
        };
        let auxiliary_bootstrap = AuxiliaryBootstrap {
            init_script: self.response.auxiliary_init_script.clone(),
            engine_init_script: self.response.auxiliary_engine_init_script.clone(),
        };
        let spawned = thread::Builder::new().spawn(move || {
            let mut cleanup = LiveWorkerCleanup {
                id,
                network: worker_network.clone(),
                auxiliary: auxiliary.clone(),
                finished: worker_actor.finished.clone(),
            };
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = open_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let (session, root_target) = match rt.block_on(
                PageSession::open_with_document_response_and_auxiliary_services(
                    &html,
                    &base,
                    &cookies,
                    &ua,
                    DEFAULT_RENDER_BUDGET_MS,
                    &init_script,
                    client_hints,
                    &response.headers,
                    storage,
                    response.metadata,
                    None,
                    PageSessionOptions {
                        identity: None,
                        timezone: None,
                        init_scripts: vec![],
                        fetch_favicons,
                        initial_hydration_goal: initial_goal,
                        initial_hydration_deadline: initial_deadline,
                        animation_policy: None,
                        max_resource_bytes: max_resource_bytes.map(|bytes| bytes as usize),
                        initial_hydration_budget_ms: initial_timeout_ms.map(u64::from),
                        viewport,
                        window_timer_mode,
                        initial_cursor: None,
                        gesture_defaults: None,
                    },
                    &engine_init_script,
                    Some(worker_network.clone()),
                    AuxiliaryHostServices {
                        initial_cancel: None,
                        initial_images,
                        bootstrap: auxiliary_bootstrap,
                        root_bootstrap,
                        root_history: response.root_history,
                        history_log,
                        events: auxiliary,
                        policy: auxiliary_policy,
                    },
                ),
            ) {
                Ok(mut s) => {
                    s.enable_future_favicon_fetches();
                    if worker_network.is_closed() {
                        s.close();
                        let _ = open_tx.send(Err("Page session closed".into()));
                        return;
                    }
                    let initial_history_error = s.reconcile_interrupted_history().err();
                    if let Some(error) = &initial_history_error {
                        eprintln!("Initial document history reconciliation: {error}");
                    }
                    let history_retired_root = initial_history_error.is_some()
                        && worker_actor
                            .auxiliary
                            .root()
                            .and_then(|target| worker_actor.auxiliary.info(&target))
                            .is_some_and(|info| info.closed);
                    if let Some(timeout) =
                        initial_timeout_ms.filter(|_| s.hydration_diagnostics().budget_exceeded)
                    {
                        if !(retain_initial_timeout
                            || initial_root_close_requested(&worker_actor)
                            || history_retired_root)
                            || !matches!(
                                s.auxiliary_event_log().capability(),
                                AuxiliaryCapability::Supported
                            )
                        {
                            s.close();
                            let _ =
                                open_tx.send(Err(format!("navigation timeout after {timeout}ms")));
                            return;
                        }
                        let Ok(mut status) = worker_actor.initial_hydration_timeout.lock() else {
                            s.close();
                            let _ = open_tx.send(Err("initial hydration status poisoned".into()));
                            return;
                        };
                        *status = Some(timeout);
                    }
                    let root = match initialized_root_target(&mut s).and_then(|root| {
                        cache_initial_hydration_progress(&worker_actor, &s)?;
                        Ok(root)
                    }) {
                        Ok(root) => root,
                        Err(error) => {
                            s.close();
                            let _ = open_tx.send(Err(error));
                            return;
                        }
                    };
                    let auxiliary = s.auxiliary_event_log();
                    cleanup.auxiliary = auxiliary.clone();
                    worker_actor.opening.store(false, Ordering::Release);
                    let _ = open_tx.send(Ok((root, auxiliary)));
                    (s, root)
                }
                Err(e) => {
                    let _ = open_tx.send(Err(e));
                    return;
                }
            };
            run_actor_loop(
                &rt,
                session,
                &mut rx,
                root_target,
                &worker_actor,
                &mut cleanup,
            );
        });
        if let Err(error) = spawned {
            finish_actor_without_session(&actor);
            return Err(Error::from_reason(format!(
                "live actor thread could not start: {error}"
            )));
        }
        let opened = open_rx
            .recv()
            .map_err(|_| "live session thread died during open".to_owned())
            .and_then(|value| value);
        let (root, auxiliary) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                opening_networks().lock().unwrap().remove(&id);
                network.close();
                return Err(Error::from_reason(error));
            }
        };
        let mut live = live_registry()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        let mut opening = opening_networks()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        if network.is_closed() || reserved.is_some() && !opening.contains_key(&id) {
            let (reply, _) = sync_channel(1);
            let _ = tx.send(LiveMessage::Shutdown(reply));
            return Err(Error::from_reason("Page session closed"));
        }
        let auxiliary_root = match root {
            LiveTarget::Auxiliary(id) => Some(id.to_string()),
            LiveTarget::LegacyRoot => None,
        };
        debug_assert_eq!(actor.auxiliary.root(), auxiliary_root);
        debug_assert_eq!(auxiliary.root(), actor.auxiliary.root());
        let root_closing = actor
            .cancellations
            .lock()
            .map_err(|_| Error::from_reason("actor cancellation registry poisoned"))?
            .get(&root)
            .is_some_and(|cancel| *cancel.borrow());
        if root_closing
            || auxiliary_root
                .as_deref()
                .and_then(|id| actor.auxiliary.info(id))
                .is_some_and(|info| info.closed)
        {
            opening.remove(&id);
            self.opening_guard.committed = true;
            return Err(Error::from_reason(
                "Page target closed during initialization",
            ));
        }
        live.insert(
            id,
            LiveConnection {
                actor,
                target: root,
            },
        );
        opening.remove(&id);
        self.opening_guard.committed = true;
        Ok(id)
    }

    fn resolve(&mut self, _env: Env, id: u32) -> Result<u32> {
        Ok(id)
    }
}

/// Open a live page session (hydrate + keep alive). Returns a session id.
#[napi]
#[allow(clippy::too_many_arguments)]
pub fn live_open(
    html: String,
    base_url: String,
    cookies: Option<String>,
    user_agent: Option<String>,
    request_state_id: Option<u32>,
    document_response: Option<String>,
    init_script: Option<String>,
    timeout_ms: Option<u32>,
    max_resource_bytes: Option<u32>,
    engine_init_script: Option<String>,
    real_time_timers: Option<bool>,
    image_document: Option<u32>,
) -> Result<AsyncTask<LiveOpenTask>> {
    let initial_deadline = timeout_ms.filter(|timeout| *timeout > 0).map(|timeout| {
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout))
    });
    // Parent the V8 platform on the main thread before the live session's worker thread
    // creates the isolate — see `turbo_surf_render::ensure_platform`.
    crate::ensure_render_init();
    let state = crate::request_state(request_state_id)?;
    let has_response = document_response.is_some();
    let response = crate::document_response::parse(document_response)?;
    let fetch_favicons = has_response && response.metadata.status != 0;
    let (_, receiver, opening_guard) = prepare_live_actor(
        response.host_network_log,
        state.storage.context_emulation_handle(),
    )?;
    let initial_images = state.document_images.take(image_document, &base_url);
    Ok(AsyncTask::new(LiveOpenTask {
        fetch_favicons,
        initial_images,
        receiver: Some(receiver),
        opening_guard,
        max_resource_bytes,
        initial_timeout_ms: timeout_ms.filter(|timeout| *timeout > 0),
        initial_deadline,
        window_timer_mode: if real_time_timers.unwrap_or(false) {
            WindowTimerMode::RealTime
        } else {
            WindowTimerMode::Virtual
        },
        response,
        init_script: init_script.unwrap_or_default(),
        engine_init_script: engine_init_script.unwrap_or_default(),
        html,
        base_url,
        cookies: cookies.unwrap_or_default(),
        user_agent: user_agent.unwrap_or_default(),
        client_hints: state.client_hints,
        storage: state.storage,
    }))
}

pub struct LiveResizeTask {
    id: u32,
    width: u32,
    height: u32,
}

#[napi]
impl Task for LiveResizeTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(self.id, LiveJob::Resize(self.width, self.height, reply))
            .map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live resize worker dropped reply"))?
            .map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}

pub struct LiveInitialHydrationTask {
    id: u32,
}
#[napi]
impl Task for LiveInitialHydrationTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(self.id, LiveJob::ContinueInitial(reply)).map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("initial hydration worker dropped reply"))?
            .map_err(Error::from_reason)
    }
    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}
/// Continue only this actor's original opening document toward its requested load goal.
#[napi]
pub fn live_continue_initial_hydration(id: u32) -> Result<AsyncTask<LiveInitialHydrationTask>> {
    let _ = live_initial_hydration_status(id)?;
    Ok(AsyncTask::new(LiveInitialHydrationTask { id }))
}

/// Update a live session's private host viewport and deliver rendering steps.
#[napi]
pub fn live_resize(id: u32, width: u32, height: u32) -> AsyncTask<LiveResizeTask> {
    AsyncTask::new(LiveResizeTask { id, width, height })
}

/// Run `script` in the live isolate, drain to quiescence, return `String(__RESULT||'')`.
/// Async — the script may trigger fetches to a same-process server.
pub struct LiveEvalTask {
    id: u32,
    script: String,
    expression: bool,
    tracked: bool,
    engine: bool,
    collect: bool,
    interaction: bool,
    navigation_baseline: Option<String>,
}

#[napi]
impl Task for LiveEvalTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(
            self.id,
            if self.interaction {
                LiveJob::Interaction(
                    std::mem::take(&mut self.script),
                    self.navigation_baseline.take(),
                    reply,
                )
            } else if self.tracked {
                LiveJob::ExpressionTracked(std::mem::take(&mut self.script), reply)
            } else if self.expression {
                LiveJob::Expression(std::mem::take(&mut self.script), self.engine, reply)
            } else if self.collect {
                LiveJob::EngineCollect(std::mem::take(&mut self.script), reply)
            } else if self.engine {
                LiveJob::EngineEval(std::mem::take(&mut self.script), reply)
            } else {
                LiveJob::Eval(std::mem::take(&mut self.script), reply)
            },
        )
        .map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live session dropped eval reply"))?
            .map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, out: String) -> Result<String> {
        Ok(out)
    }
}

/// Eval JS in a live session (async).
#[napi]
pub fn live_eval(id: u32, script: String) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: false,
        interaction: false,
        navigation_baseline: None,
        tracked: false,
        collect: false,
        engine: false,
    })
}

/// [`live_eval`] for a driver script that needs the engine namespace: the script runs as
/// a function body whose `__tsNs` parameter is the namespace (turbo-dom#222).
#[napi]
pub fn live_eval_engine(id: u32, script: String, collect: Option<bool>) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: false,
        interaction: false,
        navigation_baseline: None,
        tracked: false,
        collect: collect.unwrap_or(false),
        engine: true,
    })
}

/// Dispatch a trusted interaction and await navigation admitted by its actual target.
#[napi]
pub fn live_dispatch_engine(
    id: u32,
    script: String,
    navigation_baseline: Option<String>,
) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: false,
        tracked: false,
        collect: false,
        engine: true,
        interaction: true,
        navigation_baseline,
    })
}

/// Evaluate an expression and await its actual native Promise completion.
#[napi]
pub fn live_eval_expression(id: u32, script: String) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: true,
        interaction: false,
        navigation_baseline: None,
        tracked: false,
        collect: false,
        engine: false,
    })
}

/// Evaluate and return a JSON envelope with the result and host-owned sync invalidation.
#[napi]
pub fn live_eval_expression_tracked(id: u32, script: String) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: true,
        interaction: false,
        navigation_baseline: None,
        tracked: true,
        collect: false,
        engine: false,
    })
}

/// Await a trusted driver expression without exposing its namespace to guest functions.
#[napi]
pub fn live_eval_engine_expression(id: u32, script: String) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script,
        expression: true,
        interaction: false,
        navigation_baseline: None,
        tracked: false,
        collect: false,
        engine: true,
    })
}

/// Deliver one typed native trusted-input request to the live actor and await its
/// receipt. Async: a pointer/drag step runs the app's own handlers and may admit a
/// navigation, so Node's loop stays free while the native target works.
pub struct LiveNativeInputTask {
    id: u32,
    request: Option<NativeInput>,
}

#[napi]
impl Task for LiveNativeInputTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let request = self
            .request
            .take()
            .ok_or_else(|| Error::from_reason("native input request already dispatched"))?;
        let (reply, rx) = sync_channel(1);
        live_send(self.id, LiveJob::NativeInput(request, reply)).map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live session dropped native input reply"))?
            .map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, out: String) -> Result<String> {
        Ok(out)
    }
}

/// Parse a JSON `MouseCommand` array into a typed native pointer request.
fn mouse_request(commands: &str) -> std::result::Result<NativeInput, String> {
    serde_json::from_str::<Vec<MouseCommand>>(commands)
        .map(NativeInput::Mouse)
        .map_err(|error| format!("Invalid mouse commands: {error}"))
}

/// Parse a JSON `KeyboardCommand` array into a typed native keyboard request. Admission
/// (layout mapping, assertions, bounds) runs render-side at dispatch; here we only decode
/// the wire shape. Key text never appears in a decode error (serde names the field/op).
fn keyboard_request(commands: &str) -> std::result::Result<NativeInput, String> {
    serde_json::from_str::<Vec<KeyboardCommand>>(commands)
        .map(NativeInput::Keyboard)
        .map_err(|error| format!("Invalid keyboard commands: {error}"))
}

/// Parse a JSON `DragCommand` object into a single `{"drag": …}` native input step.
fn drag_request(command: &str) -> std::result::Result<NativeInput, String> {
    let value: serde_json::Value =
        serde_json::from_str(command).map_err(|error| format!("Invalid drag command: {error}"))?;
    Ok(NativeInput::Drag(serde_json::json!([{ "drag": value }])))
}

/// Deliver trusted native pointer input (move/down/up/click/wheel) to the live session's
/// addressed document. `commands` is a JSON array of merged `MouseCommand` objects
/// (`{"kind":"move","x":…,"y":…,"steps":…}`, `{"kind":"wheel","delta_x":…,"delta_y":…}`,
/// …); omitted per-command `modifiers` inherit the native held-keyboard state.
#[napi]
pub fn live_mouse_input(id: u32, commands: String) -> Result<AsyncTask<LiveNativeInputTask>> {
    let request = mouse_request(&commands).map_err(Error::from_reason)?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(request),
    }))
}

/// Deliver one host-recognized trusted tap in top-level CSS coordinates.
#[napi]
pub fn live_touch_tap(id: u32, x: f64, y: f64) -> Result<AsyncTask<LiveNativeInputTask>> {
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return Err(Error::from_reason(
            "Native touch requires finite nonnegative coordinates",
        ));
    }
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(NativeInput::Touch(json!([{ "touch": { "x": x, "y": y } }]))),
    }))
}

/// Drive one native HTML5 drag-and-drop lifecycle in the addressed document. `command`
/// is a JSON `DragCommand` object (`{"source":…, "target"?:…, "steps"?:…, "data"?:…}`);
/// the render layer validates it and owns the one operation-scoped `DataTransfer`.
#[napi]
pub fn live_drag(id: u32, command: String) -> Result<AsyncTask<LiveNativeInputTask>> {
    let request = drag_request(&command).map_err(Error::from_reason)?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(request),
    }))
}

/// Deliver trusted native keyboard input to the live session's addressed document (#568,
/// over the #542 keyboard stack). `commands` is a JSON array of merged `KeyboardCommand`
/// objects (`{"op":"down","code":"KeyA"}`, `{"op":"press","code":"KeyA","modifiers":["Control"]}`,
/// `{"op":"type","text":"…"}`, …). A whole `type` string travels as one command — one
/// native call, not one round-trip per character. The executor owns held-key, modifier
/// and selection state, shared with the native mouse.
#[napi]
pub fn live_keyboard_input(id: u32, commands: String) -> Result<AsyncTask<LiveNativeInputTask>> {
    let request = keyboard_request(&commands).map_err(Error::from_reason)?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(request),
    }))
}

/// Run one owner-scoped native hover reconciliation pass in the addressed document and
/// return its JSON `{changed, revision}` receipt (#544).
#[napi]
pub fn live_reconcile_hover(id: u32) -> AsyncTask<LiveNativeInputTask> {
    AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(NativeInput::ReconcileHover),
    })
}

/// Build the engine driver that selects the trusted-index element's text through the
/// native DOM selection control (#569): an `<input>`/`<textarea>` uses the real native
/// `select()`; any other element gets a `Range` over its node contents committed to the
/// document `Selection`. This is the native selection seam (the #542 selection
/// subsystem), never a synthetic `selectionchange`/event recreation. It runs as an
/// engine body, so the driver result is read from `globalThis.__RESULT`
/// (`"OK"`, or `"NO_MATCH"` when the resolved index no longer addresses an element).
fn select_text_script(index: u32) -> String {
    format!(
        "const element = __tsNs.tcLocatorAll()[{index}];\
         if (!element) {{ globalThis.__RESULT = \"NO_MATCH\"; }} else {{\
           const doc = element.ownerDocument, view = doc.defaultView, tag = element.tagName;\
           if ((tag === \"INPUT\" || tag === \"TEXTAREA\") && typeof element.select === \"function\") {{\
             element.select();\
           }} else {{\
             const range = doc.createRange();\
             range.selectNodeContents(element);\
             const selection = view.getSelection();\
             selection.removeAllRanges();\
             selection.addRange(range);\
           }}\
           globalThis.__RESULT = \"OK\";\
         }}"
    )
}

/// Select the trusted-index element's text through the native DOM selection seam and
/// await the driver (#569). Mirrors the #538 native-input bindings at the shim/NAPI
/// boundary; it reuses the engine-eval job so the selection runs in the addressed
/// target's main realm over the native `Selection`/`Range`/`select()` controls. Backs
/// the Playwright-shim `Locator.selectText`.
#[napi]
pub fn live_select_text(id: u32, index: u32) -> AsyncTask<LiveEvalTask> {
    AsyncTask::new(LiveEvalTask {
        id,
        script: select_text_script(index),
        expression: false,
        interaction: false,
        navigation_baseline: None,
        tracked: false,
        collect: false,
        engine: true,
    })
}

/// Parse a JSON array of `querySelectorAll('iframe')` indices into a frame path. The
/// shim emits non-negative integers; a malformed or empty path is refused so a frame
/// input can never silently retarget the main document.
fn frame_path(path: &str) -> std::result::Result<Vec<usize>, String> {
    let parsed: Vec<usize> =
        serde_json::from_str(path).map_err(|error| format!("Invalid frame path: {error}"))?;
    if parsed.is_empty() {
        return Err("Frame input requires a non-empty frame path".into());
    }
    Ok(parsed)
}

/// Deliver trusted native pointer input to the child-frame document named by `path`
/// (#570). `commands` is the same merged `MouseCommand` array `live_mouse_input` takes;
/// coordinates stay top-level-viewport and the host converts them into the frame's
/// local coordinates.
#[napi]
pub fn live_mouse_input_in_frame(
    id: u32,
    path: String,
    commands: String,
) -> Result<AsyncTask<LiveNativeInputTask>> {
    let path = frame_path(&path).map_err(Error::from_reason)?;
    let commands = serde_json::from_str::<Vec<MouseCommand>>(&commands)
        .map_err(|error| Error::from_reason(format!("Invalid mouse commands: {error}")))?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(NativeInput::MouseInFrame(path, commands)),
    }))
}

/// Drive one native HTML5 drag lifecycle inside the child-frame document named by `path`
/// (#570); `command` is the same `DragCommand` object `live_drag` takes, resolved in the
/// frame's own document.
#[napi]
pub fn live_drag_in_frame(
    id: u32,
    path: String,
    command: String,
) -> Result<AsyncTask<LiveNativeInputTask>> {
    let path = frame_path(&path).map_err(Error::from_reason)?;
    let value: serde_json::Value = serde_json::from_str(&command)
        .map_err(|error| Error::from_reason(format!("Invalid drag command: {error}")))?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(NativeInput::DragInFrame(
            path,
            serde_json::json!([{ "drag": value }]),
        )),
    }))
}

/// Run one owner-scoped hover reconciliation pass over the child-frame document named by
/// `path` (#570) and return its JSON `{changed, revision}` receipt.
#[napi]
pub fn live_reconcile_hover_in_frame(
    id: u32,
    path: String,
) -> Result<AsyncTask<LiveNativeInputTask>> {
    let path = frame_path(&path).map_err(Error::from_reason)?;
    Ok(AsyncTask::new(LiveNativeInputTask {
        id,
        request: Some(NativeInput::ReconcileHoverInFrame(path)),
    }))
}

pub struct LiveContentTask {
    id: u32,
    html: String,
    wait_until: String,
    timeout_ms: Option<u32>,
}

#[napi]
impl Task for LiveContentTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(
            self.id,
            LiveJob::Content(
                std::mem::take(&mut self.html),
                self.wait_until.clone(),
                self.timeout_ms.map(u64::from),
                reply,
            ),
        )
        .map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live content worker dropped reply"))?
            .map_err(Error::from_reason)
    }
    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}

/// Replace live document contents through the native parser/resource lifecycle.
#[napi]
pub fn live_set_content(
    id: u32,
    html: String,
    wait_until: Option<String>,
    timeout_ms: Option<u32>,
) -> AsyncTask<LiveContentTask> {
    AsyncTask::new(LiveContentTask {
        id,
        html,
        wait_until: wait_until.unwrap_or_else(|| "load".into()),
        timeout_ms,
    })
}

/// Drain transport events without queueing behind an isolate awaiting its body.
#[napi]
pub async fn live_network_log(id: u32) -> Result<String> {
    Ok(network_log(id)?.drain_batch())
}

/// Host decisions share the native transport hub without taking the isolate actor.
#[napi]
pub fn live_network_log_publish_intercepted(id: u32, header: String, body: Buffer) -> Result<()> {
    let mut header: serde_json::Value = serde_json::from_str(&header)
        .map_err(|_| Error::from_reason("Invalid intercepted response"))?;
    if !header.is_object() {
        return Err(Error::from_reason("Invalid intercepted response"));
    }
    if let Some(target) = intercepted_page_owner(id)? {
        stamp_intercepted_owner(&mut header, &target)?;
    }
    network_log(id)?.publish_intercepted_response(header, &body);
    Ok(())
}

fn intercepted_page_owner(id: u32) -> Result<Option<String>> {
    let connection = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?
        .get(&id)
        .map(|connection| (connection.actor.clone(), connection.target));
    if let Some((actor, target)) = connection {
        return match target {
            LiveTarget::LegacyRoot => Ok(None),
            LiveTarget::Auxiliary(target) => verified_intercepted_owner(&actor, target.to_string()),
        };
    }
    let actor = live_actor(id)?;
    if actor.id != id || !actor.opening.load(Ordering::Acquire) {
        return Err(Error::from_reason("Intercepted response target is closed"));
    }
    match actor.auxiliary.capability() {
        AuxiliaryCapability::Unsupported { .. } => Ok(None),
        AuxiliaryCapability::Supported => {
            let root = actor.auxiliary.root().ok_or_else(|| {
                Error::from_reason("Intercepted response root is not initialized")
            })?;
            verified_intercepted_owner(&actor, root)
        }
        AuxiliaryCapability::Pending => Err(Error::from_reason(
            "Intercepted response owner is not initialized",
        )),
    }
}

fn verified_intercepted_owner(actor: &LiveActor, target: String) -> Result<Option<String>> {
    if actor.auxiliary.is_closed() || actor.auxiliary.info(&target).is_none_or(|info| info.closed) {
        return Err(Error::from_reason("Intercepted response target is closed"));
    }
    Ok(Some(target))
}

fn stamp_intercepted_owner(header: &mut serde_json::Value, target: &str) -> Result<()> {
    let context = header
        .as_object_mut()
        .ok_or_else(|| Error::from_reason("Invalid intercepted response"))?
        .entry("context")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| Error::from_reason("Invalid intercepted response context"))?;
    let frame = context
        .entry("frame")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| Error::from_reason("Invalid intercepted response frame"))?;
    frame.insert("pageId".to_owned(), target.into());
    Ok(())
}

/// Wait on native transport notifications without occupying the isolate actor.
#[napi]
pub async fn live_network_log_wait(id: u32, wake: String) -> Result<String> {
    let wake = wake
        .parse::<u64>()
        .map_err(|_| Error::from_reason("Invalid network wake token"))?;
    let log = network_log(id)?;
    let (wake, closed) = log.wait_for_events(wake).await;
    Ok(serde_json::json!({"wake":wake.to_string(),"closed":closed}).to_string())
}
#[napi]
pub fn live_network_log_wake(id: u32) -> Result<()> {
    network_log(id)?.wake();
    Ok(())
}
/// Discard unobserved console argument IDs at the next safe isolate boundary.
#[napi]
pub fn live_network_log_discard_handles(id: u32, ids: String) -> Result<()> {
    let ids = serde_json::from_str::<Vec<u32>>(&ids)
        .map_err(|_| Error::from_reason("Invalid console argument IDs"))?;
    network_log(id)?.discard_handles(ids);
    let _ = live_send(id, LiveJob::CleanupNetwork);
    Ok(())
}

/// Acknowledge only the event batch already processed by the host driver.
#[napi]
pub fn live_network_log_acknowledge(id: u32, revision: String) -> Result<()> {
    let revision = revision
        .parse::<u64>()
        .map_err(|_| Error::from_reason("Invalid network revision"))?;
    if !network_log(id)?.acknowledge(revision) {
        return Err(Error::from_reason("Invalid network revision"));
    }
    Ok(())
}

/// Return a synchronous driver query without pumping the page event loop.
#[napi]
pub fn live_read_engine(id: u32, script: String) -> Result<String> {
    let (reply, rx) = sync_channel(1);
    live_send(id, LiveJob::EngineRead(script, reply)).map_err(Error::from_reason)?;
    // A preceding asynchronous command may await the caller's localhost server.
    // Bound this wait so a synchronous query cannot deadlock that Node event loop.
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| Error::from_reason("live session is busy or engine read timed out"))?
        .map_err(Error::from_reason)
}

/// Read the driver value and current HTML atomically without pumping the page.
#[napi]
pub fn live_read_snapshot(id: u32, script: String) -> Result<String> {
    let (reply, rx) = sync_channel(1);
    live_send(id, LiveJob::EngineReadSnapshot(script, reply)).map_err(Error::from_reason)?;
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| Error::from_reason("live session is busy or engine snapshot timed out"))?
        .map_err(Error::from_reason)
}

fn driver_snapshot(html: &str, value: &str) -> std::result::Result<String, String> {
    let value: Value = serde_json::from_str(value)
        .map_err(|error| format!("Invalid engine snapshot value: {error}"))?;
    Ok(json!({"html": html, "value": value}).to_string())
}

/// A non-pumping engine read whose actor queue wait leaves Node available for IO.
pub struct LiveReadTask {
    id: u32,
    script: String,
    snapshot: bool,
}

#[napi]
impl Task for LiveReadTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        let script = std::mem::take(&mut self.script);
        let job = if self.snapshot {
            LiveJob::EngineReadSnapshot(script, reply)
        } else {
            LiveJob::EngineRead(script, reply)
        };
        live_send(self.id, job).map_err(Error::from_reason)?;
        let result = if self.snapshot {
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| {
                    Error::from_reason("live session is busy or engine snapshot timed out")
                })?
        } else {
            rx.recv()
                .map_err(|_| Error::from_reason("live session dropped engine read reply"))?
        };
        result.map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}

/// Read the live realm without pumping it, asynchronously waiting for the actor.
#[napi]
pub fn live_read_engine_async(id: u32, script: String) -> AsyncTask<LiveReadTask> {
    AsyncTask::new(LiveReadTask {
        id,
        script,
        snapshot: false,
    })
}

/// Atomically capture HTML and a driver value while leaving Node available for IO.
#[napi]
pub fn live_read_snapshot_async(id: u32, script: String) -> AsyncTask<LiveReadTask> {
    AsyncTask::new(LiveReadTask {
        id,
        script,
        snapshot: true,
    })
}

/// Serialize the live DOM to HTML (sync — no network).
#[napi]
pub fn live_serialize(id: u32) -> Result<String> {
    let (reply, rx) = sync_channel(1);
    live_send(id, LiveJob::Serialize(reply)).map_err(Error::from_reason)?;
    rx.recv()
        .map_err(|_| Error::from_reason("live session dropped serialize reply"))?
        .map_err(Error::from_reason)
}

/// The live session's cookies (storageState JSON) — carries the session a later
/// navigation needs after an in-page login (sync — no network).
#[napi]
pub fn live_cookies(id: u32) -> Result<String> {
    let (reply, rx) = sync_channel(1);
    live_send(id, LiveJob::Cookies(reply)).map_err(Error::from_reason)?;
    rx.recv()
        .map_err(|_| Error::from_reason("live session dropped cookies reply"))?
        .map_err(Error::from_reason)
}

/// Replace the live context cookie jar without reopening its document.
#[napi]
pub fn live_set_cookies(id: u32, cookies: String) -> Result<()> {
    let (reply, rx) = sync_channel(1);
    live_send(id, LiveJob::SetCookies(cookies, reply)).map_err(Error::from_reason)?;
    rx.recv()
        .map_err(|_| Error::from_reason("live session dropped cookie update reply"))?
        .map_err(Error::from_reason)
}

/// Close one actual target; only its final actor close returns a lifecycle snapshot.
#[napi]
pub fn live_close(id: u32) -> Result<Option<String>> {
    if live_actor(id).is_ok_and(|actor| actor.opening.load(Ordering::Acquire)) {
        return Err(Error::from_reason(
            "live actor is opening; use actor close to cancel initialization",
        ));
    }
    let (tx, opening) = {
        let mut live = live_registry()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        let mut opening = opening_networks()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        (live.remove(&id), opening.remove(&id))
    };
    if let Some(log) = opening {
        log.close();
    }
    if let Some(connection) = tx {
        let _closing = ActiveActorClose::new(connection.actor.clone());
        let owner = match connection.target {
            LiveTarget::LegacyRoot => "legacy-root".to_owned(),
            LiveTarget::Auxiliary(target) => target.to_string(),
        };
        connection.actor.network.dialogs().cancel_owner(&owner);
        connection
            .actor
            .cancellations
            .lock()
            .unwrap()
            .entry(connection.target)
            .or_insert_with(|| tokio::sync::watch::channel(false).0)
            .send_replace(true);
        let (reply, rx) = sync_channel(1);
        if connection
            .actor
            .tx
            .send(LiveMessage::Target {
                target: connection.target,
                job: LiveJob::Close(reply),
            })
            .is_ok()
        {
            rx.recv()
                .map_err(|_| Error::from_reason("live session dropped close reply"))?
                .map_err(Error::from_reason)?;
        }
        if connection.actor.auxiliary.is_closed() {
            return Ok(Some(auxiliary_snapshot(&connection.actor).to_string()));
        }
    }
    Ok(None)
}

pub struct LiveOpeningCloseTask {
    actor: Arc<LiveActor>,
    target: u64,
}

impl LiveOpeningCloseTask {
    fn closed_snapshot(&self) -> Result<String> {
        if !self.actor.network.wait_target_response_completion(
            &self.target.to_string(),
            std::time::Duration::from_secs(5),
        ) {
            return Err(Error::from_reason(
                "Native target response cancellation did not complete",
            ));
        }
        if !self
            .actor
            .auxiliary
            .info(&self.target.to_string())
            .is_some_and(|info| info.closed)
        {
            return Err(Error::from_reason("Native opening target did not close"));
        }
        {
            // Open checks root liveness and publishes its alias under this same lock.
            let mut live = live_registry()
                .lock()
                .map_err(|_| Error::from_reason("session registry poisoned"))?;
            live.retain(|_, connection| {
                connection.actor.id != self.actor.id
                    || connection.target != LiveTarget::Auxiliary(self.target)
            });
        }
        Ok(auxiliary_snapshot(&self.actor).to_string())
    }
}

#[napi]
impl Task for LiveOpeningCloseTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        if self
            .actor
            .auxiliary
            .info(&self.target.to_string())
            .is_some_and(|info| info.closed)
        {
            return self.closed_snapshot();
        }
        let _closing = ActiveActorClose::new(self.actor.clone());
        let (reply, receiver) = sync_channel(1);
        self.actor
            .tx
            .send(LiveMessage::Target {
                target: LiveTarget::Auxiliary(self.target),
                job: LiveJob::Close(reply),
            })
            .map_err(|_| Error::from_reason("live actor worker gone"))?;
        receiver
            .recv()
            .map_err(|_| Error::from_reason("live target dropped close reply"))?
            .map_err(Error::from_reason)?;
        self.closed_snapshot()
    }

    fn resolve(&mut self, _env: Env, result: String) -> Result<String> {
        Ok(result)
    }
}

/// Cancel one registered opening target without retiring its surviving auxiliaries.
#[napi]
pub fn live_close_opening_target(
    id: u32,
    target: String,
) -> Result<AsyncTask<LiveOpeningCloseTask>> {
    let actor = live_actor(id)?;
    if actor.id != id {
        return Err(Error::from_reason(
            "Opening close requires the actual actor token",
        ));
    }
    let target_id = parse_auxiliary_target(&target)?;
    actor
        .auxiliary
        .info(&target)
        .ok_or_else(|| Error::from_reason("Native target ownership is unavailable"))?;
    if actor.auxiliary.root().as_deref() != Some(target.as_str()) {
        return Err(Error::from_reason(
            "Opening root target ownership is unavailable",
        ));
    }
    actor
        .cancellations
        .lock()
        .unwrap()
        .entry(LiveTarget::Auxiliary(target_id))
        .or_insert_with(|| tokio::sync::watch::channel(false).0)
        .send_replace(true);
    actor.network.dialogs().cancel_owner(&target);
    actor.network.cancel_target(&target);
    Ok(AsyncTask::new(LiveOpeningCloseTask {
        actor,
        target: target_id,
    }))
}

/// Observe one real target without entering the actor or consuming transport events.
#[napi]
pub fn live_target_network_state(id: u32) -> Result<String> {
    let (actor, target) = {
        let live = live_registry()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        let connection = live
            .get(&id)
            .ok_or_else(|| Error::from_reason("no such live session"))?;
        let target = connection
            .target
            .with_auxiliary(Ok)
            .map_err(Error::from_reason)?;
        (connection.actor.clone(), target)
    };
    let info = actor
        .auxiliary
        .info(&target.to_string())
        .ok_or_else(|| Error::from_reason("Native target ownership is unavailable"))?;
    let mut state = actor.network.target_network_state(&target.to_string());
    let cancelling = actor
        .cancellations
        .lock()
        .unwrap()
        .get(&LiveTarget::Auxiliary(target))
        .is_some_and(|cancel| *cancel.borrow());
    state["closed"] = (info.closed || cancelling || actor.auxiliary.is_closed()).into();
    if actor.opening.load(Ordering::Acquire) {
        state["pendingNavigation"] = true.into();
    }
    Ok(state.to_string())
}

/// Read one authenticated target's native history metadata without entering V8.
fn history_snapshot_owner(id: u32) -> Result<(Arc<LiveActor>, String)> {
    let (actor, target) = {
        let live = live_registry()
            .lock()
            .map_err(|_| Error::from_reason("session registry poisoned"))?;
        let connection = live
            .get(&id)
            .ok_or_else(|| Error::from_reason("no such live session"))?;
        let target = connection
            .target
            .with_auxiliary(Ok)
            .map_err(Error::from_reason)?;
        (connection.actor.clone(), target)
    };
    let key = target.to_string();
    let info = actor
        .auxiliary
        .info(&key)
        .ok_or_else(|| Error::from_reason("Native target ownership is unavailable"))?;
    let cancelling = actor
        .cancellations
        .lock()
        .map_err(|_| Error::from_reason("target cancellation registry poisoned"))?
        .get(&LiveTarget::Auxiliary(target))
        .is_some_and(|cancel| *cancel.borrow());
    if info.closed || cancelling || actor.auxiliary.is_closed() {
        return Err(Error::from_reason("Native history target is closed"));
    }
    Ok((actor, key))
}

#[napi]
pub fn live_target_history_state(id: u32) -> Result<String> {
    let (actor, key) = history_snapshot_owner(id)?;
    actor
        .history_log
        .snapshot(&key)
        .map(|value| value.to_string())
        .map_err(Error::from_reason)
}

/// Wait on an owned publication without occupying the libuv pool that active
/// navigation/host-route commands need to finish. Deadline includes queue time.
#[napi]
pub fn live_target_history_state_async(
    env: Env,
    id: u32,
    timeout_ms: u32,
) -> Result<napi::JsObject> {
    let (actor, target) = history_snapshot_owner(id)?;
    let deadline = (timeout_ms != 0).then(|| {
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms))
    });
    env.spawn_future(async move {
        let value = actor
            .history_log
            .snapshot_acknowledged_async(&target, deadline)
            .await
            .map_err(Error::from_reason)?;
        history_snapshot_owner(id)?;
        Ok(value.to_string())
    })
}

/// Inspect and drain the one actor-owned lifecycle queue, including pre-open events.
#[napi]
pub fn live_auxiliary_state(id: u32) -> Result<String> {
    Ok(auxiliary_snapshot(live_actor(id)?.as_ref()).to_string())
}

fn auxiliary_snapshot(actor: &LiveActor) -> serde_json::Value {
    let revision = actor.auxiliary.revision().to_string();
    serde_json::json!({
        "revision": revision,
        "capability": actor.auxiliary.capability(),
        "actor": actor.id,
        "root": actor.auxiliary.root(),
        "pages": actor.auxiliary.pages(),
        "events": actor.auxiliary.take(),
        "closed": actor.auxiliary.is_closed(),
        "opening": actor.opening.load(Ordering::Acquire),
    })
}

fn parse_auxiliary_target(target: &str) -> Result<u64> {
    let id = target
        .parse::<u64>()
        .map_err(|_| Error::from_reason("Invalid native auxiliary target"))?;
    if id.to_string() != target {
        return Err(Error::from_reason("Invalid native auxiliary target"));
    }
    Ok(id)
}

/// Adopt only an actual live producer target into an idempotent numeric alias.
#[napi]
pub fn live_auxiliary_adopt(id: u32, target: String) -> Result<u32> {
    let actor = live_actor(id)?;
    let native_target = LiveTarget::Auxiliary(parse_auxiliary_target(&target)?);
    let mut live = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?;
    if actor
        .cancellations
        .lock()
        .unwrap()
        .get(&native_target)
        .is_some_and(|cancel| *cancel.borrow())
    {
        return Err(Error::from_reason("Native auxiliary target is closing"));
    }
    if actor.auxiliary.is_closed() || actor.auxiliary.info(&target).is_none_or(|info| info.closed) {
        return Err(Error::from_reason(
            "No live native auxiliary target in this actor",
        ));
    }
    if let Some((&alias, _)) = live.iter().find(|(_, connection)| {
        connection.actor.id == actor.id && connection.target == native_target
    }) {
        return Ok(alias);
    }
    let alias = if actor.auxiliary.root().as_deref() == Some(target.as_str()) {
        actor.id
    } else {
        LIVE_NEXT.fetch_add(1, Ordering::Relaxed)
    };
    live.insert(
        alias,
        LiveConnection {
            actor,
            target: native_target,
        },
    );
    Ok(alias)
}

/// Wait without queueing behind a page that is itself waiting for transport IO.
#[napi]
pub fn live_auxiliary_wait(env: Env, id: u32, revision: Option<String>) -> Result<napi::JsObject> {
    // Capture the trusted log before returning to JS: an immediate close may
    // unregister the actor before the asynchronous waiter starts polling.
    let actor = live_actor(id)?;
    let observed = match revision {
        Some(revision) => {
            let parsed = revision
                .parse::<u64>()
                .map_err(|_| Error::from_reason("Invalid auxiliary revision"))?;
            if parsed.to_string() != revision {
                return Err(Error::from_reason("Invalid auxiliary revision"));
            }
            parsed
        }
        None => actor.auxiliary.revision(),
    };
    env.spawn_future(async move {
        let closed = actor.auxiliary.wait_for_revision(observed).await;
        Ok(
            if closed && actor.closing_calls.load(Ordering::Acquire) == 0 {
                serde_json::json!({"closed": true, "finalState": auxiliary_snapshot(&actor)})
            } else {
                serde_json::json!({"closed": closed})
            }
            .to_string(),
        )
    })
}

/// Tear down all actual targets, including auxiliaries not yet adopted by the host.
#[napi]
pub fn live_actor_close(id: u32) -> Result<Option<String>> {
    let actor = match live_actor(id) {
        Ok(actor) => actor,
        Err(error) if error.reason == "no such live actor" => {
            if let Some(log) = opening_networks()
                .lock()
                .map_err(|_| Error::from_reason("session registry poisoned"))?
                .remove(&id)
            {
                log.close();
            }
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let _closing = ActiveActorClose::new(actor.clone());
    actor.network.close();
    if !actor.started.load(Ordering::Acquire) {
        finish_actor_without_session(&actor);
        return Ok(Some(auxiliary_snapshot(&actor).to_string()));
    }
    for cancellation in actor.cancellations.lock().unwrap().values() {
        cancellation.send_replace(true);
    }
    let (reply, _) = sync_channel(1);
    let _ = actor.tx.send(LiveMessage::Shutdown(reply));
    wait_for_actor_cleanup(&actor)?;
    Ok(Some(auxiliary_snapshot(&actor).to_string()))
}

pub struct LiveNavigateTask {
    id: u32,
    url: String,
    history: String,
    options: String,
}

#[napi]
impl Task for LiveNavigateTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(
            self.id,
            LiveJob::Navigate(
                std::mem::take(&mut self.url),
                self.history.clone(),
                std::mem::take(&mut self.options),
                reply,
            ),
        )
        .map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live target dropped navigation reply"))?
            .map_err(Error::from_reason)
    }
    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}

/// Navigate the same actual target in its owning isolate, retaining WindowProxy identity.
#[napi]
pub fn live_navigate_target(
    id: u32,
    url: String,
    history: Option<String>,
    options: Option<String>,
) -> Result<AsyncTask<LiveNavigateTask>> {
    let history = history.unwrap_or_else(|| "push".into());
    if !matches!(history.as_str(), "push" | "replace" | "back" | "forward") {
        return Err(Error::from_reason("Invalid auxiliary history operation"));
    }
    Ok(AsyncTask::new(LiveNavigateTask {
        id,
        url,
        history,
        options: options.unwrap_or_else(|| "{}".into()),
    }))
}

pub struct LiveConfigureTask {
    actor: Arc<LiveActor>,
    target: Option<LiveTarget>,
    bootstrap: AuxiliaryBootstrap,
}

#[napi]
impl Task for LiveConfigureTask {
    type Output = ();
    type JsValue = ();
    fn compute(&mut self) -> Result<()> {
        if self.actor.opening.load(Ordering::Acquire) {
            return Err(Error::from_reason("live actor is opening"));
        }
        if self.actor.network.is_closed() {
            return Err(Error::from_reason("live actor is closed"));
        }
        let (reply, rx) = sync_channel(1);
        let bootstrap = std::mem::take(&mut self.bootstrap);
        let message = if let Some(target) = self.target {
            self.actor
                .cancellations
                .lock()
                .map_err(|_| Error::from_reason("actor cancellation registry poisoned"))?
                .entry(target)
                .or_insert_with(|| tokio::sync::watch::channel(false).0);
            LiveMessage::Target {
                target,
                job: LiveJob::ConfigureTarget(bootstrap, reply),
            }
        } else {
            LiveMessage::ConfigureContext(bootstrap, reply)
        };
        self.actor
            .tx
            .send(message)
            .map_err(|_| Error::from_reason("live actor worker gone"))?;
        rx.recv()
            .map_err(|_| Error::from_reason("live actor dropped bootstrap reply"))?
            .map_err(Error::from_reason)
    }
    fn resolve(&mut self, _env: Env, _: ()) -> Result<()> {
        Ok(())
    }
}

/// Replace context-only initialization for future actual auxiliary documents.
#[napi]
pub fn live_auxiliary_configure(
    id: u32,
    init_script: String,
    engine_init_script: String,
) -> Result<AsyncTask<LiveConfigureTask>> {
    Ok(AsyncTask::new(LiveConfigureTask {
        actor: live_actor(id)?,
        target: None,
        bootstrap: AuxiliaryBootstrap {
            init_script,
            engine_init_script,
        },
    }))
}

/// Retain Page-only initialization for this target's own future navigation.
#[napi]
pub fn live_target_configure(
    id: u32,
    init_script: String,
    engine_init_script: String,
) -> Result<AsyncTask<LiveConfigureTask>> {
    let live = live_registry()
        .lock()
        .map_err(|_| Error::from_reason("session registry poisoned"))?;
    let connection = live
        .get(&id)
        .ok_or_else(|| Error::from_reason("no such live session"))?;
    Ok(AsyncTask::new(LiveConfigureTask {
        actor: connection.actor.clone(),
        target: Some(connection.target),
        bootstrap: AuxiliaryBootstrap {
            init_script,
            engine_init_script,
        },
    }))
}

/// Read screenshot bytes through the actor without executing guest JavaScript.
pub struct LiveImageAssetsTask {
    id: u32,
    query: String,
}
#[napi]
impl Task for LiveImageAssetsTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (reply, rx) = sync_channel(1);
        live_send(
            self.id,
            LiveJob::ImageAssets(std::mem::take(&mut self.query), reply),
        )
        .map_err(Error::from_reason)?;
        rx.recv()
            .map_err(|_| Error::from_reason("live session dropped image asset reply"))?
            .map_err(Error::from_reason)
    }
    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}
#[napi]
pub fn live_image_assets(id: u32, query: String) -> AsyncTask<LiveImageAssetsTask> {
    AsyncTask::new(LiveImageAssetsTask { id, query })
}

#[cfg(test)]
mod intercepted_owner_tests {
    use super::stamp_intercepted_owner;

    #[test]
    fn authoritative_alias_replaces_supplied_owner_and_preserves_frame_identity() {
        let mut header = serde_json::json!({"context":{"resourceType":"fetch","frame":{"pageId":"forged","path":[0,1],"contextId":42}}});
        stamp_intercepted_owner(&mut header, "actual-child").unwrap();
        assert_eq!(header["context"]["frame"]["pageId"], "actual-child");
        assert_eq!(
            header["context"]["frame"]["path"],
            serde_json::json!([0, 1])
        );
        assert_eq!(header["context"]["frame"]["contextId"], 42);
    }

    #[test]
    fn missing_context_receives_only_verified_owner() {
        let mut header = serde_json::json!({"status":200});
        stamp_intercepted_owner(&mut header, "actual-root").unwrap();
        assert_eq!(header["context"]["frame"]["pageId"], "actual-root");
    }

    #[test]
    fn malformed_frame_metadata_is_rejected_without_panicking() {
        for mut header in [
            serde_json::json!({"context":"invalid"}),
            serde_json::json!({"context":{"frame":[]}}),
        ] {
            assert!(stamp_intercepted_owner(&mut header, "actual-root").is_err());
        }
    }
}

#[cfg(test)]
mod frame_routing_tests {
    use super::{frame_path, resolve_frame_document, FrameDocument, NativeInput};

    /// A mock frame document: the three identity accessors `resolve_frame_document`
    /// reads, so the pure path walk is tested without a live V8 session.
    #[derive(Clone)]
    struct Node {
        token: u64,
        parent: Option<u64>,
    }
    impl FrameDocument for Node {
        fn token(&self) -> u64 {
            self.token
        }
        fn parent_token(&self) -> Option<u64> {
            self.parent
        }
        fn is_main_frame(&self) -> bool {
            self.parent.is_none()
        }
    }

    // Main doc (token 1) with two children (2, 3); child 3 owns a grandchild (4). The
    // list order is the frame creation order the walk treats as sibling order.
    fn tree() -> Vec<Node> {
        vec![
            Node {
                token: 1,
                parent: None,
            },
            Node {
                token: 2,
                parent: Some(1),
            },
            Node {
                token: 3,
                parent: Some(1),
            },
            Node {
                token: 4,
                parent: Some(3),
            },
        ]
    }

    #[test]
    fn selects_direct_child_by_dom_index() {
        assert_eq!(resolve_frame_document(&tree(), &[0]).unwrap().token, 2);
        assert_eq!(resolve_frame_document(&tree(), &[1]).unwrap().token, 3);
    }

    #[test]
    fn descends_nested_path_through_each_parent() {
        assert_eq!(resolve_frame_document(&tree(), &[1, 0]).unwrap().token, 4);
    }

    #[test]
    fn empty_path_is_refused_rather_than_retargeting_main() {
        assert!(resolve_frame_document(&tree(), &[]).is_err());
    }

    #[test]
    fn missing_main_document_is_rejected() {
        let orphans = vec![Node {
            token: 2,
            parent: Some(1),
        }];
        assert!(resolve_frame_document(&orphans, &[0]).is_err());
    }

    #[test]
    fn index_past_live_children_is_rejected() {
        assert!(resolve_frame_document(&tree(), &[2]).is_err());
        // A valid first hop whose next depth overruns the grandchildren.
        assert!(resolve_frame_document(&tree(), &[1, 1]).is_err());
    }

    #[test]
    fn frame_path_parses_indices_and_refuses_empty_or_malformed() {
        assert_eq!(frame_path("[0,1]").unwrap(), vec![0, 1]);
        assert!(frame_path("[]").is_err());
        assert!(frame_path("not json").is_err());
    }

    #[test]
    fn frame_path_round_trips_into_the_native_input_variants() {
        // Guards the shim wire shape: a JSON path + command array land in the right
        // frame-addressed variant.
        let path = frame_path("[0]").unwrap();
        let commands = serde_json::from_str::<Vec<super::MouseCommand>>(
            r#"[{"kind":"move","x":1.0,"y":2.0}]"#,
        )
        .unwrap();
        match NativeInput::MouseInFrame(path.clone(), commands) {
            NativeInput::MouseInFrame(p, c) => {
                assert_eq!(p, vec![0]);
                assert_eq!(c.len(), 1);
            }
            _ => unreachable!(),
        }
        match NativeInput::ReconcileHoverInFrame(path) {
            NativeInput::ReconcileHoverInFrame(p) => assert_eq!(p, vec![0]),
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod driver_snapshot_tests {
    use super::*;

    #[test]
    fn snapshot_preserves_html_and_json_value_without_string_wrapping() {
        let output = driver_snapshot(
            "<canvas id='current'></canvas>",
            r#"{"0":"[[\"fillRect\",[0,0,1,1]]]"}"#,
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed["html"], "<canvas id='current'></canvas>");
        assert_eq!(parsed["value"]["0"], r#"[["fillRect",[0,0,1,1]]]"#);
        assert!(driver_snapshot("", "not json").is_err());
    }

    #[test]
    fn legacy_snapshot_pairs_real_dom_with_values_without_pumping_timers() {
        crate::ensure_render_init();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut session = runtime
            .block_on(PageSession::open(
                "<body><p id='owned'>before</p></body>",
                "https://snapshot.test/",
                "",
                "",
                15000,
            ))
            .unwrap();
        let _entered = runtime.enter();
        let (_, cancellation) = tokio::sync::watch::channel(false);
        let mut final_close = None;
        let mut storage_work = false;
        let mut worker = TargetWorker {
            rt: &runtime,
            session: &mut session,
            target: LiveTarget::LegacyRoot,
            primary: true,
            logical_root: true,
            cancellation,
            final_close: &mut final_close,
            storage_work: &mut storage_work,
        };
        let snapshot: Value = serde_json::from_str(&worker.read_snapshot(
            "document.getElementById('owned').textContent='captured';globalThis.snapshotTimer=false;setTimeout(()=>{snapshotTimer=true;document.getElementById('owned').textContent='timer';},0);return {text:document.getElementById('owned').textContent,timer:snapshotTimer};"
        ).unwrap()).unwrap();
        assert_eq!(
            snapshot["value"],
            serde_json::json!({"text":"captured","timer":false})
        );
        assert!(snapshot["html"].as_str().unwrap().contains(">captured</p>"));
        assert_eq!(
            worker.session.read_engine("return snapshotTimer;").unwrap(),
            "false"
        );
        let error = worker
            .read_snapshot("throw new Error('owned snapshot failure');")
            .unwrap_err();
        assert!(error.contains("owned snapshot failure"), "{error}");
        runtime.block_on(worker.session.eval("0")).unwrap();
        let after: Value = serde_json::from_str(&worker.read_snapshot(
            "return {text:document.getElementById('owned').textContent,timer:snapshotTimer};"
        ).unwrap()).unwrap();
        assert_eq!(
            after["value"],
            serde_json::json!({"text":"timer","timer":true})
        );
        assert!(after["html"].as_str().unwrap().contains(">timer</p>"));
        session.close();
    }

    #[test]
    fn rejected_snapshot_jobs_return_the_target_error() {
        let (reply, rx) = sync_channel(1);
        LiveJob::EngineReadSnapshot(String::new(), reply).reject("target closed".into());
        assert_eq!(rx.recv().unwrap(), Err("target closed".into()));
    }
}

#[cfg(test)]
mod native_input_tests {
    use super::*;

    #[test]
    fn mouse_request_admits_valid_commands_and_rejects_malformed_json() {
        assert!(matches!(
            mouse_request(r#"[{"kind":"move","x":1.5,"y":2.5,"steps":3}]"#).unwrap(),
            NativeInput::Mouse(_)
        ));
        assert!(matches!(
            mouse_request(r#"[{"kind":"wheel","delta_x":0,"delta_y":40}]"#).unwrap(),
            NativeInput::Mouse(_)
        ));
        assert!(mouse_request("not json")
            .unwrap_err()
            .contains("Invalid mouse commands"));
        assert!(live_mouse_input(1, r#"[{"kind":"up"}]"#.into()).is_ok());
        assert!(live_mouse_input(1, "oops".into()).is_err());
    }

    #[test]
    fn keyboard_request_admits_valid_commands_and_rejects_malformed_json() {
        assert!(matches!(
            keyboard_request(r#"[{"op":"down","code":"KeyA"}]"#).unwrap(),
            NativeInput::Keyboard(_)
        ));
        assert!(matches!(
            keyboard_request(r#"[{"op":"type","text":"hi"}]"#).unwrap(),
            NativeInput::Keyboard(_)
        ));
        // Decode failure names the serde problem, never the key text.
        let error = keyboard_request(r#"[{"op":"bogus"}]"#).unwrap_err();
        assert!(error.contains("Invalid keyboard commands"), "{error}");
        assert!(keyboard_request("not json")
            .unwrap_err()
            .contains("Invalid keyboard commands"));
        assert!(live_keyboard_input(1, r#"[{"op":"up","code":"KeyA"}]"#.into()).is_ok());
        assert!(live_keyboard_input(1, "oops".into()).is_err());
    }

    #[test]
    fn drag_request_wraps_the_command_and_rejects_malformed_json() {
        match drag_request(r##"{"source":"#a","target":"#b","steps":2}"##).unwrap() {
            NativeInput::Drag(step) => assert_eq!(
                step,
                serde_json::json!([{ "drag": { "source": "#a", "target": "#b", "steps": 2 } }])
            ),
            _ => panic!("expected a drag request"),
        }
        assert!(drag_request("{")
            .unwrap_err()
            .contains("Invalid drag command"));
        assert!(live_drag(1, r##"{"source":"#a"}"##.into()).is_ok());
        assert!(live_drag(1, "{".into()).is_err());
    }

    #[test]
    fn frame_addressed_bindings_accept_a_path_and_reject_bad_input() {
        // Mouse: valid path + commands build a task; a bad path or bad commands reject.
        assert!(live_mouse_input_in_frame(1, "[0]".into(), r#"[{"kind":"up"}]"#.into()).is_ok());
        assert!(live_mouse_input_in_frame(1, "[]".into(), "[]".into()).is_err());
        assert!(live_mouse_input_in_frame(1, "oops".into(), "[]".into()).is_err());
        assert!(live_mouse_input_in_frame(1, "[0]".into(), "oops".into()).is_err());
        // Drag: wraps the command and constructs the DragInFrame variant.
        assert!(live_drag_in_frame(1, "[0,1]".into(), r##"{"source":"#a"}"##.into()).is_ok());
        assert!(live_drag_in_frame(1, "[]".into(), r##"{"source":"#a"}"##.into()).is_err());
        assert!(live_drag_in_frame(1, "[0]".into(), "{".into()).is_err());
        // Reconcile: only the path is parsed.
        assert!(live_reconcile_hover_in_frame(1, "[0]".into()).is_ok());
        assert!(live_reconcile_hover_in_frame(1, "[]".into()).is_err());
    }

    #[test]
    fn native_input_task_rejects_unknown_session_then_double_dispatch() {
        let mut task = LiveNativeInputTask {
            id: u32::MAX,
            request: Some(NativeInput::ReconcileHover),
        };
        let first = task.compute().unwrap_err();
        assert!(
            first.reason.contains("no such live session"),
            "{}",
            first.reason
        );
        let second = task.compute().unwrap_err();
        assert!(
            second.reason.contains("already dispatched"),
            "{}",
            second.reason
        );
    }

    #[test]
    fn select_text_script_drives_both_the_control_and_range_selection_seams() {
        let script = select_text_script(3);
        // Trusted-index resolution, the editable `select()` branch and the Range
        // branch over node contents, all committed to the native document Selection.
        assert!(script.contains("__tsNs.tcLocatorAll()[3]"), "{script}");
        assert!(
            script.contains("globalThis.__RESULT = \"NO_MATCH\""),
            "{script}"
        );
        assert!(
            script.contains("tag === \"INPUT\" || tag === \"TEXTAREA\""),
            "{script}"
        );
        assert!(script.contains("element.select()"), "{script}");
        assert!(
            script.contains("range.selectNodeContents(element)"),
            "{script}"
        );
        assert!(script.contains("selection.removeAllRanges()"), "{script}");
        assert!(script.contains("selection.addRange(range)"), "{script}");
        assert!(script.contains("globalThis.__RESULT = \"OK\""), "{script}");
    }

    #[test]
    fn live_select_text_builds_the_engine_eval_driver() {
        // Execute the binding (covers its body), then compute its engine-eval job with
        // the same driver: an unknown session surfaces the live-registry rejection,
        // proving the selection is wired to the engine-eval path rather than silently
        // claiming a selection occurred.
        let _task = live_select_text(1, 2);
        let mut job = LiveEvalTask {
            id: u32::MAX,
            script: select_text_script(2),
            expression: false,
            interaction: false,
            navigation_baseline: None,
            tracked: false,
            collect: false,
            engine: true,
        };
        let error = job.compute().unwrap_err();
        assert!(
            error.reason.contains("no such live session"),
            "{}",
            error.reason
        );
    }

    #[test]
    fn native_input_on_a_legacy_root_rejects_every_variant_explicitly() {
        crate::ensure_render_init();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut session = runtime
            .block_on(PageSession::open(
                "<body><button id='b'>b</button></body>",
                "https://native-input.test/",
                "",
                "",
                15000,
            ))
            .unwrap();
        let _entered = runtime.enter();
        let (_sender, cancellation) = tokio::sync::watch::channel(false);
        let mut final_close = None;
        let mut storage_work = false;
        let mut worker = TargetWorker {
            rt: &runtime,
            session: &mut session,
            target: LiveTarget::LegacyRoot,
            primary: true,
            logical_root: true,
            cancellation,
            final_close: &mut final_close,
            storage_work: &mut storage_work,
        };
        for input in [
            NativeInput::Mouse(vec![]),
            NativeInput::Drag(serde_json::json!([])),
            NativeInput::ReconcileHover,
            NativeInput::Keyboard(vec![]),
        ] {
            let error = worker.native_input(input).unwrap_err();
            assert!(
                error.contains("Auxiliary contexts are unsupported"),
                "{error}"
            );
        }
        session.close();
    }
}

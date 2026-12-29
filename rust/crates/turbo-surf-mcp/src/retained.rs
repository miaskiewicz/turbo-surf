//! Bounded thread owner for a live native Page and its auxiliary Pages.
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use turbo_surf_render::{MouseCommand, PageSession, PageSessionOptions, WindowTimerMode};

const DRIVER: &str = concat!(
    "__tsNs.makeMcpInspector = ",
    include_str!("element_inspect.js"),
    ";\n",
    "__tsNs.makeMcpHints = ",
    include_str!("snapshot_hints.js"),
    ";\n",
    "__tsNs.makeSnapshotShape = ",
    include_str!("snapshot_shape.js"),
    ";\n",
    include_str!("retained_driver.js"),
    ";__tsNs.runSessionInitScripts();"
);

pub(crate) const MAX_COMMAND_MS: u64 = 30_000;
const MAX_QUEUE: usize = 32;
const MAX_IDLE: Duration = Duration::from_secs(300);
pub(crate) const MAX_HTML: usize = 16 * 1024 * 1024;
static NEXT_ACTOR: AtomicU64 = AtomicU64::new(1);

#[path = "frame_address.rs"]
pub(crate) mod frame_address;
#[path = "target_lifecycle.rs"]
mod target_lifecycle;

pub(crate) enum LiveCommand {
    ResolveFrame(frame_address::Query),
    Targets(crate::target_tools::Command),
    InitScripts(crate::init_scripts::Change),
    InitialHydration(bool),
    Timezone(Option<String>),
    TimezoneStatus,
    SetContent {
        html: String,
        wait_until: String,
    },
    CaptureAssets(crate::capture_tools::AssetRequest),
    Eval(String),
    Read(String),
    Storage(Value),
    Input(Value),
    // ===== mcp native mouse (#539) =====
    /// Typed native mouse primitives routed through `mouse_input_in_document`.
    Mouse(Vec<MouseCommand>),
    /// One native HTML5 `drag` input step (a `[{"drag":{..}}]` sequence).
    Drag(Value),
    // ===== end mcp native mouse (#539) =====
    Snapshot,
    Cookie(Value),
    CookieDelta(crate::auto_crawl::CookieDelta),
    Navigate {
        url: String,
        history: String,
    },
    List,
    Close,
    Wait(Wait),
    Resize(u32, u32),
    NetworkEvents,
    NetworkScope,
    DownloadEvents,
    NativeRead(ReadCommand),
}

pub(crate) enum ReadCommand {
    DiffCapture(Value),
    Performance(usize),
    Controls(bool),
    AnnotatedSnapshot,
    ShapeSnapshot(Value),
    LayerStack(turbo_surf_render::LayerCaptureOptions, Option<u32>),
    ResolveSnapshot(u32),
    Affordances(turbo_surf_view::ScanOptions),
    ElementHandlers(String),
    Locate(crate::locator_tools::Query),
    ResolveLocator(u32),
}

pub(crate) enum Wait {
    Function(String),
    Selector {
        selector: String,
        state: String,
    },
    Url(String),
    Load(String),
    // ===== wait_for (#567) =====
    /// Resolve once `text` is a substring of the page (or of `selector`'s text).
    Text {
        selector: Option<String>,
        text: String,
    },
    /// Resolve once `selector`'s live-layout box is unchanged for `stable_ms`.
    ElementStable {
        selector: String,
        stable_ms: u64,
    },
    // ===== end wait_for (#567) =====
}

#[derive(Clone, Default)]
pub(crate) struct Address {
    pub target: Option<String>,
    pub frame: Option<String>,
    pub document_generation: Option<u64>,
}

pub(crate) struct Open {
    pub init_scripts: Vec<turbo_surf_render::InitScript>,
    pub timezone: crate::timezone_tools::Selection,
    pub identity: Option<Arc<turbo_surf_render::RenderIdentity>>,
    pub html: String,
    pub budget_ms: u64,
    pub initial_hydration_budget_ms: Option<u64>,
    pub url: String,
    pub cookies: String,
    pub user_agent: String,
    pub client_hints: turbo_surf_core::request_context::ClientHints,
    pub headers: Vec<(String, String)>,
    pub storage: turbo_surf_render::BrowserStorage,
    pub response: turbo_surf_render::DocumentResponseMetadata,
    pub viewport: [u32; 2],
    pub initial_cursor: Option<turbo_surf_render::InitialCursorPolicy>,
}

struct Job {
    source_epoch: Option<u64>,
    address: Address,
    command: LiveCommand,
    deadline: Instant,
    reply: oneshot::Sender<Result<Value, String>>,
    canceled: Arc<AtomicBool>,
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(crate) struct LiveActor {
    pub(crate) sources: crate::output_sources::Sources,
    sender: mpsc::Sender<Job>,
    cleanup: Arc<tokio::sync::Notify>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    control: Option<crate::opening_control::Control>,
    pub selected: String,
    prefix: String,
    broker: turbo_surf_render::DialogBroker,
    network: turbo_surf_render::NetworkEventLog,
    pages: turbo_surf_render::AuxiliaryPageEventLog,
}

impl LiveActor {
    pub(crate) fn is_closed(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| control.is_closed())
    }

    pub(crate) fn dialog_control(&self) -> crate::dialog_tools::DialogControl {
        crate::dialog_tools::DialogControl::new(
            self.broker.clone(),
            self.pages.clone(),
            self.prefix.clone(),
            self.selected.clone(),
        )
    }

    #[cfg(test)]
    pub async fn open(options: Open) -> Result<(Self, Value), String> {
        Self::open_with_events(options, crate::event_hub::EventHub::default()).await
    }

    pub(crate) fn network_events(&self) -> Result<Value, String> {
        let mut batch = parse_transfer(
            self.network.drain_batch(),
            crate::MAX_ARTIFACT_TOTAL_BYTES as usize * 5,
        )?;
        let revision = batch["revision"]
            .as_str()
            .and_then(|v| v.parse().ok())
            .ok_or("Invalid native event revision")?;
        self.network.acknowledge(revision);
        let mut rows = batch["entries"].take();
        if let Some(events) = rows.as_array_mut() {
            for event in events {
                if event["event"] == "console" {
                    let ids: Vec<u32> = event["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|arg| arg["id"].as_u64().and_then(|id| u32::try_from(id).ok()))
                        .collect();
                    if !ids.is_empty() {
                        self.network.discard_handles(ids);
                        self.cleanup.notify_one();
                    }
                }
                if let Some(native) = event
                    .pointer("/context/frame/pageId")
                    .and_then(Value::as_str)
                {
                    event["target"] = format!("{}{native}", self.prefix).into();
                }
            }
        }
        Ok(rows)
    }

    #[cfg(test)]
    pub(crate) async fn open_with_events(
        options: Open,
        hub: crate::event_hub::EventHub,
    ) -> Result<(Self, Value), String> {
        Self::open_with_controls(options, hub, &crate::opening_control::Registry::default()).await
    }

    pub(crate) async fn open_with_controls(
        options: Open,
        hub: crate::event_hub::EventHub,
        controls: &crate::opening_control::Registry,
    ) -> Result<(Self, Value), String> {
        if options.html.len() > MAX_HTML {
            return Err("Retained Page HTML exceeds 16 MiB".into());
        }
        let sources = crate::output_sources::Sources::default();
        let actor_sources = sources.clone();
        let prefix = format!("page-{}-", NEXT_ACTOR.fetch_add(1, Ordering::Relaxed));
        let (sender, receiver) = mpsc::channel(MAX_QUEUE);
        let (shutdown, stop) = oneshot::channel();
        let (ready, opened) = oneshot::channel();
        let network = turbo_surf_render::NetworkEventLog::default();
        let broker = network.dialogs();
        let observer_prefix = prefix.clone();
        network.set_observer(Some(Arc::new(move |event| {
            if let Some((kind, mut target, mut body)) = crate::event_tools::project(event) {
                if let Some(native) = event
                    .pointer("/context/frame/pageId")
                    .and_then(Value::as_str)
                {
                    target = Some(format!("{observer_prefix}{native}"));
                    body["target"] = json!(target);
                }
                hub.record(&kind, target, Some(body));
            }
        })));
        let actor_network = network.clone();
        let cleanup = Arc::new(tokio::sync::Notify::new());
        let actor_cleanup = Arc::clone(&cleanup);
        let pages = turbo_surf_render::AuxiliaryPageEventLog::default();
        let actor_prefix = prefix.clone();
        let actor_pages = pages.clone();
        let (control, worker) = controls.register(None, network.clone())?;
        let admission = control.admission();
        let actor_control = control.clone();
        let thread = std::thread::Builder::new()
            .name("turbo-surf-mcp-page".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let _worker = worker;
                controlled_actor_thread(
                    options,
                    actor_prefix,
                    receiver,
                    stop,
                    ready,
                    ActorServices {
                        sources: actor_sources,
                        network: actor_network,
                        cleanup: actor_cleanup,
                        pages: actor_pages,
                        control: Some(actor_control),
                    },
                )
            })
            .map_err(|error| {
                control.spawn_failed();
                format!("Cannot start retained Page owner: {error}")
            })?;
        control.set_thread(thread)?;
        let result = opened
            .await
            .map_err(|_| "Retained Page owner failed to start".to_owned())?;
        match result {
            Ok(snapshot) => {
                let selected = snapshot["target"]
                    .as_str()
                    .ok_or("Missing native root identity")?
                    .to_owned();
                control.mark_ready()?;
                admission.disarm();
                Ok((
                    Self {
                        sources,
                        sender,
                        cleanup,
                        shutdown: Some(shutdown),
                        thread: None,
                        control: Some(control),
                        selected,
                        prefix,
                        broker,
                        network,
                        pages,
                    },
                    snapshot,
                ))
            }
            Err(error) => Err(error),
        }
    }

    pub async fn command(
        &self,
        mut address: Address,
        command: LiveCommand,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        if timeout_ms == 0 || timeout_ms > MAX_COMMAND_MS {
            return Err(format!("timeout_ms must be between 1 and {MAX_COMMAND_MS}"));
        }
        validate_command(&command)?;
        address.target.get_or_insert_with(|| self.selected.clone());
        let (reply, result) = oneshot::channel();
        let canceled = Arc::new(AtomicBool::new(false));
        let _cancel_on_drop = CancelOnDrop(Arc::clone(&canceled));
        self.sender
            .try_send(Job {
                source_epoch: self.sources.epoch(),
                address,
                command,
                deadline: Instant::now() + Duration::from_millis(timeout_ms),
                reply,
                canceled,
            })
            .map_err(|error| {
                match error {
                    mpsc::error::TrySendError::Full(_) => {
                        "Retained Page queue is full (32 commands)"
                    }
                    mpsc::error::TrySendError::Closed(_) => "Retained Page owner is closed",
                }
                .to_owned()
            })?;
        result
            .await
            .map_err(|_| "Retained Page owner closed before replying".to_owned())?
    }
}

impl Drop for LiveActor {
    fn drop(&mut self) {
        // Construction installs both resources; only Drop consumes them.
        let shutdown = self
            .shutdown
            .take()
            .expect("live owner has a shutdown sender");
        let _ = shutdown.send(());
        if let Some(control) = self.control.take() {
            control.cancel();
            let _ = control.join();
        } else if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
fn actor_thread(
    options: Open,
    prefix: String,
    receiver: mpsc::Receiver<Job>,
    stop: oneshot::Receiver<()>,
    ready: oneshot::Sender<Result<Value, String>>,
    events: (turbo_surf_render::NetworkEventLog, Arc<tokio::sync::Notify>),
    pages: turbo_surf_render::AuxiliaryPageEventLog,
) {
    controlled_actor_thread(
        options,
        prefix,
        receiver,
        stop,
        ready,
        ActorServices {
            sources: Default::default(),
            network: events.0,
            cleanup: events.1,
            pages,
            control: None,
        },
    );
}

struct ActorServices {
    sources: crate::output_sources::Sources,
    network: turbo_surf_render::NetworkEventLog,
    cleanup: Arc<tokio::sync::Notify>,
    pages: turbo_surf_render::AuxiliaryPageEventLog,
    control: Option<crate::opening_control::Control>,
}

fn controlled_actor_thread(
    options: Open,
    prefix: String,
    receiver: mpsc::Receiver<Job>,
    stop: oneshot::Receiver<()>,
    ready: oneshot::Sender<Result<Value, String>>,
    services: ActorServices,
) {
    let ActorServices {
        sources,
        network,
        cleanup,
        pages,
        control,
    } = services;
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    runtime.block_on(async move {
        let owner = tokio::select! {
            biased;
            _ = control_canceled(control.as_ref()) => Err("Retained actor opening cancelled".into()),
            owner = Owner::open_controlled(options, prefix, network, pages, control.clone()) => owner,
        };
        match owner {
            Ok(mut owner) => {
                owner.source_epoch = sources.epoch();
                owner.sources = sources;
                if control.as_ref().is_some_and(|control| control.cancel_flag().load(Ordering::Acquire)) {
                    let _ = ready.send(Err("Retained actor opening cancelled".into()));
                    owner.page.close();
                    return;
                }
                let root = owner.root;
                let initial = owner.snapshot(root);
                if ready.send(initial).is_ok() {
                    owner.run(receiver, stop, cleanup).await;
                }
                owner.page.close();
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        }
    });
}

struct Owner {
    source_epoch: Option<u64>,
    sources: crate::output_sources::Sources,
    page: PageSession,
    timezone: crate::timezone_tools::Selection,
    prefix: String,
    root: u64,
    control: Option<crate::opening_control::Control>,
}

async fn control_canceled(control: Option<&crate::opening_control::Control>) {
    let Some(control) = control else {
        return std::future::pending().await;
    };
    let mut canceled = control.cancellation();
    loop {
        if *canceled.borrow_and_update() {
            return;
        }
        if canceled.changed().await.is_err() {
            return;
        }
    }
}

impl Owner {
    #[cfg(test)]
    async fn open(
        options: Open,
        prefix: String,
        network: turbo_surf_render::NetworkEventLog,
        pages: turbo_surf_render::AuxiliaryPageEventLog,
    ) -> Result<Self, String> {
        Self::open_controlled(options, prefix, network, pages, None).await
    }

    async fn open_controlled(
        options: Open,
        prefix: String,
        network: turbo_surf_render::NetworkEventLog,
        pages: turbo_surf_render::AuxiliaryPageEventLog,
        control: Option<crate::opening_control::Control>,
    ) -> Result<Self, String> {
        let driver = crate::annotated_screenshot::driver(DRIVER);
        let services = turbo_surf_render::AuxiliaryHostServices {
            initial_cancel: control.as_ref().map(|control| control.cancel_flag()),
            events: pages,
            bootstrap: turbo_surf_render::AuxiliaryBootstrap {
                engine_init_script: driver.clone(),
                ..Default::default()
            },
            root_bootstrap: turbo_surf_render::AuxiliaryBootstrap {
                engine_init_script: driver.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut page = PageSession::open_with_document_response_and_auxiliary_services(
            &options.html,
            &options.url,
            &options.cookies,
            &options.user_agent,
            options.budget_ms,
            "",
            options.client_hints,
            &options.headers,
            options.storage,
            options.response,
            None,
            PageSessionOptions {
                init_scripts: options.init_scripts,
                timezone: options.timezone.get(),
                identity: options.identity,
                window_timer_mode: WindowTimerMode::RealTime,
                initial_hydration_goal: turbo_surf_render::InitialHydrationGoal::Load,
                initial_hydration_budget_ms: Some(
                    options
                        .initial_hydration_budget_ms
                        .unwrap_or(options.budget_ms),
                ),
                viewport: Some(options.viewport),
                initial_cursor: options.initial_cursor,
                ..Default::default()
            },
            &driver,
            Some(network),
            services,
        )
        .await?;
        let root = page.auxiliary_root_id()?;
        Ok(Self {
            source_epoch: None,
            sources: Default::default(),
            page,
            timezone: options.timezone,
            prefix,
            root,
            control,
        })
    }

    fn id(&self, target: u64) -> String {
        format!("{}{target}", self.prefix)
    }

    fn document(&mut self, address: &Address) -> Result<turbo_surf_render::DocumentHandle, String> {
        let target = address
            .target
            .as_deref()
            .and_then(|id| id.strip_prefix(&self.prefix))
            .and_then(|id| id.parse::<u64>().ok())
            .ok_or("Unknown retained Page ID")?;
        let documents = self.page.documents(target)?;
        let document = documents
            .into_iter()
            .find(|document| match &address.frame {
                Some(frame) => frame == &self.frame_id(document.token()),
                None => document.is_main_frame(),
            })
            .ok_or("Unknown or detached frame ID")?;
        if address
            .document_generation
            .is_some_and(|generation| generation != document.generation())
        {
            return Err("Stale document_generation; inspect the current Page again".into());
        }
        Ok(document)
    }

    fn frame_id(&self, token: u64) -> String {
        format!("frame-{}{token}", self.prefix)
    }

    fn targets(&mut self) -> Result<Value, String> {
        let mut targets = Vec::new();
        for page in self.page.auxiliary_event_log().pages() {
            let native = page
                .target
                .parse::<u64>()
                .map_err(|_| "Invalid native Page identity")?;
            let documents = if page.closed {
                Vec::new()
            } else {
                self.page.documents(native)?
            };
            let frames = documents
                .iter()
                .map(|document| {
                    // `parent` (frame id of the owner, null for the main frame) turns the
                    // flat id list into a cross-origin-capable frame tree; url/origin/box
                    // carry each frame's own metadata while its DOM stays unreadable.
                    json!({"id":self.frame_id(document.token()),
                "parent":document.parent_token().map(|token|self.frame_id(token)),
                "main":document.is_main_frame(),"document_generation":document.generation(),
                "url":document.url(),"origin":document.origin(),
                "box":document.host_box().map(|box_|json!({"x":box_[0],"y":box_[1],"width":box_[2],"height":box_[3]}))})
                })
                .collect::<Vec<_>>();
            targets.push(json!({"id":self.id(native),"url":page.url,"closed":page.closed,
                "opener":page.opener_page.and_then(|id|id.parse().ok()).map(|id|self.id(id)),
                "frames":frames,"document_generation":documents.first().map(|document|document.generation())}));
        }
        Ok(json!({"targets":targets}))
    }

    fn snapshot(&mut self, target: u64) -> Result<Value, String> {
        let document = self.document(&Address {
            target: Some(self.id(target)),
            ..Default::default()
        })?;
        self.document_snapshot(&document)
    }

    fn document_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
    ) -> Result<Value, String> {
        let canvases = self
            .page
            .read_in_document(document, "return __tsNs.screenshotCanvasFrames();")?;
        self.document_snapshot_with_canvases(document, &canvases)
    }

    fn document_snapshot_with_canvases(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        canvases: &str,
    ) -> Result<Value, String> {
        self.sources.note(self.source_epoch, document.origin());
        let html = self.page.serialize_in_document(document)?;
        if html.len() > MAX_HTML {
            return Err("Retained Page snapshot exceeds 16 MiB".into());
        }
        let target = document.page_id();
        let controls = parse(
            self.page
                .read_in_document(document, "return __tsNs.mcp.paintControls();")?,
        )?;
        let url = parse(
            self.page
                .read_in_document(document, "return __tsNs.mcp.url();")?,
        )?;
        Ok(
            json!({"target":self.id(target),"frame":self.frame_id(document.token()),"main":document.is_main_frame(),
            "document_generation":document.generation(),"request_context_id":document.request_context_id(),"url":url,"html":html,
            "_canvas_frames":canvases,"_paint_controls":controls,"cookies":self.page.cookies(),"network":self.page.network_event_log().target_network_state(&target.to_string()),"targets":self.targets()?["targets"]}),
        )
    }

    async fn run(
        &mut self,
        mut receiver: mpsc::Receiver<Job>,
        mut stop: oneshot::Receiver<()>,
        cleanup: Arc<tokio::sync::Notify>,
    ) {
        let control = self.control.clone();
        loop {
            let job = tokio::select! {
                biased;
                _ = control_canceled(control.as_ref()) => break,
                _ = &mut stop => break,
                _ = cleanup.notified() => {
                    self.page.flush_network_disposals();
                    continue;
                }
                job = tokio::time::timeout(MAX_IDLE, receiver.recv()) => match job {
                    Ok(Some(job)) => job,
                    _ => break,
                }
            };
            if job.reply.is_closed() {
                continue;
            }
            self.run_job(job).await;
        }
    }

    async fn run_job(&mut self, job: Job) {
        self.source_epoch = job.source_epoch;
        let control = self.control.clone();
        let _lease = match control
            .as_ref()
            .map(|control| control.job(job.canceled.clone()))
            .transpose()
        {
            Ok(lease) => lease,
            Err(error) => {
                let _ = job.reply.send(Err(error));
                return;
            }
        };
        self.page.flush_network_disposals();
        self.page.set_command_cancel_flag(Arc::clone(&job.canceled));
        let storage_command = matches!(&job.command, LiveCommand::Storage(_));
        let input_document = if storage_command || holds_device_input(&job.command) {
            match self.document(&job.address) {
                Ok(document) => Some(document),
                Err(error) => {
                    let _ = job.reply.send(Err(error));
                    return;
                }
            }
        } else {
            None
        };
        let mut reply = job.reply;
        let result = tokio::select! {
            biased;
            _ = reply.closed() => None,
            _ = control_canceled(control.as_ref()) => None,
            result = self.execute(job.address, job.command, job.deadline) => Some(result),
        };
        match result {
            Some(result) => {
                let _ = reply.send(result);
            }
            None => {
                if let Some(document) = input_document {
                    // The execution future is gone before native held-input cleanup.
                    // If cleanup fails, retire only this Page instead of reusing unsafe input state.
                    let cleanup = if storage_command {
                        self.page.cancel_storage_in_document(&document)
                    } else {
                        self.page.cancel_document_input(&document).map(|_| ())
                    };
                    let _ =
                        cleanup.or_else(|_| self.page.close_target(document.page_id()).map(|_| ()));
                }
            }
        }
    }

    async fn execute(
        &mut self,
        address: Address,
        command: LiveCommand,
        deadline: Instant,
    ) -> Result<Value, String> {
        if Instant::now() >= deadline {
            return Err("Retained command timed out in queue".into());
        }
        if let LiveCommand::Timezone(zone) = command {
            return self.apply_timezone(zone);
        }
        if matches!(command, LiveCommand::TimezoneStatus) {
            return serde_json::to_value(self.page.timezone_status()?)
                .map_err(|error| error.to_string());
        }
        if let LiveCommand::InitScripts(change) = command {
            return self.apply_init_scripts(change);
        }
        if matches!(command, LiveCommand::List) {
            return self.observe_targets(deadline).await;
        }
        if let LiveCommand::Targets(command) = command {
            let result = self.target_command(address, command, deadline).await;
            return completed_in_time(result, deadline);
        }
        if let LiveCommand::ResolveFrame(query) = command {
            return completed_in_time(self.resolve_frame(address, query, deadline), deadline);
        }
        let document = self.document(&address)?;
        self.page.set_command_budget_ms(
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .max(1) as u64,
        )?;
        let follow = address.frame.is_none() && address.document_generation.is_none();
        self.dispatch(document, command, deadline, follow).await
    }

    fn apply_timezone(&mut self, zone: Option<String>) -> Result<Value, String> {
        let status = self.page.set_timezone(zone.as_deref())?;
        // Native commit and owned config stay in sync even if the reply is dropped.
        self.timezone.set(zone);
        serde_json::to_value(status).map_err(|error| error.to_string())
    }

    fn apply_init_scripts(&mut self, change: crate::init_scripts::Change) -> Result<Value, String> {
        change.commit_with(|scripts| self.page.configure_session_init_scripts(scripts.to_vec()))?;
        Ok(json!({"configured":true}))
    }

    async fn observe_targets(&mut self, deadline: Instant) -> Result<Value, String> {
        let pages = self.page.auxiliary_event_log().pages();
        for page in pages.into_iter().filter(|page| !page.closed) {
            if Instant::now() >= deadline {
                return Err("Target observation timed out".into());
            }
            self.page.set_command_budget_ms(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .max(1) as u64,
            )?;
            let target = page
                .target
                .parse::<u64>()
                .map_err(|_| "Invalid native Page identity")?;
            let document = self
                .page
                .documents(target)?
                .into_iter()
                .next()
                .ok_or("Native Page has no document")?;
            self.page.poll_document_work(&document).await?;
        }
        self.targets()
    }

    async fn dispatch(
        &mut self,
        document: turbo_surf_render::DocumentHandle,
        command: LiveCommand,
        deadline: Instant,
        follow: bool,
    ) -> Result<Value, String> {
        self.sources.note(self.source_epoch, document.origin());
        let target = document.page_id();
        validate_page_scope(&document, &command)?;
        match command {
            LiveCommand::Cookie(args) => self.set_cookie(&args),
            LiveCommand::CookieDelta(delta) => {
                let cookies = crate::auto_crawl::merge_cookie_delta(&self.page.cookies(), &delta)?;
                self.page.set_cookies(&cookies);
                Ok(json!({"cookies":cookies}))
            }
            LiveCommand::SetContent { html, wait_until } => {
                self.page
                    .set_target_content(
                        target,
                        &html,
                        &wait_until,
                        Some(
                            deadline
                                .saturating_duration_since(Instant::now())
                                .as_millis()
                                .max(1) as u64,
                        ),
                    )
                    .await?;
                self.snapshot(target)
            }
            LiveCommand::CaptureAssets(request) => {
                self.capture_assets(document, request, follow, deadline)
                    .await
            }

            LiveCommand::InitScripts(change) => self.apply_init_scripts(change),
            LiveCommand::Timezone(zone) => self.apply_timezone(zone),
            LiveCommand::TimezoneStatus => serde_json::to_value(self.page.timezone_status()?)
                .map_err(|error| error.to_string()),
            LiveCommand::InitialHydration(resume) => {
                self.initial_hydration(&document, resume).await
            }
            LiveCommand::Eval(expression) => {
                parse(self.page.eval_in_document(&document, &expression).await?)
            }
            LiveCommand::Read(source) => {
                self.read_document(document, source, follow, deadline).await
            }
            LiveCommand::Storage(command) => {
                let result = self
                    .page
                    .storage_in_document(&document, &command.to_string())
                    .await;
                completed_in_time(result.and_then(parse), deadline)
            }
            LiveCommand::Input(steps) => {
                self.page.input_in_document(&document, &steps).await?;
                self.snapshot(target)
            }
            // ===== mcp native mouse (#539) =====
            LiveCommand::Mouse(commands) => {
                self.page
                    .mouse_input_in_document(&document, &commands)
                    .await?;
                self.snapshot(target)
            }
            LiveCommand::Drag(steps) => {
                self.page.input_in_document(&document, &steps).await?;
                self.snapshot(target)
            }
            // ===== end mcp native mouse (#539) =====
            LiveCommand::Snapshot => {
                let document = self.progress(document, follow, deadline).await?;
                self.sources.note(self.source_epoch, document.origin());
                self.document_snapshot(&document)
            }
            LiveCommand::Navigate { url, history } => {
                self.navigate_document(&document, url, history, deadline)
                    .await
            }
            LiveCommand::Close => {
                self.page.close_target(target)?;
                Ok(json!({"closed":self.id(target)}))
            }
            LiveCommand::Wait(wait) => self.wait(document, wait, deadline, follow).await,
            LiveCommand::Resize(width, height) => {
                self.page.resize_target(target, width, height).await?;
                Ok(json!({"width":width,"height":height}))
            }
            LiveCommand::DownloadEvents => {
                let source = "__tsNs.downloadByteLimit=33554432; __tsNs.downloadByteBudget=134217728; return __tsNs.takeDownloads();";
                parse_transfer(
                    self.page.read_in_document(&document, source)?,
                    crate::MAX_ARTIFACT_TOTAL_BYTES as usize * 5,
                )
            }
            LiveCommand::NetworkScope => Ok(
                json!({"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation(),"request_context_id":document.request_context_id(),"network":self.page.network_event_log().target_network_state(&document.page_id().to_string())}),
            ),
            LiveCommand::NetworkEvents => self.network_events(),
            LiveCommand::List => self.targets(),
            LiveCommand::Targets(command) => {
                self.target_command(Address::default(), command, deadline)
                    .await
            }
            LiveCommand::ResolveFrame(query) => {
                self.resolve_frame(Address::default(), query, deadline)
            }
            LiveCommand::NativeRead(command) => {
                self.native_read(document, command, deadline, follow).await
            }
        }
    }

    async fn capture_assets(
        &mut self,
        document: turbo_surf_render::DocumentHandle,
        request: crate::capture_tools::AssetRequest,
        follow: bool,
        deadline: Instant,
    ) -> Result<Value, String> {
        let document = self.progress(document, follow, deadline).await?;
        self.sources.note(self.source_epoch, document.origin());
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Asset capture timed out")?;
        self.page
            .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
        let result = crate::capture_tools::capture(&mut self.page, &document, request);
        // Rust PNG/base64/JSON encoding does not yield to an async timeout.
        if Instant::now() >= deadline {
            return Err("Asset capture timed out".into());
        }
        result
    }

    async fn initial_hydration(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        resume: bool,
    ) -> Result<Value, String> {
        if document.page_id() != self.root || !document.is_main_frame() {
            return Err("Initial hydration requires the actor root main frame".into());
        }
        if resume {
            let outcome = self.page.continue_initial_hydration().await?;
            Ok(json!({"outcome":outcome.as_str()}))
        } else {
            Ok(crate::wait_tools::initial_status(&self.page))
        }
    }

    /// `LiveCommand::Read`: progress deferred work, then project the native read.
    async fn read_document(
        &mut self,
        document: turbo_surf_render::DocumentHandle,
        source: String,
        follow: bool,
        deadline: Instant,
    ) -> Result<Value, String> {
        let document = self.progress(document, follow, deadline).await?;
        self.sources.note(self.source_epoch, document.origin());
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Native read timed out")?;
        self.page
            .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
        let result = parse(self.page.read_in_document(&document, &source)?)?;
        if Instant::now() >= deadline {
            return Err("Native read timed out".into());
        }
        Ok(result)
    }

    fn performance_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        max_resources: usize,
    ) -> Result<Value, String> {
        let mut snapshot = self.page.performance_in_document(document, max_resources)?;
        let fields = snapshot
            .as_object_mut()
            .ok_or("Invalid native performance snapshot")?;
        fields.insert(
            "scope".into(),
            json!({"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()}),
        );
        Ok(snapshot)
    }

    fn controls_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        forms_only: bool,
    ) -> Result<Value, String> {
        parse(self.page.collect_mcp_controls(document, forms_only)?)
    }

    fn shape_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        options: Value,
    ) -> Result<Value, String> {
        if options
            .get("inline_frames")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
            return self.frame_shape_snapshot(document, &options);
        }
        let shape = parse(self.page.collect_mcp_shape(document, &options)?)?;
        Ok(
            json!({"scope":{"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()},"shape":shape}),
        )
    }

    fn frame_shape_scope(&self, document: &turbo_surf_render::DocumentHandle) -> Value {
        json!({"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()})
    }

    fn frame_shape_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        options: &Value,
    ) -> Result<Value, String> {
        let capture = self.page.collect_mcp_frame_shapes(document, options)?;
        let scopes: std::collections::BTreeMap<_, _> = capture
            .documents
            .iter()
            .map(|row| (row.document.token(), self.frame_shape_scope(&row.document)))
            .collect();
        let documents: Vec<_> = capture.documents.into_iter().map(|row| {
            let parent_scope = row.document.parent_token().and_then(|token| scopes.get(&token));
            let embedding = parent_scope.and(row.embedding_source);
            json!({"scope":self.frame_shape_scope(&row.document),"parent_scope":parent_scope,"embedding_node":embedding,"shape":row.shape})
        }).collect();
        Ok(
            json!({"scope":self.frame_shape_scope(document),"documents":documents,"source_truncated":capture.source_truncated}),
        )
    }

    fn layer_stack(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        options: &turbo_surf_render::LayerCaptureOptions,
        target_handle: Option<u32>,
    ) -> Result<Value, String> {
        let mut capture =
            self.page
                .capture_layer_stack_for_handle(document, options, target_handle)?;
        crate::layer_stack_tools::decorate_scope(
            &mut capture,
            &self.id(document.page_id()),
            &self.prefix,
        )?;
        Ok(capture)
    }

    fn snapshot_control_state(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        id: u32,
    ) -> Result<Value, String> {
        if !self.page.locator_node_is_connected(document, id)? {
            return Err("stale snapshot reference: control was removed".into());
        }
        let control = parse(self.page.read_in_document(
            document,
            &format!("return __tsNs.mcp.controlByHandle({id});"),
        )?)?;
        Ok(
            json!({"scope":{"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()},"control":control}),
        )
    }

    fn annotated_snapshot(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
    ) -> Result<Value, String> {
        let mut scene = json!({});
        crate::annotated_screenshot::capture_scene(&mut self.page, document, &mut scene)?;
        let frames = scene["_canvas_frames"]
            .as_str()
            .ok_or("Missing exact canvas frames")?;
        let mut snapshot = self.document_snapshot_with_canvases(document, frames)?;
        snapshot["_annotations"] = scene["_annotations"].take();
        Ok(snapshot)
    }

    fn diff_capture(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        args: &Value,
    ) -> Result<Value, String> {
        if !document.is_main_frame() {
            return Err("Screenshot diff currently requires a main document".into());
        }
        if args.to_string().len() > 65536 {
            return Err("Diff capture arguments exceed 64 KiB".into());
        }
        let mut snapshot = self.document_snapshot(document)?;
        if let Some(selector) = args.get("selector") {
            let selector = selector
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= 8192)
                .ok_or("Diff selector must contain 1 to 8192 bytes")?;
            let source = format!("return __tsNs.mcp.diffBox({});", json!(selector));
            snapshot["_diff_box"] = parse(self.page.read_in_document(document, &source)?)?;
        }
        let png = crate::visual_diff::capture_native(&mut self.page, document, &snapshot, args)?;
        snapshot["_diff_png"] =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png).into();
        Ok(snapshot)
    }

    async fn native_read(
        &mut self,
        document: turbo_surf_render::DocumentHandle,
        command: ReadCommand,
        deadline: Instant,
        follow: bool,
    ) -> Result<Value, String> {
        let document = self.progress(document, follow, deadline).await?;
        self.sources.note(self.source_epoch, document.origin());
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Native read timed out")?;
        self.page
            .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
        let result = match command {
            ReadCommand::DiffCapture(args) => self.diff_capture(&document, &args),
            ReadCommand::Performance(max_resources) => {
                self.performance_snapshot(&document, max_resources)
            }
            ReadCommand::Controls(forms_only) => self.controls_snapshot(&document, forms_only),
            ReadCommand::AnnotatedSnapshot => self.annotated_snapshot(&document),
            ReadCommand::ShapeSnapshot(options) => self.shape_snapshot(&document, options),
            ReadCommand::LayerStack(options, target_handle) => {
                self.layer_stack(&document, &options, target_handle)
            }
            ReadCommand::ResolveSnapshot(id) => self.snapshot_control_state(&document, id),
            ReadCommand::Affordances(options) => {
                let base = self.document_url(&document)?;
                self.page
                    .scan_affordances_in_document(&document, &base, options)
            }
            ReadCommand::ElementHandlers(selector) => {
                self.page.element_handlers_in_document(&document, &selector)
            }
            ReadCommand::Locate(query) => {
                let url = self.document_url(&document)?;
                let scope = crate::snapshot_views::Scope {
                    target: self.id(document.page_id()),
                    frame: Some(self.frame_id(document.token())),
                    document_generation: document.generation(),
                };
                let rows = crate::locator_tools::native_query(
                    &mut self.page,
                    &document,
                    &query,
                    deadline,
                    scope.clone(),
                    &url,
                )?;
                // The native helper admits the deadline before its atomic lease commit.
                return Ok(json!({"scope":scope,"url":url,"rows":rows}));
            }
            ReadCommand::ResolveLocator(id) => {
                if !self.page.locator_node_is_connected(&document, id)? {
                    return Err("stale locator reference: node removed".into());
                }
                Ok(
                    json!({"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()}),
                )
            }
        }?;
        if Instant::now() >= deadline {
            return Err("Native read timed out".into());
        }
        Ok(result)
    }

    // ===== scan_affordances (#560) =====
    // The live document's own URL, used as the base for affordance link
    // resolution (the same host-only engine read `document_snapshot` uses).
    fn document_url(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
    ) -> Result<String, String> {
        let url = parse(
            self.page
                .read_in_document(document, "return __tsNs.mcp.url();")?,
        )?;
        Ok(url.as_str().unwrap_or_default().to_owned())
    }
    // ===== end scan_affordances (#560) =====

    fn network_events(&mut self) -> Result<Value, String> {
        let mut events = parse_transfer(
            self.page.drain_network_log(),
            crate::MAX_ARTIFACT_TOTAL_BYTES as usize * 5,
        )?;
        // drain_snapshot serializes a native Vec<Value>, including its [] fallback.
        let rows = events
            .as_array_mut()
            .expect("native network log is an array");
        for event in rows {
            if let Some(native) = event
                .pointer("/context/frame/pageId")
                .and_then(Value::as_str)
                .and_then(|id| id.parse().ok())
            {
                event["target"] = self.id(native).into();
            }
        }
        Ok(events)
    }

    fn set_cookie(&mut self, args: &Value) -> Result<Value, String> {
        let mut jar = crate::CookieJar::from_storage_state(&self.page.cookies());
        crate::set_jar_cookie(&mut jar, args)?;
        let cookies = jar.storage_state();
        if cookies.len() > MAX_HTML {
            return Err("Retained cookie state exceeds 16 MiB".into());
        }
        self.page.set_cookies(&cookies);
        Ok(json!({"cookies":cookies}))
    }

    async fn navigate_document(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        url: String,
        history: String,
        deadline: Instant,
    ) -> Result<Value, String> {
        let target = document.page_id();
        if !document.is_main_frame() {
            return self
                .navigate_frame(document, &url, &history, deadline)
                .await;
        }
        let url = if history == "reload" {
            self.page
                .auxiliary_event_log()
                .info(&target.to_string())
                .ok_or("Native target is unavailable")?
                .url
        } else {
            url
        };
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1);
        self.page
            .navigate_target_with_options(
                target,
                &url,
                if history == "reload" {
                    "replace"
                } else {
                    &history
                },
                &json!({"timeoutMs":timeout,"waitUntil":"load","reload":history=="reload"})
                    .to_string(),
            )
            .await?;
        self.snapshot(target)
    }

    async fn navigate_frame(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        url: &str,
        history: &str,
        deadline: Instant,
    ) -> Result<Value, String> {
        let navigation = match history {
            "push" => self.page.begin_document_navigation(document, url)?,
            "reload" => self.page.begin_document_reload(document)?,
            "back" => self.page.begin_document_history(document, -1)?,
            "forward" => self.page.begin_document_history(document, 1)?,
            _ => return Err("Invalid native frame navigation history mode".into()),
        };
        loop {
            let root = self.document(&Address {
                target: Some(self.id(document.page_id())),
                ..Default::default()
            })?;
            self.progress(root, false, deadline).await?;
            if let Some(current) = self.page.document_navigation_result(&navigation)? {
                return self
                    .wait(current, Wait::Load("load".into()), deadline, false)
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    async fn wait(
        &mut self,
        mut document: turbo_surf_render::DocumentHandle,
        wait: Wait,
        deadline: Instant,
        follow: bool,
    ) -> Result<Value, String> {
        let mut idle_since = IdleState::default();
        loop {
            if Instant::now() >= deadline {
                return Err("Retained wait timed out".into());
            }
            self.page.set_command_budget_ms(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .max(1) as u64,
            )?;
            document = self.progress(document, follow, deadline).await?;
            self.sources.note(self.source_epoch, document.origin());
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("Retained wait timed out")?;
            self.page
                .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
            let matched = self.matches_wait(&document, &wait, &mut idle_since).await?;
            if Instant::now() >= deadline {
                return Err("Retained wait timed out".into());
            }
            if matched {
                let snapshot = self.document_snapshot(&document)?;
                if Instant::now() >= deadline {
                    return Err("Retained wait timed out".into());
                }
                return Ok(snapshot);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn progress(
        &mut self,
        mut document: turbo_surf_render::DocumentHandle,
        follow: bool,
        deadline: Instant,
    ) -> Result<turbo_surf_render::DocumentHandle, String> {
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("Retained document initialization timed out")?;
            self.page
                .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
            self.page.poll_document_work(&document).await?;
            if follow {
                document = self.document(&Address {
                    target: Some(self.id(document.page_id())),
                    ..Default::default()
                })?;
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("Retained document initialization timed out")?;
            self.page
                .set_command_budget_ms(remaining.as_millis().max(1) as u64)?;
            let ready = parse(
                self.page
                    .read_in_document(&document, "return typeof __tsNs.mcp === 'object';")?,
            )?;
            if Instant::now() >= deadline {
                return Err("Retained document initialization timed out".into());
            }
            if ready == true {
                return Ok(document);
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    async fn matches_wait(
        &mut self,
        document: &turbo_surf_render::DocumentHandle,
        wait: &Wait,
        idle_since: &mut IdleState,
    ) -> Result<bool, String> {
        let target = document.page_id();
        let expression = match wait {
            Wait::Function(source) => {
                let expression = crate::wait_tools::predicate(source);
                let value = self.page.eval_in_document(document, &expression).await?;
                return parse(value)?
                    .as_bool()
                    .ok_or("Native predicate wait did not return a boolean".into());
            }
            Wait::Selector { selector, state } => format!(
                "return __tsNs.mcp.selectorState({},{});",
                json!(selector),
                json!(state)
            ),
            Wait::Url(url) => format!("return __tsNs.mcp.url() === {};", json!(url)),
            Wait::Load(state) if state == "networkidle" => {
                return network_idle(
                    &self
                        .page
                        .network_event_log()
                        .target_network_state(&target.to_string()),
                    idle_since,
                )
            }
            Wait::Load(state) => format!("return __tsNs.mcp.loadState({});", json!(state)),
            // ===== wait_for (#567) =====
            Wait::Text { selector, text } => text_predicate(selector.as_deref(), text),
            Wait::ElementStable {
                selector,
                stable_ms,
            } => {
                let geometry = self
                    .page
                    .read_in_document(document, &element_box(selector))?;
                return geometry_settled(&geometry, *stable_ms, idle_since);
            } // ===== end wait_for (#567) =====
        };
        parse(self.page.read_in_document(document, &expression)?)?
            .as_bool()
            .ok_or("Native wait did not return a boolean".into())
    }
}

#[derive(Default)]
struct IdleState {
    since: Option<Instant>,
    revision: Option<String>,
}

fn network_idle(state: &Value, idle: &mut IdleState) -> Result<bool, String> {
    if let Some(error) = state["error"].as_str() {
        return Err(error.into());
    }
    let requests = state["pendingRequests"]
        .as_u64()
        .ok_or("Native pending request count is missing")?;
    let navigating = state["pendingNavigation"]
        .as_bool()
        .ok_or("Native navigation activity is missing")?;
    let revision = state["revision"]
        .as_str()
        .ok_or("Native activity revision is missing")?;
    if idle.revision.as_deref() != Some(revision) {
        idle.since = None;
        idle.revision = Some(revision.into());
    }
    if requests > 0 || navigating {
        idle.since = None;
        return Ok(false);
    }
    Ok(idle.since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(500))
}

// ===== wait_for (#567) =====
/// A read expression that is true once `text` appears in the live document.
fn text_predicate(selector: Option<&str>, text: &str) -> String {
    match selector {
        Some(selector) => format!(
            "return (()=>{{const el=document.querySelector({});return !!el&&(el.textContent||\"\").includes({});}})();",
            json!(selector),
            json!(text)
        ),
        None => format!(
            "return ((document.body&&document.body.textContent)||\"\").includes({});",
            json!(text)
        ),
    }
}

/// A read expression returning `selector`'s live-layout box, or null when absent.
fn element_box(selector: &str) -> String {
    format!(
        "return (()=>{{const el=document.querySelector({});if(!el)return null;const r=el.getBoundingClientRect();return [r.x,r.y,r.width,r.height];}})();",
        json!(selector)
    )
}

/// True once the serialized box has been unchanged for at least `stable_ms`.
/// Reuses the idle tracker: `revision` holds the last box, `since` when it was first seen.
fn geometry_settled(current: &str, stable_ms: u64, state: &mut IdleState) -> Result<bool, String> {
    if current == "null" {
        state.since = None;
        state.revision = None;
        return Ok(false);
    }
    if state.revision.as_deref() != Some(current) {
        state.since = None;
        state.revision = Some(current.into());
    }
    Ok(state.since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(stable_ms))
}
// ===== end wait_for (#567) =====

fn parse(value: String) -> Result<Value, String> {
    if value.len() > MAX_HTML {
        return Err("Retained result exceeds 16 MiB".into());
    }
    serde_json::from_str(&value).map_err(|error| format!("Native result is not JSON: {error}"))
}

fn completed_in_time(result: Result<Value, String>, deadline: Instant) -> Result<Value, String> {
    let value = result?;
    if Instant::now() >= deadline {
        return Err("Retained command completed after its deadline".into());
    }
    Ok(value)
}

fn validate_page_scope(
    document: &turbo_surf_render::DocumentHandle,
    command: &LiveCommand,
) -> Result<(), String> {
    if matches!(
        command,
        LiveCommand::Close
            | LiveCommand::Resize(_, _)
            | LiveCommand::SetContent { .. }
            | LiveCommand::CaptureAssets(_)
    ) && !document.is_main_frame()
    {
        return Err("This Page-level operation cannot address a child frame".into());
    }
    Ok(())
}

// ===== mcp native mouse (#539) =====
/// A command that leaves held native device state (pressed buttons, capture, an
/// open drag) must get the same lost-reply cleanup as the legacy input step.
fn holds_device_input(command: &LiveCommand) -> bool {
    matches!(
        command,
        LiveCommand::Input(_) | LiveCommand::Mouse(_) | LiveCommand::Drag(_)
    )
}
// ===== end mcp native mouse (#539) =====

fn validate_command(command: &LiveCommand) -> Result<(), String> {
    match command {
        LiveCommand::Eval(source)
        | LiveCommand::Read(source)
        | LiveCommand::Wait(Wait::Function(source))
            if source.len() > 1024 * 1024 =>
        {
            Err("Retained script exceeds 1 MiB".into())
        }
        // ===== mcp native mouse (#539) =====
        LiveCommand::Mouse(commands) if commands.len() > 256 => {
            Err("Retained mouse batch exceeds 256 actions".into())
        }
        // ===== end mcp native mouse (#539) =====
        LiveCommand::CookieDelta(delta) => {
            if delta.before.len() > MAX_HTML || delta.after.len() > MAX_HTML {
                return Err("Retained cookie delta exceeds 16 MiB per snapshot".into());
            }
            Ok(())
        }
        LiveCommand::Cookie(args) => {
            if args.to_string().len() > MAX_HTML {
                return Err("Retained cookie state exceeds 16 MiB".into());
            }
            Ok(())
        }
        LiveCommand::Input(steps) => {
            let steps = steps.as_array().ok_or("Input steps must be an array")?;
            if steps.len() > 256 {
                return Err("Retained input exceeds 256 steps".into());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_native_success_never_becomes_a_successful_command_reply() {
        let value = json!({"target":"page-owned","frame":"frame-owned"});
        assert_eq!(
            completed_in_time(Ok(value.clone()), Instant::now() + Duration::from_secs(1)).unwrap(),
            value
        );
        assert!(completed_in_time(Ok(value), Instant::now())
            .unwrap_err()
            .contains("deadline"));
        assert_eq!(
            completed_in_time(Err("native unavailable".into()), Instant::now()).unwrap_err(),
            "native unavailable"
        );
    }

    #[test]
    fn command_limits_reject_oversized_work_before_enqueue() {
        assert!(validate_command(&LiveCommand::Cookie(
            json!({"value":"x".repeat(MAX_HTML + 1)})
        ))
        .is_err());
        assert!(validate_command(&LiveCommand::Cookie(json!({}))).is_ok());
        let source = "x".repeat(1024 * 1024 + 1);
        assert_eq!(
            validate_command(&LiveCommand::Eval(source.clone())).unwrap_err(),
            "Retained script exceeds 1 MiB"
        );
        assert!(validate_command(&LiveCommand::Read(source)).is_err());
        assert!(validate_command(&LiveCommand::Input(json!({}))).is_err());
        assert!(
            validate_command(&LiveCommand::Input(json!(vec![json!({"press":"a"}); 257]))).is_err()
        );
        assert!(validate_command(&LiveCommand::Input(json!([]))).is_ok());
        assert!(validate_command(&LiveCommand::Eval("x".repeat(1024 * 1024))).is_ok());
        assert_eq!(
            parse("x".repeat(MAX_HTML + 1)).unwrap_err(),
            "Retained result exceeds 16 MiB"
        );
        assert!(parse("not-json".into()).is_err());
        assert_eq!(parse("null".into()).unwrap(), Value::Null);
    }

    // ===== mcp native mouse (#539) =====
    #[test]
    fn mouse_batch_bound_and_device_input_classification() {
        let one = vec![MouseCommand::Up {
            button: Default::default(),
            click_count: 1,
            modifiers: None,
        }];
        assert!(validate_command(&LiveCommand::Mouse(one.clone())).is_ok());
        let over = std::iter::repeat_with(|| MouseCommand::Up {
            button: Default::default(),
            click_count: 1,
            modifiers: None,
        })
        .take(257)
        .collect::<Vec<_>>();
        assert_eq!(
            validate_command(&LiveCommand::Mouse(over)).unwrap_err(),
            "Retained mouse batch exceeds 256 actions"
        );
        assert!(validate_command(&LiveCommand::Drag(json!([]))).is_ok());
        assert!(holds_device_input(&LiveCommand::Input(json!([]))));
        assert!(holds_device_input(&LiveCommand::Mouse(one)));
        assert!(holds_device_input(&LiveCommand::Drag(json!([]))));
        assert!(!holds_device_input(&LiveCommand::Snapshot));
    }
    // ===== end mcp native mouse (#539) =====
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn options() -> Open {
        Open {
            init_scripts: vec![],
            timezone: Default::default(),
            identity: None,
            html: "<p>ready</p>".into(),
            budget_ms: 5000,
            initial_hydration_budget_ms: None,
            url: "https://owned.test/".into(),
            cookies: "[]".into(),
            user_agent: String::new(),
            client_hints: Default::default(),
            headers: Vec::new(),
            storage: Default::default(),
            response: Default::default(),
            viewport: [800, 600],
            initial_cursor: None,
        }
    }

    #[tokio::test]
    async fn committed_timezone_selection_survives_an_unreceived_reply() {
        let options = options();
        let selection = options.timezone.clone();
        let mut owner = Owner::open(
            options,
            "zone-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let status = owner
            .execute(
                Address::default(),
                LiveCommand::Timezone(Some("UTC".into())),
                Instant::now() + Duration::from_secs(5),
            )
            .await;
        let (reply, receiver) = oneshot::channel();
        drop(receiver);
        assert!(reply.send(status).is_err());
        assert_eq!(selection.get().as_deref(), Some("UTC"));
        assert_eq!(owner.page.timezone_status().unwrap().timezone, "UTC");
        assert!(owner
            .execute(
                Address::default(),
                LiveCommand::Timezone(Some("Mars/NotAZone".into())),
                Instant::now() + Duration::from_secs(5)
            )
            .await
            .is_err());
        assert_eq!(selection.get().as_deref(), Some("UTC"));
        assert!(owner
            .execute(
                Address::default(),
                LiveCommand::Timezone(None),
                Instant::now() - Duration::from_secs(1)
            )
            .await
            .is_err());
        assert_eq!(selection.get().as_deref(), Some("UTC"));
        owner.page.close();
    }

    #[tokio::test]
    async fn canceled_and_expired_queued_commands_never_enter_guest_code() {
        let (actor, _) = LiveActor::open(options()).await.unwrap();
        let address = Address {
            target: Some(actor.selected.clone()),
            ..Default::default()
        };
        let (reply, receiver) = oneshot::channel();
        drop(receiver);
        actor
            .sender
            .try_send(Job {
                source_epoch: None,
                address: address.clone(),
                command: LiveCommand::Eval("globalThis.shouldNotRun=1".into()),
                deadline: Instant::now() + Duration::from_secs(5),
                reply,
                canceled: Arc::new(AtomicBool::new(false)),
            })
            .unwrap_or_else(|_| panic!("actor queue rejected first job"));
        let (reply, receiver) = oneshot::channel();
        actor
            .sender
            .try_send(Job {
                source_epoch: None,
                address,
                command: LiveCommand::Eval("globalThis.shouldNotRun=2".into()),
                deadline: Instant::now() - Duration::from_millis(1),
                reply,
                canceled: Arc::new(AtomicBool::new(false)),
            })
            .unwrap_or_else(|_| panic!("actor queue rejected second job"));
        assert_eq!(
            receiver.await.unwrap().unwrap_err(),
            "Retained command timed out in queue"
        );
        assert_eq!(
            actor
                .command(
                    Address::default(),
                    LiveCommand::Eval("typeof shouldNotRun".into()),
                    1000
                )
                .await
                .unwrap(),
            "undefined"
        );
        assert!(actor
            .command(Address::default(), LiveCommand::List, 0)
            .await
            .unwrap_err()
            .contains("timeout_ms"));
        assert!(actor
            .command(Address::default(), LiveCommand::List, MAX_COMMAND_MS + 1)
            .await
            .unwrap_err()
            .contains("timeout_ms"));
        assert!(actor
            .command(
                Address {
                    target: Some("foreign-page".into()),
                    ..Default::default()
                },
                LiveCommand::Snapshot,
                1000
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn channel_backpressure_and_closed_owner_have_actionable_errors() {
        let (sender, mut receiver) = mpsc::channel(1);
        let (shutdown, _stop) = oneshot::channel();
        let actor = LiveActor {
            sources: Default::default(),
            sender,
            cleanup: Arc::new(tokio::sync::Notify::new()),
            shutdown: Some(shutdown),
            thread: Some(std::thread::spawn(|| {})),
            control: None,
            selected: "page-owned".into(),
            prefix: "page-".into(),
            broker: turbo_surf_render::DialogBroker::default(),
            network: turbo_surf_render::NetworkEventLog::default(),
            pages: turbo_surf_render::AuxiliaryPageEventLog::default(),
        };
        let first = actor.command(Address::default(), LiveCommand::List, 1000);
        tokio::pin!(first);
        assert!(futures_util::poll!(first.as_mut()).is_pending());
        assert_eq!(
            actor
                .command(Address::default(), LiveCommand::List, 1000)
                .await
                .unwrap_err(),
            "Retained Page queue is full (32 commands)"
        );
        let job = receiver.recv().await.unwrap();
        job.reply.send(Ok(json!({"targets":[]}))).unwrap();
        assert_eq!(first.await.unwrap(), json!({"targets":[]}));
        drop(receiver);
        assert_eq!(
            actor
                .command(Address::default(), LiveCommand::List, 1000)
                .await
                .unwrap_err(),
            "Retained Page owner is closed"
        );
    }

    #[test]
    fn lost_opening_caller_releases_the_native_owner_thread() {
        let (ready, opened) = oneshot::channel();
        drop(opened);
        let (_sender, receiver) = mpsc::channel(MAX_QUEUE);
        let (_stop, stopped) = oneshot::channel();
        let start = Instant::now();
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                actor_thread(
                    options(),
                    "cancelled-".into(),
                    receiver,
                    stopped,
                    ready,
                    Default::default(),
                    Default::default(),
                )
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn failed_native_open_releases_owner_and_next_open_succeeds() {
        let mut open = options();
        open.initial_cursor =
            Some(turbo_surf_render::InitialCursorPolicy::fixed([10000.0, 0.0]).unwrap());
        assert!(LiveActor::open(open)
            .await
            .err()
            .unwrap()
            .contains("cursor"));
        let (actor, snapshot) = LiveActor::open(options()).await.unwrap();
        assert!(snapshot["html"].as_str().unwrap().contains("ready"));
        drop(actor);
    }

    #[tokio::test]
    async fn oversized_opening_is_rejected_before_native_allocation() {
        let mut open = options();
        open.html = "x".repeat(MAX_HTML + 1);
        assert_eq!(
            LiveActor::open(open).await.err().unwrap(),
            "Retained Page HTML exceeds 16 MiB"
        );
    }

    #[tokio::test]
    async fn completed_activity_between_samples_restarts_network_idle() {
        let mut since = IdleState::default();
        let mut state =
            json!({"error":null,"pendingRequests":0,"pendingNavigation":false,"revision":"1:0"});
        assert!(!network_idle(&state, &mut since).unwrap());
        tokio::time::sleep(Duration::from_millis(510)).await;
        assert!(network_idle(&state, &mut since).unwrap());
        state["revision"] = "3:0".into();
        assert!(
            !network_idle(&state, &mut since).unwrap(),
            "a complete request between polls must reset the quiet interval"
        );
    }
    #[test]
    fn pending_navigation_and_requests_reset_idle_and_native_errors_propagate() {
        let mut idle = IdleState::default();
        let mut state =
            json!({"error":null,"pendingRequests":1,"pendingNavigation":false,"revision":"1:0"});
        assert!(!network_idle(&state, &mut idle).unwrap());
        assert!(idle.since.is_none());
        state["pendingRequests"] = 0.into();
        state["pendingNavigation"] = true.into();
        assert!(!network_idle(&state, &mut idle).unwrap());
        assert!(idle.since.is_none());
        state["pendingNavigation"] = false.into();
        assert!(!network_idle(&state, &mut idle).unwrap());
        assert!(idle.since.is_some());
        state["error"] = "body read failed".into();
        assert_eq!(
            network_idle(&state, &mut idle).unwrap_err(),
            "body read failed"
        );
    }

    // ===== wait_for (#567) =====
    #[test]
    fn text_and_box_predicates_emit_scoped_reads() {
        let scoped = text_predicate(Some("#out"), "done");
        assert!(scoped.contains("querySelector(\"#out\")"));
        assert!(scoped.contains(".includes(\"done\")"));
        let page = text_predicate(None, "done");
        assert!(page.contains("document.body"));
        assert!(page.contains(".includes(\"done\")"));
        assert!(element_box(".card").contains("getBoundingClientRect"));
    }

    #[tokio::test]
    async fn geometry_settled_resets_on_change_and_settles_after_dwell() {
        // A missing element clears any prior tracking and never settles.
        let mut state = IdleState {
            since: Some(Instant::now()),
            revision: Some("[0.0,0.0,1.0,1.0]".into()),
        };
        assert!(!geometry_settled("null", 100, &mut state).unwrap());
        assert!(state.since.is_none() && state.revision.is_none());
        // First box sighting arms the dwell window but has not elapsed yet.
        assert!(!geometry_settled("[0.0,0.0,10.0,4.0]", 10_000, &mut state).unwrap());
        // A changed box restarts the dwell window (revision-differs branch).
        assert!(!geometry_settled("[1.0,0.0,10.0,4.0]", 10_000, &mut state).unwrap());
        // Unchanged box, long enough: settles (revision-equal branch + dwell met).
        tokio::time::sleep(Duration::from_millis(15)).await;
        assert!(geometry_settled("[1.0,0.0,10.0,4.0]", 10, &mut state).unwrap());
    }
    // ===== end wait_for (#567) =====
    #[tokio::test]
    async fn expired_target_observation_leaves_owner_usable() {
        let mut owner = Owner::open(
            options(),
            "observe-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            owner
                .observe_targets(Instant::now() - Duration::from_millis(1))
                .await
                .unwrap_err(),
            "Target observation timed out"
        );
        assert!(owner
            .observe_targets(Instant::now() + Duration::from_secs(5))
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn cookie_serialization_limit_preserves_the_native_jar() {
        let mut owner = Owner::open(
            options(),
            "cookies-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        owner
            .set_cookie(&json!({"name":"kept","value":"before","domain":"owned.test"}))
            .unwrap();
        let before = owner.page.cookies();
        // JSON escaping can exceed the state cap even with a smaller input value.
        let args =
            json!({"name":"large","value":"\u{1}".repeat(MAX_HTML / 5),"domain":"owned.test"});
        assert_eq!(
            owner.set_cookie(&args).unwrap_err(),
            "Retained cookie state exceeds 16 MiB"
        );
        assert_eq!(owner.page.cookies(), before);
        let after = owner
            .set_cookie(&json!({"name":"kept","value":"after","domain":"owned.test"}))
            .unwrap();
        assert!(after["cookies"].as_str().unwrap().contains("after"));
    }

    #[tokio::test]
    async fn capture_assets_charges_progress_and_native_read_to_one_deadline() {
        let mut input = options();
        input.html = "<canvas width=1 height=1></canvas>".into();
        let mut owner = Owner::open(
            input,
            "capture-deadline-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let address = Address {
            target: Some(owner.id(owner.root)),
            ..Default::default()
        };
        let document = owner.document(&address).unwrap();
        owner.page.read_in_document(&document,"document.querySelector('canvas').getContext('2d').fillRect(0,0,1,1);window.captureReadyRuns=0;window.captureReadRuns=0;window.captureReadFinished=false;const actualMcp=__tsNs.mcp;Object.defineProperty(__tsNs,'mcp',{configurable:true,get:function(){Object.defineProperty(__tsNs,'mcp',{value:actualMcp,writable:true,configurable:true});window.captureReadyRuns++;const end=Date.now()+40;while(Date.now()<end){};return actualMcp}});__tsNs.captureOriginalFrames=__tsNs.exactCanvasAssetFrames;__tsNs.exactCanvasAssetFrames=function(){window.captureReadRuns++;const end=Date.now()+55;while(Date.now()<end){};window.captureReadFinished=true;return __tsNs.captureOriginalFrames()};return true;").unwrap();
        // Readiness work consumes the same deadline as the real canvas read.
        let request = || crate::capture_tools::AssetRequest {
            refs: Vec::new(),
            canvases: true,
            decoded: false,
        };
        let error = owner
            .execute(
                address.clone(),
                LiveCommand::CaptureAssets(request()),
                Instant::now() + Duration::from_millis(80),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains("timed out") || error.contains("budget"),
            "unexpected capture failure: {error}"
        );
        owner.page.set_command_budget_ms(5000).unwrap();
        assert_eq!(parse(owner.page.read_in_document(&document,"__tsNs.exactCanvasAssetFrames=__tsNs.captureOriginalFrames;delete __tsNs.captureOriginalFrames;return [window.captureReadyRuns,window.captureReadRuns,window.captureReadFinished];").unwrap()).unwrap(),json!([1,1,false]));
        let captured = owner
            .execute(
                address,
                LiveCommand::CaptureAssets(request()),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(captured["canvases"].as_array().unwrap().len(), 1);
        assert_eq!(
            parse(
                owner
                    .page
                    .read_in_document(
                        &document,
                        "return [window.captureReadyRuns,window.captureReadRuns,window.captureReadFinished];"
                    )
                    .unwrap()
            )
            .unwrap(),
            json!([1, 1, false])
        );
    }

    #[tokio::test]
    async fn native_read_errors_and_absolute_deadlines_leave_the_owner_reusable() {
        let mut input = options();
        input.html = format!(
            "<button id=keep>Keep</button>{}",
            "<button style='width:44px;height:24px'>Native geometry</button>".repeat(256)
        );
        let mut owner = Owner::open(
            input,
            "native-read-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let address = Address {
            target: Some(owner.id(owner.root)),
            ..Default::default()
        };
        let document = owner.document(&address).unwrap();
        let expired = owner
            .native_read(
                document.clone(),
                ReadCommand::ElementHandlers("#keep".into()),
                Instant::now() - Duration::from_millis(1),
                true,
            )
            .await
            .unwrap_err();
        assert!(expired.contains("timed out"), "{expired}");
        let missing = owner
            .execute(
                address.clone(),
                LiveCommand::NativeRead(ReadCommand::ElementHandlers("#absent".into())),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(missing.contains("No element matches selector"), "{missing}");
        // A fast scan may finish; deadline failure must leave the same owner usable.
        let scan = turbo_surf_view::ScanOptions {
            view: turbo_surf_view::View::All,
            include_handlers: true,
            include_geometry: true,
            max_items: 257,
            max_bytes: 256 * 1024,
        };
        let deadline = Instant::now() + Duration::from_millis(5);
        match owner
            .execute(
                address.clone(),
                LiveCommand::NativeRead(ReadCommand::Affordances(scan)),
                deadline,
            )
            .await
        {
            Err(error) => assert!(
                error.contains("timed out") || error.contains("budget"),
                "{error}"
            ),
            Ok(report) => {
                assert_eq!(report["returned"], 257);
                let buttons = report["groups"]["buttons"].as_array().unwrap();
                assert_eq!(buttons.len(), 257);
                for button in buttons {
                    assert_eq!(button["geometry"]["visible"], true);
                    assert!(button["geometry"]["rect"]["width"].as_f64().unwrap() > 0.0);
                    assert!(button["geometry"]["rect"]["height"].as_f64().unwrap() > 0.0);
                }
            }
        }
        let recovered = owner
            .execute(
                address,
                LiveCommand::NativeRead(ReadCommand::ElementHandlers("#keep".into())),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(recovered["ref"], "id:keep");
        assert_eq!(recovered["listeners"], json!([]));
    }

    #[tokio::test]
    async fn expired_progress_deadline_does_not_run_pending_native_tasks() {
        let mut owner = Owner::open(
            options(),
            "deadline-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let document = owner
            .document(&Address {
                target: Some(owner.id(owner.root)),
                ..Default::default()
            })
            .unwrap();
        owner
            .page
            .eval_in_document(
                &document,
                "window.deadlineRuns=0;setTimeout(()=>{window.deadlineRuns++},50);0",
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let error = owner
            .progress(
                document.clone(),
                false,
                Instant::now() - Duration::from_millis(1),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error, "Retained document initialization timed out");
        assert_eq!(
            owner
                .page
                .read_in_document(&document, "return window.deadlineRuns;")
                .unwrap(),
            "0"
        );
        let renewed = Instant::now() + Duration::from_secs(1);
        loop {
            owner
                .progress(document.clone(), false, renewed)
                .await
                .unwrap();
            if owner
                .page
                .read_in_document(&document, "return window.deadlineRuns;")
                .unwrap()
                == "1"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        owner.page.close();
    }

    // ===== mcp native mouse (#539) =====
    const MOUSE_PAGE: &str = "<div id=src draggable=true style='position:absolute;left:0;top:0;width:60px;height:60px'></div><div id=dst style='position:absolute;left:120px;top:0;width:60px;height:60px'></div><script>window.log=[];for(const t of['pointerdown','pointerup','pointermove','click'])document.addEventListener(t,e=>log.push([t,e.button,e.buttons,e.isTrusted]));window.drops=[];dst.addEventListener('dragover',e=>e.preventDefault());dst.addEventListener('drop',e=>drops.push(e.dataTransfer.getData('text/plain')))</script>";

    fn mouse_options() -> Open {
        Open {
            init_scripts: vec![],
            timezone: Default::default(),
            identity: None,
            html: MOUSE_PAGE.into(),
            ..options()
        }
    }

    #[tokio::test]
    async fn typed_mouse_and_drag_commands_drive_the_live_document() {
        let (actor, _) = LiveActor::open(mouse_options()).await.unwrap();
        actor
            .command(
                Address::default(),
                LiveCommand::Mouse(vec![
                    MouseCommand::Move {
                        x: 20.0,
                        y: 20.0,
                        steps: 1,
                        modifiers: None,
                    },
                    MouseCommand::Down {
                        button: Default::default(),
                        click_count: 1,
                        modifiers: None,
                    },
                    MouseCommand::Up {
                        button: Default::default(),
                        click_count: 1,
                        modifiers: None,
                    },
                ]),
                5000,
            )
            .await
            .unwrap();
        let log = actor
            .command(
                Address::default(),
                LiveCommand::Eval("window.log".into()),
                5000,
            )
            .await
            .unwrap();
        let kinds = log
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry[0].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(kinds.contains(&"pointerdown".to_owned()));
        assert!(kinds.contains(&"pointerup".to_owned()));
        // The native device dispatches trusted events, never guest-synthesized ones.
        assert!(log.as_array().unwrap().iter().all(|entry| entry[3] == true));
        actor
            .command(
                Address::default(),
                LiveCommand::Drag(json!([{"drag":{"source":"#src","target":"#dst",
                    "data":[{"type":"text/plain","value":"payload"}]}}])),
                5000,
            )
            .await
            .unwrap();
        let drops = actor
            .command(
                Address::default(),
                LiveCommand::Eval("window.drops".into()),
                5000,
            )
            .await
            .unwrap();
        assert_eq!(drops, json!(["payload"]));
    }

    #[tokio::test]
    async fn lost_reply_during_held_mouse_input_cleans_device_state() {
        let mut owner = Owner::open(
            mouse_options(),
            "mouse-".into(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
        let (reply, receiver) = oneshot::channel();
        // Dropping the receiver makes reply.closed() ready, so run_job takes the
        // lost-caller branch and must release the held pointer before returning.
        drop(receiver);
        owner
            .run_job(Job {
                source_epoch: None,
                address: Address {
                    target: Some(owner.id(owner.root)),
                    ..Default::default()
                },
                command: LiveCommand::Mouse(vec![MouseCommand::Down {
                    button: Default::default(),
                    click_count: 1,
                    modifiers: None,
                }]),
                deadline: Instant::now() + Duration::from_secs(5),
                reply,
                canceled: Arc::new(AtomicBool::new(false)),
            })
            .await;
        // The owner stays usable: a fresh command resolves on a clean device.
        let document = owner
            .document(&Address {
                target: Some(owner.id(owner.root)),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            owner
                .page
                .read_in_document(&document, "return 'ok';")
                .unwrap(),
            "\"ok\""
        );
        owner.page.close();
    }
    // ===== end mcp native mouse (#539) =====
}

fn parse_transfer(value: String, limit: usize) -> Result<Value, String> {
    if value.len() > limit {
        return Err("Native transfer records exceed the bounded wire budget".into());
    }
    serde_json::from_str(&value)
        .map_err(|error| format!("Native transfer records are not JSON: {error}"))
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    #[test]
    fn transfer_wire_budget_is_checked_before_decode() {
        assert_eq!(parse_transfer("null".into(), 4).unwrap(), Value::Null);
        assert!(parse_transfer("null".into(), 3)
            .unwrap_err()
            .contains("budget"));
        assert!(parse_transfer("?".into(), 4)
            .unwrap_err()
            .contains("not JSON"));
    }
}

#[cfg(test)]
#[path = "retained_event_tests.rs"]
mod event_cleanup_tests;

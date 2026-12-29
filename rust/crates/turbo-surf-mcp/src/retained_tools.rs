//! Opt-in live tool routing. Static calls retain their existing fast path.
use super::*;
use crate::retained::{Address, LiveActor, LiveCommand, Open, Wait, MAX_COMMAND_MS};

impl Session {
    pub(crate) async fn live_command(
        &mut self,
        args: &Value,
        command: LiveCommand,
    ) -> Result<Value, String> {
        let address = address(args)?;
        let timeout = timeout(args)?;
        let actor = self
            .live
            .as_ref()
            .ok_or("No retained Page; call create_page first")?;
        if matches!(command, LiveCommand::NetworkEvents) {
            let rows = actor.network_events()?;
            self.capture_live_network(&rows)?;
            return Ok(rows);
        }
        actor.command(address, command, timeout).await
    }

    pub(crate) async fn refresh_live_state(&mut self) -> Result<(), String> {
        if self.live.is_none() {
            return Ok(());
        }
        let targets = self.live_command(&json!({}), LiveCommand::List).await?;
        let target = targets["targets"]
            .as_array()
            .and_then(|targets| targets.iter().find(|target| target["closed"] == false))
            .and_then(|target| target["id"].as_str())
            .ok_or("No live Page remains for state capture")?;
        let snapshot = self
            .live_command(&json!({"target":target}), LiveCommand::Snapshot)
            .await?;
        self.accept_live_snapshot(&snapshot)
    }

    pub(crate) fn accept_live_snapshot(&mut self, snapshot: &Value) -> Result<(), String> {
        let html = snapshot["html"]
            .as_str()
            .ok_or("Native snapshot is missing HTML")?;
        let canvases = self.capture_canvas_values(
            snapshot["_canvas_frames"]
                .as_str()
                .ok_or("Native canvas frames missing")?,
            &self.canvases,
        )?;
        let (paint_html, indeterminate) = paint_projection(html, &snapshot["_paint_controls"])?;
        let changed = self
            .dom_history
            .last()
            .is_none_or(|previous| previous != html)
            || self
                .canvas_history
                .last()
                .is_none_or(|previous| previous.as_ref() != canvases.as_ref());
        if changed
            && (self.dom_history.len() >= 256
                || self
                    .dom_history
                    .iter()
                    .map(String::len)
                    .sum::<usize>()
                    .saturating_add(html.len())
                    > 32 * 1024 * 1024)
        {
            return Err("Retained DOM history exceeds 256 snapshots or 32 MiB; clear_dom_history releases snapshots".into());
        }
        self.live_paint_html = Some(paint_html);
        self.indeterminate_input_indices = indeterminate;
        self.canvases = canvases;
        if changed {
            self.record_rendered_snapshot(html);
        }
        self.url = snapshot["url"]
            .as_str()
            .ok_or("Native snapshot is missing URL")?
            .into();
        self.tree = Some(Tree::parse(html));
        self.jar = CookieJar::from_storage_state(
            snapshot["cookies"]
                .as_str()
                .ok_or("Native snapshot is missing cookies")?,
        );
        Ok(())
    }
}

fn address(args: &Value) -> Result<Address, String> {
    let string = |key| match args.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|value| Some(value.to_owned()))
            .ok_or_else(|| format!("{key} must be a string")),
    };
    let document_generation = match args.get("document_generation") {
        None => None,
        Some(value) => Some(
            value
                .as_u64()
                .ok_or("document_generation must be an unsigned integer")?,
        ),
    };
    Ok(Address {
        target: string("target")?,
        frame: string("frame")?,
        document_generation,
    })
}

fn timeout(args: &Value) -> Result<u64, String> {
    let value = match args.get("timeout_ms") {
        None => 5_000,
        Some(value) => value
            .as_u64()
            .ok_or("timeout_ms must be an unsigned integer")?,
    };
    if !(1..=MAX_COMMAND_MS).contains(&value) {
        return Err(format!("timeout_ms must be between 1 and {MAX_COMMAND_MS}"));
    }
    Ok(value)
}

pub(super) fn call<'a>(
    session: &'a mut Session,
    name: &'a str,
    args: &'a Value,
) -> std::pin::Pin<Box<impl std::future::Future<Output = Option<Result<Value, String>>> + 'a>> {
    Box::pin(call_inner(session, name, args))
}

async fn call_inner(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        "create_page" => return Some(create_page(session, args).await),
        "clear_dom_history" => {
            session.dom_history.clear();
            session.canvas_history.clear();
            return Some(Ok(json!({"cleared":true})));
        }
        "close_session" => {
            session.background_tasks = crate::background_tasks::Registry::default();
            session.sidecar = crate::sidecar_tools::State::default();
            session.strategy = crate::strategy_tools::State::default();
            session.live.take();
            let address_result = session.target_address.clear();
            session.network_capture.clear();
            session.gesture_profile = None; // ===== mcp keyboard+gestures (#543) =====
            session.tree = None;
            session.live_paint_html = None;
            session.dom_history.clear();
            session.canvas_history.clear();
            session.canvases = Arc::default();
            session.indeterminate_input_indices.clear();
            return Some(address_result.map(|_| json!({"closed":true})));
        }
        _ => {}
    }
    if session.live.is_none() {
        // ===== frame_map (#563) =====
        if name == "frame_map" {
            return Some(Err(
                "frame_map requires an opt-in retained Page; call create_page first".into(),
            ));
        }
        // ===== end frame_map (#563) =====
        // ===== mcp collection (#550) =====
        if name == "collect" {
            return Some(Err(
                "collect requires an opt-in retained Page (no static tier scrolls or \
                 paginates); call create_page first"
                    .into(),
            ));
        }
        // ===== end mcp collection (#550) =====
        // ===== ad_refresh_watch (#579) =====
        if name == "ad_refresh_watch" {
            return Some(Err(
                "ad_refresh_watch requires an opt-in retained Page (no static tier \
                 holds a live frame tree); call create_page first"
                    .into(),
            ));
        }
        // ===== end ad_refresh_watch (#579) =====
        // ===== mcp native mouse (#539) =====
        if matches!(name, "mouse" | "mouse_actions" | "drag") {
            return Some(Err(format!(
                "{name} needs a retained Page with the native input device; call create_page first (static sessions have no trusted mouse)"
            )));
        }
        // ===== end mcp native mouse (#539) =====
        // ===== mcp keyboard+gestures (#543) =====
        if matches!(name, "keyboard" | "gestures" | "input_profile") {
            return Some(Err(format!(
                "{name} requires an opt-in retained Page; call create_page first"
            )));
        }
        // ===== end mcp keyboard+gestures (#543) =====
        // ===== workflows (#549) =====
        if name == "workflow" {
            return Some(Err(
                "workflow requires an opt-in retained Page; call create_page first".into(),
            ));
        }
        // ===== end workflows (#549) =====
        // ===== form plans (#548) =====
        if matches!(name, "form_plan" | "form_commit") {
            return Some(Err(format!(
                "{name} requires an opt-in retained Page; call create_page first"
            )));
        }
        // ===== end form plans (#548) =====
        if ["target", "frame", "document_generation"]
            .iter()
            .any(|key| args.get(key).is_some())
        {
            return Some(Err(
                "Target addressing requires create_page retained mode".into()
            ));
        }
        return None;
    }
    if passive(name) {
        return None;
    }
    Some(dispatch(session, name, args).await)
}

pub(super) fn passive(name: &str) -> bool {
    matches!(
        name,
        "set_extra_headers"
            | "artifact_create"
            | "artifact_read"
            | "artifact_list"
            | "artifact_delete"
            | "events_read"
            | "events_clear"
            | "web_search"
            | "web_search_set_engine"
            | "web_search_strategies"
            | "web_search_load_strategy"
            | "web_search_reset_strategy"
            | "web_search_setup_browser"
            | "fetch_json"
            | "fetch_raw"
            | "robots_check"
            | "batch"
            | "crawl"
            | "requests"
            | "network_inventory" // ===== network_inventory (#565) =====
            | "dom_history"
    )
}

async fn create_page(session: &mut Session, args: &Value) -> Result<Value, String> {
    if session.live.as_ref().is_some_and(LiveActor::is_closed) {
        session.live.take();
        session.target_address.clear_frame()?;
    }
    let label = session.target_address.validate_label(args)?;
    let (actor, snapshot) = open_page(session, args).await?;
    session
        .target_address
        .attach(label.as_deref(), &actor.selected)?;
    session.live = Some(actor);
    Ok(public_snapshot(snapshot))
}

async fn open_page(session: &mut Session, args: &Value) -> Result<(LiveActor, Value), String> {
    if session.live.is_some() {
        return Err(
            "A retained Page owner already exists; use its popup targets or close_session first"
                .into(),
        );
    }
    let budget_ms = timeout(args)?;
    let initial_hydration_budget_ms = crate::wait_tools::initial_budget(args, budget_ms)?;
    let initial_cursor = crate::retained_cursor::parse(
        args,
        [
            f64::from(session.viewport.width),
            f64::from(session.viewport.height),
        ],
    )?;
    let html = prepare_page_content(session, args).await?;
    session
        .browsing_storage
        .context_emulation_handle()
        .set_extra_http_headers(session.headers.clone())?;
    let (actor, snapshot) = LiveActor::open_with_controls(
        Open {
            init_scripts: session.init_scripts.scripts()?,
            timezone: session.timezone.clone(),
            identity: Some(session.render_identity()?),
            html,
            budget_ms,
            initial_hydration_budget_ms,
            url: session.url.clone(),
            cookies: session.jar.storage_state(),
            user_agent: session.ua.clone().unwrap_or_default(),
            client_hints: session.client_hints.clone(),
            headers: session.response_headers.clone(),
            storage: session.browsing_storage.clone(),
            response: session.response_metadata.clone(),
            viewport: [session.viewport.width, session.viewport.height],
            initial_cursor,
        },
        session.event_hub.clone(),
        &session.opening_controls,
    )
    .await?;
    session.accept_live_snapshot(&snapshot)?;
    session.network_capture.clear();
    Ok((actor, snapshot))
}

async fn prepare_page_content(session: &mut Session, args: &Value) -> Result<String, String> {
    let url = optional_string(args, "url", "about:blank")?;
    if let Some(html) = args.get("html") {
        let html = html.as_str().ok_or("html must be a string")?;
        if html.len() > crate::retained::MAX_HTML {
            return Err("Retained Page HTML exceeds 16 MiB".into());
        }
        session.load(url, html);
    } else if url == "about:blank" {
        session.load(url, "<!doctype html><html><body></body></html>");
    } else {
        let mode = std::mem::replace(&mut session.mode, "no-js".into());
        let result = session.goto(url).await;
        session.mode = mode;
        result?;
    }
    session
        .tree
        .as_ref()
        .map(serialize_doc)
        .ok_or_else(|| "Page has no HTML".into())
}

pub(super) fn public_snapshot(mut snapshot: Value) -> Value {
    // Every caller supplies the host-built document snapshot, never guest JSON.
    let object = snapshot
        .as_object_mut()
        .expect("native snapshot is an object");
    object.remove("cookies");
    object.remove("_canvas_frames");
    object.remove("_paint_controls");
    snapshot
}

async fn dispatch(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "list_targets" => {
            let mut targets = session.live_command(args,LiveCommand::List).await?;
            session.target_address.decorate(&mut targets)?;
            Ok(targets)
        },
        "set_cookie" => set_cookie(session,args).await,
        "get_cookies" => {
            session.refresh_live_state().await?;
            serde_json::from_str(&session.jar.storage_state()).map_err(|error|error.to_string())
        },
        "select_target" => select_target(session,args).await,
        "close_target" => close_target(session, args).await,
        "eval_js"|"evaluate"|"inject_js" => session.live_command(args,LiveCommand::Eval(required(args,"script")?.into())).await,
        "goto" => navigate(session,args,required(args,"url")?,"push").await,
        "reload" => navigate(session,args,"","reload").await,
        "go_back" => navigate(session,args,"","back").await,
        "go_forward" => navigate(session,args,"","forward").await,
        "click"|"click_selector" => input(session,args,json!([{"click":input_target(args)?}])).await,
        "fill"|"fill_selector" => fill(session,args).await,
        "fill_many" => fill_many(session,args).await,
        "check"|"uncheck" => input(session,args,json!([{"check":{"selector":input_target(args)?,"checked":name=="check"}}])).await,
        "select_option" => input(session,args,json!([{"select":{"selector":input_target(args)?,"value":required(args,"value")?}}])).await,
        "submit"=>input(session,args,json!([{"submit":arg_str(args,"selector").unwrap_or("form")}])).await,
        "render"=> match arg_str(args,"script") {
            Some(script)=>session.live_command(args,LiveCommand::Eval(script.into())).await,
            None=>session.live_command(args,LiveCommand::Snapshot).await.map(public_snapshot),
        },
        "keyboard_press" => input(session,args,json!([{"press":required(args,"key")?}])).await,
        "human_interact" => input(session,args,resolve_interaction_steps(args)?.0).await,
        // ===== mcp native mouse (#539) =====
        "mouse" => mouse(session,args,crate::retained_mouse::single(args)?).await,
        "mouse_actions" => mouse(session,args,crate::retained_mouse::batch(args)?).await,
        "drag" => drag(session,args,crate::retained_mouse::drag_steps(args)?).await,
        // ===== end mcp native mouse (#539) =====
        "wait_for_selector"|"wait_for_url"|"wait_for_load_state" => wait(session,name,args).await,
        // ===== wait_for (#567) =====
        "wait_for_text"|"wait_for_element_stable" => wait(session,name,args).await,
        // ===== end wait_for (#567) =====
        "set_viewport" => set_viewport_command(session, name, args).await,
        "run_playwright" => Err("run_playwright is a separate lightweight static contract; use retained evaluate/actions/waits instead".into()),
        // ===== frame_map (#563) =====
        "frame_map" => crate::frame_map::run(session, args).await,
        // ===== end frame_map (#563) =====
        // ===== mcp collection (#550) =====
        "collect" => crate::collect::run(session, args).await,
        // ===== end mcp collection (#550) =====
        // ===== ad_refresh_watch (#579) =====
        "ad_refresh_watch" => crate::ad_refresh_watch::run(session, args).await,
        // ===== end ad_refresh_watch (#579) =====
        // ===== scan_affordances (#560) =====
        "scan_affordances" => crate::scan_affordances::run(session, args).await,
        "element_handlers" => crate::scan_affordances::handlers(session, args).await,
        // ===== end scan_affordances (#560) =====
        // ===== set_of_mark_screenshot (#561) =====
        "set_of_mark_screenshot" => crate::set_of_mark::run(session, args).await,
        // ===== end set_of_mark_screenshot (#561) =====
        // ===== mcp keyboard+gestures (#543) =====
        "keyboard" => input(session, args, crate::retained_keyboard::keyboard_steps(args)?).await,
        "gestures" => {
            let viewport = [
                f64::from(session.viewport.width),
                f64::from(session.viewport.height),
            ];
            let steps = crate::retained_keyboard::gesture_steps(
                session.gesture_profile.as_ref(),
                args,
                viewport,
            )?;
            input(session, args, steps).await
        }
        "input_profile" => crate::retained_keyboard::run_input_profile(session, args),
        // ===== end mcp keyboard+gestures (#543) =====
        // ===== workflows (#549) =====
        "workflow" => crate::workflows::run(session, args).await,
        // ===== end workflows (#549) =====
        // ===== form plans (#548) =====
        "form_plan" => crate::form_plans::plan(session, args).await,
        "form_commit" => crate::form_plans::commit(session, args).await,
        // ===== end form plans (#548) =====
        // ===== list_scripts nested frames (#581) =====
        // `nested` descends into same-origin child documents live; without it,
        // list_scripts falls through to the main-frame read path unchanged.
        "list_scripts" if crate::list_scripts::wants_nested(args) => {
            crate::list_scripts::retained(session, args).await
        }
        // ===== end list_scripts nested frames (#581) =====
        // ===== storage_inspect frame addressing (#578) =====
        // Live read: top realm with no `frame`, else the addressed child document
        // (#564's resolver). Routed here so it never falls into `observe`'s
        // static-tree projection, which has no storage surface.
        "storage_inspect" => crate::storage_inspect::inspect(session, args).await,
        // ===== end storage_inspect frame addressing (#578) =====
        _ => observe(session,name,args).await,
    }
}

/// `set_viewport`: validate the dimensions, resize the live target, then record the
/// new viewport on the session. Lifted verbatim from the dispatch arm.
async fn set_viewport_command(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    check_dimensions(name, args)?;
    let width = arg_u32(args, "width").ok_or("width must be positive")?;
    let height = arg_u32(args, "height").ok_or("height must be positive")?;
    let result = session
        .live_command(args, LiveCommand::Resize(width, height))
        .await?;
    session.set_viewport(args)?;
    Ok(result)
}

async fn set_cookie(session: &mut Session, args: &Value) -> Result<Value, String> {
    let result = session
        .live_command(args, LiveCommand::Cookie(args.clone()))
        .await?;
    session.jar =
        CookieJar::from_storage_state(result["cookies"].as_str().expect("native cookie state"));
    Ok(json!({"ok":true}))
}

async fn close_target(session: &mut Session, args: &Value) -> Result<Value, String> {
    let mut args = args.clone();
    args["target"] = args.get("id").cloned().ok_or("close_target: missing id")?;
    let result = session.live_command(&args, LiveCommand::Close).await?;
    session
        .target_address
        .retire(args["target"].as_str().ok_or("Missing closed target")?)?;
    Ok(result)
}

async fn select_target(session: &mut Session, args: &Value) -> Result<Value, String> {
    let id = required(args, "id")?;
    if args.get("frame").is_some() {
        return Err(
            "select_target selects a Page, not a child frame; pass frame on individual tools"
                .into(),
        );
    }
    let mut scoped = args.clone();
    scoped["target"] = json!(id);
    let snapshot = session.live_command(&scoped, LiveCommand::Snapshot).await?;
    session.accept_live_snapshot(&snapshot)?;
    session
        .live
        .as_mut()
        .ok_or("Retained Page closed")?
        .selected = id.into();
    session.target_address.clear_frame()?;
    Ok(public_snapshot(snapshot))
}

async fn navigate(
    session: &mut Session,
    args: &Value,
    url: &str,
    history: &str,
) -> Result<Value, String> {
    let result = session
        .live_command(
            args,
            LiveCommand::Navigate {
                url: url.into(),
                history: history.into(),
            },
        )
        .await?;
    // The native role, including an explicitly addressed main frame, owns cache admission.
    if result["main"]
        .as_bool()
        .ok_or("Native snapshot is missing document role")?
    {
        session.accept_live_snapshot(&result)?;
    }
    Ok(public_snapshot(result))
}

async fn input(session: &mut Session, args: &Value, steps: Value) -> Result<Value, String> {
    let args = with_pacing_budget(args, &steps);
    let result = session
        .live_command(&args, LiveCommand::Input(steps))
        .await?;
    session.accept_live_snapshot(&result)?;
    Ok(public_snapshot(result))
}

/// Per discrete input event the command budget reserves this much wall-clock on top
/// of pacing: each dispatched event (a typed key, a click) can re-enter the page and
/// run a handler (wikipedia's search autocomplete fetches + renders suggestions on
/// every keystroke), and with human cadence those handlers run per event rather than
/// coalescing as they do under instant typing.
const PER_EVENT_BUDGET_MS: u64 = 1_500;

/// Human-cadence input both sleeps for host-driven pacing (keyboard `hold_ms`/
/// `interval_ms`, mouse `delay_ms`, explicit `wait`) and re-enters the page once per
/// event, yet all of it is charged against one wall-clock execution budget whose
/// default (5s) is sized for a single quick command. Extend the command budget by the
/// plan's pacing plus a per-event execution allowance so cadence typing does not trip
/// the budget on JS-heavy inputs. Capped at `MAX_COMMAND_MS`; a plan with no pacing or
/// events is unchanged.
fn with_pacing_budget(args: &Value, steps: &Value) -> Value {
    let (pacing, events) = plan_pacing_and_events(steps);
    let extra = pacing.saturating_add(events.saturating_mul(PER_EVENT_BUDGET_MS));
    if extra == 0 {
        return args.clone();
    }
    let base = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(5_000);
    let mut args = args.clone();
    if let Value::Object(map) = &mut args {
        let budget = base
            .saturating_add(extra)
            .min(crate::retained::MAX_COMMAND_MS);
        map.insert("timeout_ms".into(), json!(budget));
    }
    args
}

/// Walk a native input plan, returning (host-driven pacing ms, discrete event count).
/// Keyboard `type` paces and re-enters per character; `press`/`down`/`up`, clicks and
/// drags are one event each; `wait`/`delay` steps only pace.
fn plan_pacing_and_events(steps: &Value) -> (u64, u64) {
    fn walk(value: &Value, pacing: &mut u64, events: &mut u64) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| walk(item, pacing, events)),
            Value::Object(map) => {
                if map.get("op").and_then(Value::as_str) == Some("type") {
                    let chars = map
                        .get("text")
                        .and_then(Value::as_str)
                        .map_or(0, |text| text.chars().count() as u64);
                    let hold = map.get("hold_ms").and_then(Value::as_u64).unwrap_or(0);
                    let interval = map.get("interval_ms").and_then(Value::as_u64).unwrap_or(0);
                    *pacing =
                        pacing.saturating_add(chars.saturating_mul(hold.saturating_add(interval)));
                    *events = events.saturating_add(chars);
                } else {
                    for field in ["hold_ms", "delay_ms", "wait", "dwell_ms", "ms"] {
                        if let Some(ms) = map.get(field).and_then(Value::as_u64) {
                            *pacing = pacing.saturating_add(ms);
                        }
                    }
                    // A keyboard/mouse/pointer step is one re-entrant event; a bare
                    // `wait`/container object is not.
                    if ["op", "action", "kind", "click", "press", "fill"]
                        .iter()
                        .any(|key| map.contains_key(*key))
                    {
                        *events = events.saturating_add(1);
                    }
                }
                map.values().for_each(|child| walk(child, pacing, events));
            }
            _ => {}
        }
    }
    let (mut pacing, mut events) = (0, 0);
    walk(steps, &mut pacing, &mut events);
    (pacing, events)
}

// ===== mcp native mouse (#539) =====
async fn mouse(
    session: &mut Session,
    args: &Value,
    commands: Vec<turbo_surf_render::MouseCommand>,
) -> Result<Value, String> {
    let result = session
        .live_command(args, LiveCommand::Mouse(commands))
        .await?;
    session.accept_live_snapshot(&result)?;
    Ok(public_snapshot(result))
}

async fn drag(session: &mut Session, args: &Value, steps: Value) -> Result<Value, String> {
    let args = with_pacing_budget(args, &steps);
    let result = session
        .live_command(&args, LiveCommand::Drag(steps))
        .await?;
    session.accept_live_snapshot(&result)?;
    Ok(public_snapshot(result))
}
// ===== end mcp native mouse (#539) =====

async fn fill(session: &mut Session, args: &Value) -> Result<Value, String> {
    input(
        session,
        args,
        json!([{"fill":{"selector":input_target(args)?,"value":required(args,"value")?}}]),
    )
    .await
}

async fn fill_many(session: &mut Session, args: &Value) -> Result<Value, String> {
    let values = args
        .get("values")
        .and_then(Value::as_object)
        .ok_or("fill_many: missing values object")?;
    let mut steps = Vec::new();
    for (selector, value) in values {
        steps.push(json!({"fill":{"selector":selector,"value":value.as_str().ok_or("fill_many values must be strings")?}}));
    }
    input(session, args, json!(steps)).await
}

async fn wait(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let wait = match name {
        "wait_for_selector" => {
            let state = optional_string(args, "state", "visible")?;
            if !matches!(state, "attached" | "detached" | "visible" | "hidden") {
                return Err("state must be attached, detached, visible, or hidden".into());
            }
            Wait::Selector {
                selector: required(args, "selector")?.into(),
                state: state.into(),
            }
        }
        "wait_for_url" => Wait::Url(required(args, "url")?.into()),
        // ===== wait_for (#567) =====
        "wait_for_text" => Wait::Text {
            selector: args
                .get("selector")
                .and_then(Value::as_str)
                .map(str::to_owned),
            text: required(args, "text")?.into(),
        },
        "wait_for_element_stable" => Wait::ElementStable {
            selector: required(args, "selector")?.into(),
            stable_ms: wait_stable_ms(args)?,
        },
        // ===== end wait_for (#567) =====
        _ => {
            let state = optional_string(args, "state", "load")?;
            if !matches!(state, "load" | "domcontentloaded" | "networkidle") {
                return Err("state must be load, domcontentloaded, or networkidle".into());
            }
            Wait::Load(state.into())
        }
    };
    let snapshot = session.live_command(args, LiveCommand::Wait(wait)).await?;
    session.accept_live_snapshot(&snapshot)?;
    Ok(public_snapshot(snapshot))
}

// ===== wait_for (#567) =====
/// Parse the optional `stable_ms` dwell (default 100ms) for wait_for_element_stable.
fn wait_stable_ms(args: &Value) -> Result<u64, String> {
    let Some(value) = args.get("stable_ms") else {
        return Ok(100);
    };
    let ms = value
        .as_u64()
        .ok_or("stable_ms must be a non-negative integer")?;
    if ms == 0 || ms > MAX_COMMAND_MS {
        return Err("stable_ms must be between 1 and the command budget".into());
    }
    Ok(ms)
}
// ===== end wait_for (#567) =====

async fn observe(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    if let Some(source) = live_read(name, args)? {
        return session.live_command(args, LiveCommand::Read(source)).await;
    }
    // ===== frame addressability (#564) =====
    // A `frame`-addressed read targets a child document, not the selected page.
    // `latest_dom` is the raw rendered-HTML accessor and keeps its own semantics.
    if name != "latest_dom" && args.get("frame").is_some() {
        return frame_read(session, name, args).await;
    }
    // ===== end frame addressability (#564) =====
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    session.accept_live_snapshot(&snapshot)?;
    if name == "screenshot" {
        return session.screenshot(args).await;
    }
    if name == "latest_dom" {
        return Ok(snapshot["html"].clone());
    }
    call_read_tool(session, name, args)
}

// ===== frame addressability (#564) =====
// Run a static read / screenshot against the addressed child-frame document
// without disturbing the selected page. The `frame` id resolves to the child
// document through the same retained resolver the input/DOM-snapshot tools use
// (frame id + document_generation honored; an unknown or cross-origin frame that
// the engine exposes no document for rejects there, rather than fabricating a
// read). The child document's serialized HTML, paint controls and canvases are
// projected onto the session for the duration of the read, then restored — so
// `html`/`markdown`/`extract`/`snapshot`/`screenshot` observe the frame while the
// main-frame retained state the call borrowed is left exactly as it was found.
async fn frame_read(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    if name == "screenshot" && args.get("snapshot").is_some() {
        return Err(
            "frame screenshots capture the live frame; omit the 'snapshot' history index".into(),
        );
    }
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    let projected = ProjectedFrame::enter(session, &snapshot)?;
    let result = if name == "screenshot" {
        session.screenshot(args).await
    } else {
        call_read_tool(session, name, args)
    };
    projected.restore(session);
    result
}

// The selected-page read state displaced while a frame read runs over the child
// document, restored verbatim once the read returns (ok or err).
pub(super) struct ProjectedFrame {
    url: String,
    tree: Option<Tree>,
    live_paint_html: Option<String>,
    canvases: std::sync::Arc<raster::CanvasContents>,
    indeterminate: Vec<usize>,
}

impl ProjectedFrame {
    pub(super) fn enter(session: &mut Session, snapshot: &Value) -> Result<Self, String> {
        let html = snapshot["html"]
            .as_str()
            .ok_or("Frame snapshot is missing HTML")?;
        let canvases = session.capture_canvas_values(
            snapshot["_canvas_frames"]
                .as_str()
                .ok_or("Frame snapshot is missing canvas frames")?,
            &std::sync::Arc::new(raster::CanvasContents::new()),
        )?;
        let (paint_html, indeterminate) = paint_projection(html, &snapshot["_paint_controls"])?;
        let url = snapshot["url"]
            .as_str()
            .ok_or("Frame snapshot is missing URL")?
            .to_owned();
        // Every fallible step is done; swap the session onto the child document.
        Ok(Self {
            url: std::mem::replace(&mut session.url, url),
            tree: session.tree.replace(Tree::parse(html)),
            live_paint_html: session.live_paint_html.replace(paint_html),
            canvases: std::mem::replace(&mut session.canvases, canvases),
            indeterminate: std::mem::replace(
                &mut session.indeterminate_input_indices,
                indeterminate,
            ),
        })
    }

    pub(super) fn restore(self, session: &mut Session) {
        session.url = self.url;
        session.tree = self.tree;
        session.live_paint_html = self.live_paint_html;
        session.canvases = self.canvases;
        session.indeterminate_input_indices = self.indeterminate;
    }
}
// ===== end frame addressability (#564) =====

fn live_read(name: &str, args: &Value) -> Result<Option<String>, String> {
    let property = match name {
        "text_content" => "textContent",
        "inner_html" => "innerHTML",
        "input_value" => "value",
        "is_checked" => "checked",
        "is_focused" => "focused",
        "is_enabled" => "enabled",
        "is_visible" => "visible",
        "is_empty" => "empty",
        _ => return Ok(None),
    };
    Ok(Some(format!(
        "return __tsNs.mcp.read({},{});",
        json!(required(args, "selector")?),
        json!(property)
    )))
}

fn optional_string<'a>(args: &'a Value, key: &str, default: &'a str) -> Result<&'a str, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_str()
            .ok_or_else(|| format!("Argument '{key}' must be a string")),
    }
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("Missing string argument '{key}'"))
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    let address = json!({"session_name":{"type":"string","minLength":1,"maxLength":128},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":MAX_COMMAND_MS}});
    for tool in list.iter_mut() {
        tool["inputSchema"]["properties"] = address.clone();
    }
    for (name,description,extra,required) in [
        ("create_page","Open an opt-in retained native Page. Scripts bootstrap once; calls share its live document. Owner idle limit 300 seconds.",json!({"url":{"type":"string"},"html":{"type":"string","maxLength":16777216},"initial_cursor":crate::retained_cursor::schema(),"label":{"type":"string","minLength":1,"maxLength":128}}),json!([])),
        ("clear_dom_history","Release retained HTML and canvas history without closing the live Page.",json!({}),json!([])),
        ("close_session","Close this retained owner and all its Pages; EOF does the same.",json!({}),json!([])),
        ("select_target","Select one actual retained Page by opaque ID or caller label, returning to its main frame.",json!({"id":{"type":"string"}}),json!(["id"])),
        ("keyboard_press","Send a native key press to the focused element.",json!({"key":{"type":"string"}}),json!(["key"])),
        ("wait_for_selector","Wait in real time for a selector state; timeout rejects.",json!({"selector":{"type":"string"},"state":{"enum":["attached","detached","visible","hidden"]}}),json!(["selector"])),
        ("wait_for_url","Wait for the actual target URL to equal url.",json!({"url":{"type":"string"}}),json!(["url"])),
        ("wait_for_load_state","Wait for real load or 500ms of native network idle.",json!({"state":{"enum":["load","domcontentloaded","networkidle"]}}),json!([])),
    ] {
        let mut properties=address.clone();
        properties.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    }
    // ===== wait_for (#567) =====
    for (name,description,extra,required) in [
        ("wait_for_text","Wait in real time until text appears on the page, or inside selector's text when given; timeout rejects.",json!({"text":{"type":"string"},"selector":{"type":"string"}}),json!(["text"])),
        ("wait_for_element_stable","Wait until selector's live-layout geometry is unchanged for stable_ms (default 100); timeout rejects.",json!({"selector":{"type":"string"},"stable_ms":{"type":"integer","minimum":1,"maximum":MAX_COMMAND_MS,"default":100}}),json!(["selector"])),
    ] {
        let mut properties=address.clone();
        properties.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    }
    // ===== end wait_for (#567) =====
    // ===== scan_affordances (#560) =====
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "scan_affordances")
    {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("scan_affordances properties");
        properties.insert(
            "view".into(),
            json!({"type":"string","enum":["all","forms","controls","widgets","links"],"default":"all","description":"Which groups to return."}),
        );
        properties.insert(
            "include_handlers".into(),
            json!({"type":"boolean","default":false,"description":"Add each element's live listeners (event types, counts, capture/passive, source). Live tier only."}),
        );
        properties.insert(
            "include_geometry".into(),
            json!({"type":"boolean","default":false,"description":"Add live-layout geometry (rect + visibility) per element. Live tier only."}),
        );
        properties.insert(
            "max_items".into(),
            json!({"type":"integer","minimum":1,"maximum":2000,"default":200,"description":"Cap on affordance entries (document order); total/returned/truncated are always reported."}),
        );
        properties.insert(
            "max_bytes".into(),
            json!({"type":"integer","minimum":1,"maximum":4194304,"default":262144,"description":"Cap on the serialized payload; trailing entries are dropped to fit."}),
        );
    }
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "element_handlers")
    {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("element_handlers properties");
        properties.insert(
            "selector".into(),
            json!({"type":"string","description":"CSS selector for the element whose listeners to list."}),
        );
    }
    // ===== end scan_affordances (#560) =====
    // ===== mcp native mouse (#539) =====
    crate::retained_mouse::schemas(list, &address);
    // ===== end mcp native mouse (#539) =====
    // ===== frame_map (#563) =====
    for tool in list.iter_mut().filter(|tool| tool["name"] == "frame_map") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("frame_map properties");
        properties.insert(
            "max_depth".into(),
            json!({"type":"integer","minimum":1,"maximum":64,"default":16,"description":"Maximum browsing-context depth to descend into same-origin frame content."}),
        );
        properties.insert(
            "classify_overrides".into(),
            json!({"type":"object","additionalProperties":{"type":"string"},"description":"Host-suffix → category overrides, checked before the built-in ad/tracker/embed table."}),
        );
        let description = tool["description"].as_str().unwrap_or_default();
        tool["description"] = json!(format!(
            "{description} Returns {{page_url,page_origin,frame_count,loaded_count,depth,frames:[{{path,depth,name,src,src_attr,origin,same_origin,sandbox,allow,allowfullscreen,loading,width,height,rect:{{x,y,width,height}},visible,occluded,loaded,content_accessible,classification,children:[…]}}]}}."
        ));
    }
    // ===== end frame_map (#563) =====
    // ===== mcp collection (#550) =====
    for tool in list.iter_mut().filter(|tool| tool["name"] == "collect") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("collect properties");
        properties.insert(
            "item_selector".into(),
            json!({"type":"string","minLength":1,"description":"CSS selector for the items to collect (read each read)."}),
        );
        properties.insert(
            "key".into(),
            json!({"type":"object","description":"Deduplication key. Default: trimmed text.","properties":{"source":{"enum":["text","html","attr"]},"attr":{"type":"string","minLength":1,"description":"Attribute name when source is \"attr\"; falls back to text when the element lacks it."}},"required":["source"],"additionalProperties":false}),
        );
        properties.insert(
            "advance".into(),
            json!({"type":"object","description":"How to reveal more items. Default: scroll by 600px.","oneOf":[{"properties":{"mode":{"const":"scroll"},"delta_y":{"type":"number","exclusiveMinimum":0,"description":"Vertical wheel delta per step (default 600)."}},"required":["mode"],"additionalProperties":false},{"properties":{"mode":{"const":"paginate"},"selector":{"type":"string","minLength":1,"description":"Next/more control; absence or a disabled control ends collection."}},"required":["mode","selector"],"additionalProperties":false}]}),
        );
        properties.insert(
            "max_items".into(),
            json!({"type":"integer","minimum":1,"maximum":5000,"default":200,"description":"Cap on NEW items this call; reaching it stops with a resumable cursor."}),
        );
        properties.insert(
            "max_steps".into(),
            json!({"type":"integer","minimum":0,"maximum":1000,"default":50,"description":"Cap on advance steps across the whole collection (carried by the cursor)."}),
        );
        properties.insert(
            "max_ms".into(),
            json!({"type":"integer","minimum":1,"maximum":60000,"default":10000,"description":"Wall-clock budget for this call in milliseconds."}),
        );
        properties.insert(
            "cursor".into(),
            json!({"type":"string","description":"Opaque continuation from a previous call; resumes on the same Page."}),
        );
        tool["inputSchema"]["additionalProperties"] = json!(false);
    }
    // ===== end mcp collection (#550) =====
    // ===== ad_refresh_watch (#579) =====
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "ad_refresh_watch")
    {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("ad_refresh_watch properties");
        properties.insert(
            "interval_ms".into(),
            json!({"type":"integer","minimum":1,"maximum":10000,"default":100,"description":"Delay between frame-tree samples in milliseconds; the owner keeps polling the page across it."}),
        );
        properties.insert(
            "max_samples".into(),
            json!({"type":"integer","minimum":2,"maximum":1000,"default":20,"description":"Cap on frame-tree samples; at least two are needed to diff."}),
        );
        properties.insert(
            "max_ms".into(),
            json!({"type":"integer","minimum":1,"maximum":60000,"default":10000,"description":"Wall-clock budget for the whole watch in milliseconds."}),
        );
        tool["inputSchema"]["additionalProperties"] = json!(false);
    }
    // ===== end ad_refresh_watch (#579) =====
    // ===== set_of_mark_screenshot (#561) =====
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "set_of_mark_screenshot")
    {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("set_of_mark_screenshot properties");
        properties.insert(
            "view".into(),
            json!({"type":"string","enum":["affordances","forms","all"],"default":"affordances","description":"Which actionable elements to mark: affordances/all (the full set) or forms (form controls + submission points)."}),
        );
        properties.insert(
            "full_page".into(),
            json!({"type":"boolean","default":false,"description":"Capture the full content height instead of the viewport; boxes below the fold then render too."}),
        );
        properties.insert(
            "max_marks".into(),
            json!({"type":"integer","minimum":1,"maximum":200,"default":50,"description":"Cap on how many elements get a numbered box; count/truncated are always reported."}),
        );
    }
    // ===== end set_of_mark_screenshot (#561) =====
    // ===== mcp keyboard+gestures (#543) =====
    crate::retained_keyboard::schemas(list);
    // ===== end mcp keyboard+gestures (#543) =====
    // ===== workflows (#549) =====
    for tool in list.iter_mut().filter(|tool| tool["name"] == "workflow") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("workflow properties");
        properties.insert(
            "steps".into(),
            json!({
                "type":"array","minItems":1,"maxItems":50,
                "description":"Ordered steps; each runs a composable retained tool in turn.",
                "items":{
                    "type":"object","required":["tool"],
                    "properties":{
                        "tool":{"type":"string","description":"A composable retained tool (navigation, wait, read/extraction, form-value setter, or mutating action)."},
                        "args":{"type":"object","description":"Arguments passed to the tool (session_name is not allowed here)."},
                        "label":{"type":"string","description":"Optional human label echoed in the receipt."},
                        "approve":{"type":"boolean","default":false,"description":"Approve this one non-idempotent step."},
                        "expect":{
                            "type":"object",
                            "description":"Declared postcondition checked after the step: url_contains, or selector + present.",
                            "properties":{
                                "url_contains":{"type":"string"},
                                "selector":{"type":"string"},
                                "present":{"type":"boolean","default":true}
                            }
                        }
                    }
                }
            }),
        );
        properties.insert(
            "approve_side_effects".into(),
            json!({"type":"boolean","default":false,"description":"Approve every non-idempotent step in the run at once."}),
        );
        properties.insert(
            "deadline_ms".into(),
            json!({"type":"integer","minimum":1,"maximum":600000,"description":"Total wall-clock budget; steps not reached before it elapses are cancelled."}),
        );
        properties.insert(
            "max_bytes".into(),
            json!({"type":"integer","minimum":1,"maximum":4194304,"default":262144,"description":"Cap on the serialized response; largest per-step results are shed (newest first) to fit."}),
        );
    }
    // ===== end workflows (#549) =====
    // ===== form plans (#548) =====
    crate::form_plans::schemas(list);
    // ===== end form plans (#548) =====
    crate::retained_schemas::extend(list);
}

fn input_target(args: &Value) -> Result<Value, String> {
    if let Some(handle) = args.get("handle") {
        return Ok(
            json!({"handle":handle.as_u64().filter(|id|*id>0 && *id<=u32::MAX as u64).ok_or("handle must be a positive native control token")?}),
        );
    }
    Ok(json!(required(args, "selector")?))
}

fn paint_projection(html: &str, controls: &Value) -> Result<(String, Vec<usize>), String> {
    let records = controls.as_array().ok_or("Invalid native paint controls")?;
    let mut tree = Tree::parse(html);
    let nodes = tree
        .query_selector_all("input,textarea,select")
        .iter()
        .copied()
        .collect::<Vec<_>>();
    if records.len() != nodes.len() {
        return Err("Native paint controls do not match document snapshot".into());
    }
    let mut indeterminate = Vec::new();
    let mut input_index = 0;
    for (node, state) in nodes.into_iter().zip(records) {
        let value = state["value"]
            .as_str()
            .ok_or("Missing native control value")?;
        match tree.tag_name(node).unwrap_or_default().as_str() {
            "INPUT" => {
                tree.set_attribute(node, "value", value);
                view::set_checked(
                    &mut tree,
                    node,
                    state["checked"]
                        .as_bool()
                        .ok_or("Missing native checked state")?,
                );
                if state["indeterminate"] == true {
                    indeterminate.push(input_index);
                }
                input_index += 1;
            }
            "TEXTAREA" => tree.set_text_content(node, value),
            _ => {
                view::select_option(&mut tree, node, value);
            }
        }
    }
    Ok((serialize_doc(&tree), indeterminate))
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn pacing_budget_covers_cadence_and_per_event_execution() {
        // A keyboard `type` with cadence contributes per-character pacing and one
        // re-entrant event per character; the command budget must grow to cover both.
        let steps =
            json!([{"keyboard":{"op":"type","text":"horse","hold_ms":40,"interval_ms":90}}]);
        let (pacing, events) = plan_pacing_and_events(&steps);
        assert_eq!(pacing, 5 * (40 + 90));
        assert_eq!(events, 5);
        let args = with_pacing_budget(&json!({}), &steps);
        assert_eq!(
            args["timeout_ms"].as_u64().unwrap(),
            5_000 + pacing + events * PER_EVENT_BUDGET_MS
        );

        // A click contributes its hold delay and one event.
        let click = json!([{"action":"click","x":1.0,"y":2.0,"delay_ms":5}]);
        assert_eq!(plan_pacing_and_events(&click), (5, 1));

        // A bare wait only paces; it is not a re-entrant event.
        assert_eq!(plan_pacing_and_events(&json!([{"wait":200}])), (200, 0));

        // A plan with neither pacing nor events leaves the args untouched.
        let read = json!([{"read":"all"}]);
        assert_eq!(plan_pacing_and_events(&read), (0, 0));
        assert_eq!(
            with_pacing_budget(&json!({"timeout_ms":1234}), &read)["timeout_ms"],
            1234
        );

        // The budget never exceeds the command ceiling.
        let huge = json!([{"keyboard":{"op":"type","text":"x".repeat(10_000),"hold_ms":500,"interval_ms":500}}]);
        assert_eq!(
            with_pacing_budget(&json!({}), &huge)["timeout_ms"]
                .as_u64()
                .unwrap(),
            crate::retained::MAX_COMMAND_MS
        );
    }

    #[test]
    fn validates_cursor_bounds_and_native_handle_domain() {
        assert_eq!(
            crate::retained_cursor::parse(&json!({}), [10.0, 20.0]).unwrap(),
            None
        );
        assert_eq!(
            crate::retained_cursor::parse(
                &json!({"initial_cursor":{"x":0.5,"y":19.5}}),
                [10.0, 20.0]
            )
            .unwrap()
            .unwrap()
            .resolve([10.0, 20.0])
            .unwrap(),
            [0.5, 19.5]
        );
        for cursor in [
            json!({"x":null,"y":0}),
            json!({"x":0,"y":null}),
            json!({"x":-1,"y":0}),
            json!({"x":0,"y":-1}),
            json!({"x":10,"y":0}),
            json!({"x":0,"y":20}),
        ] {
            assert!(
                crate::retained_cursor::parse(&json!({"initial_cursor":cursor}), [10.0, 20.0])
                    .is_err()
            );
        }
        for handle in [
            json!(0),
            json!(u64::from(u32::MAX) + 1),
            json!(-1),
            json!("bad"),
        ] {
            assert!(input_target(&json!({"handle":handle})).is_err());
        }
        assert_eq!(
            input_target(&json!({"handle":1})).unwrap(),
            json!({"handle":1})
        );
        assert_eq!(
            input_target(&json!({"handle":u32::MAX})).unwrap(),
            json!({"handle":u32::MAX})
        );
        assert!(timeout(&json!({"timeout_ms":"soon"})).is_err());
        assert!(address(&json!({"document_generation":-1})).is_err());
    }

    #[tokio::test]
    async fn blank_creation_validation_waits_and_static_state_remain_explicit() {
        let mut session = Session::new();
        session.refresh_live_state().await.unwrap();
        assert!(session
            .live_command(&json!({}), LiveCommand::List)
            .await
            .is_err());
        let blank = call_tool(&mut session, "create_page", &json!({}))
            .await
            .unwrap();
        assert_eq!(blank["url"], "about:blank");
        let latest = call_tool(&mut session, "latest_dom", &json!({}))
            .await
            .unwrap();
        assert!(latest.as_str().unwrap().contains("<body>"));
        let history = call_tool(&mut session, "dom_history", &json!({}))
            .await
            .unwrap();
        assert!(history.is_array());
        assert!(call_tool(&mut session, "unknown_live_tool", &json!({}))
            .await
            .is_err());
        assert!(call_tool(&mut session, "create_page", &json!({}))
            .await
            .unwrap_err()
            .contains("already exists"));
        for (name, args) in [
            (
                "wait_for_selector",
                json!({"selector":"body","state":"unknown"}),
            ),
            ("wait_for_load_state", json!({"state":"unknown"})),
            ("wait_for_url", json!({})),
            ("fill_many", json!({"values":{"input":42}})),
        ] {
            assert!(call_tool(&mut session, name, &args).await.is_err());
        }
        call_tool(
            &mut session,
            "wait_for_load_state",
            &json!({"state":"domcontentloaded","timeout_ms":1000}),
        )
        .await
        .unwrap();
        call_tool(
            &mut session,
            "wait_for_load_state",
            &json!({"state":"load","timeout_ms":1000}),
        )
        .await
        .unwrap();
        let start = std::time::Instant::now();
        call_tool(
            &mut session,
            "wait_for_load_state",
            &json!({"state":"networkidle","timeout_ms":1500}),
        )
        .await
        .unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(490));
        call_tool(&mut session, "clear_dom_history", &json!({}))
            .await
            .unwrap();
        assert!(session.dom_history.is_empty());
        assert!(session.live.is_some());
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
        assert!(session.live.is_none());
        assert!(session.live_paint_html.is_none());
    }

    // ===== wait_for (#567) =====
    #[tokio::test]
    async fn wait_for_text_and_element_stable_observe_live_state_and_time_out() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://retained.test/","html":"<main><p id=\"msg\">loading</p></main>"}),
        )
        .await
        .unwrap();
        // The target text is injected a tick later, so the wait must observe live.
        call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"setTimeout(()=>document.getElementById('msg').textContent='ready now',40);true"}),
        )
        .await
        .unwrap();
        call_tool(
            &mut session,
            "wait_for_text",
            &json!({"text":"ready now","timeout_ms":2000}),
        )
        .await
        .unwrap();
        // Selector-scoped variant resolves against the now-updated node.
        call_tool(
            &mut session,
            "wait_for_text",
            &json!({"text":"ready","selector":"#msg","timeout_ms":2000}),
        )
        .await
        .unwrap();
        let error = call_tool(
            &mut session,
            "wait_for_text",
            &json!({"text":"never-appears","timeout_ms":30}),
        )
        .await
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        // A static element's box settles within an explicit dwell.
        call_tool(
            &mut session,
            "wait_for_element_stable",
            &json!({"selector":"#msg","stable_ms":20,"timeout_ms":2000}),
        )
        .await
        .unwrap();
        // Default dwell (stable_ms omitted) also settles for a static element.
        call_tool(
            &mut session,
            "wait_for_element_stable",
            &json!({"selector":"#msg","timeout_ms":2000}),
        )
        .await
        .unwrap();
        // A selector that never matches yields null geometry forever, so it times out.
        let error = call_tool(
            &mut session,
            "wait_for_element_stable",
            &json!({"selector":"#absent","stable_ms":20,"timeout_ms":40}),
        )
        .await
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        // Argument validation for both tools.
        assert!(call_tool(&mut session, "wait_for_text", &json!({}))
            .await
            .is_err());
        assert!(
            call_tool(&mut session, "wait_for_element_stable", &json!({}))
                .await
                .is_err()
        );
        for stable in [json!(0), json!("soon"), json!(999_999_999u64)] {
            assert!(call_tool(
                &mut session,
                "wait_for_element_stable",
                &json!({"selector":"#msg","stable_ms":stable}),
            )
            .await
            .is_err());
        }
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
    // ===== end wait_for (#567) =====

    #[test]
    fn strict_live_schemas_include_named_session_routing() {
        let listing = tools();
        for name in [
            "create_page",
            "select_target",
            "close_session",
            "clear_dom_history",
            "keyboard_press",
            "wait_for_selector",
            "wait_for_url",
            "wait_for_load_state",
        ] {
            let tool = listing["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert_eq!(
                tool["inputSchema"]["properties"]["session_name"]["type"], "string",
                "{name}"
            );
            assert_eq!(
                tool["inputSchema"]["properties"]["timeout_ms"]["maximum"],
                MAX_COMMAND_MS
            );
        }
    }
    #[test]
    fn live_snapshot_history_limits_leave_previous_paint_unchanged() {
        let mut session = Session::new();
        let snapshot = json!({"html":"<p>next</p>","url":"https://owned.test/",
            "cookies":"[]","_canvas_frames":"{}","_paint_controls":[]});
        session.live_paint_html = Some("old paint".into());
        session.dom_history = vec!["old".into(); 256];
        assert!(session
            .accept_live_snapshot(&snapshot)
            .unwrap_err()
            .contains("256 snapshots"));
        assert_eq!(session.live_paint_html.as_deref(), Some("old paint"));
        session.dom_history = vec!["x".repeat(32 * 1024 * 1024)];
        assert!(session
            .accept_live_snapshot(&snapshot)
            .unwrap_err()
            .contains("32 MiB"));
        assert_eq!(session.live_paint_html.as_deref(), Some("old paint"));
        session.dom_history.clear();
        session.accept_live_snapshot(&snapshot).unwrap();
        assert_eq!(session.dom_history.len(), 1);
        assert!(session.live_paint_html.as_ref().unwrap().contains("next"));
    }

    #[test]
    fn paint_projection_checks_native_shape_and_preserves_live_indeterminate_state() {
        assert!(paint_projection("<input>", &json!([]))
            .unwrap_err()
            .contains("match"));
        assert!(paint_projection("", &Value::Null).is_err());
        assert!(paint_projection("<input>", &json!([{}])).is_err());
        assert!(paint_projection("<input>", &json!([{"value":"x"}])).is_err());
        let (html, indices) = paint_projection(
            "<textarea>old</textarea><input type=checkbox>",
            &json!([{"value":"new"},{"value":"on","checked":true,"indeterminate":true}]),
        )
        .unwrap();
        assert!(html.contains("new"));
        assert!(html.contains("checked"));
        assert_eq!(indices, vec![0]);
    }
    #[test]
    fn snapshot_schemas_admit_named_session_routing() {
        let listing = tools();
        for name in ["snapshot", "snapshot_diff", "snapshot_compare"] {
            let tool = listing["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert_eq!(
                tool["inputSchema"]["properties"]["session_name"]["type"], "string",
                "{name}"
            );
        }
    }
    #[tokio::test]
    async fn oversized_create_html_rejects_before_replacing_static_state() {
        let mut session = Session::new();
        session.load("https://before.test/", "<p>before</p>");
        let before = serialize_doc(session.tree.as_ref().unwrap());
        let error = call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://after.test/", "html":"x".repeat(crate::retained::MAX_HTML+1)}),
        )
        .await
        .unwrap_err();
        assert!(error.contains("16 MiB"));
        assert_eq!(session.url, "https://before.test/");
        assert_eq!(serialize_doc(session.tree.as_ref().unwrap()), before);
        assert!(session.live.is_none());
    }

    // ===== mcp native mouse (#539) =====
    const MOUSE_APP: &str = "<div id=src draggable=true style='position:absolute;left:0;top:0;width:80px;height:80px'></div><div id=dst style='position:absolute;left:160px;top:0;width:80px;height:80px'></div><script>window.log=[];for(const t of['pointerdown','pointerup','pointermove','wheel'])document.addEventListener(t,e=>log.push(t),{passive:true});window.drops=[];dst.addEventListener('dragover',e=>e.preventDefault());dst.addEventListener('drop',e=>drops.push(e.dataTransfer.getData('text/plain')))</script>";

    async fn read_json(session: &mut Session, script: &str) -> Value {
        call_tool(session, "evaluate", &json!({ "script": script }))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn mouse_drag_tools_route_through_the_retained_native_device() {
        let mut session = Session::new();
        // Static sessions have no trusted device: every mouse tool rejects actionably.
        for name in ["mouse", "mouse_actions", "drag"] {
            let error = call_tool(&mut session, name, &json!({"action":"down","source":"#x"}))
                .await
                .unwrap_err();
            assert!(error.contains("create_page first"), "{name}: {error}");
        }
        call_tool(&mut session, "create_page", &json!({ "html": MOUSE_APP }))
            .await
            .unwrap();
        let moved = call_tool(
            &mut session,
            "mouse",
            &json!({"action":"move","x":10,"y":10}),
        )
        .await
        .unwrap();
        // The receipt is the owner-addressed live snapshot, never guest JSON.
        assert!(moved["target"].as_str().unwrap().starts_with("page-"));
        assert!(moved.get("cookies").is_none());
        call_tool(
            &mut session,
            "mouse_actions",
            &json!({"actions":[{"action":"down"},{"action":"up"},{"action":"wheel","delta_x":0,"delta_y":40}]}),
        )
        .await
        .unwrap();
        let log = read_json(&mut session, "window.log").await;
        let kinds = log
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry.as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(kinds.contains(&"pointerdown"));
        assert!(kinds.contains(&"pointerup"));
        assert!(kinds.contains(&"wheel"));
        call_tool(
            &mut session,
            "drag",
            &json!({"source":"#src","destination":"#dst","data":[{"type":"text/plain","value":"carried"}]}),
        )
        .await
        .unwrap();
        assert_eq!(
            read_json(&mut session, "window.drops").await,
            json!(["carried"])
        );
        // Admission errors dispatch no input and surface before the native device.
        assert!(
            call_tool(&mut session, "mouse", &json!({"action":"move","x":1}))
                .await
                .is_err()
        );
        assert!(
            call_tool(&mut session, "drag", &json!({"destination":"#dst"}))
                .await
                .is_err()
        );
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[test]
    fn native_mouse_tools_are_listed_with_strict_schemas() {
        let listing = tools();
        let tools = listing["tools"].as_array().unwrap();
        for name in ["mouse", "mouse_actions", "drag"] {
            let tool = tools
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert_eq!(
                tool["inputSchema"]["properties"]["session_name"]["type"],
                "string"
            );
            assert_eq!(
                tool["inputSchema"]["properties"]["timeout_ms"]["maximum"],
                MAX_COMMAND_MS
            );
        }
    }
    // ===== end mcp native mouse (#539) =====

    // ===== frame addressability (#564) =====
    #[test]
    fn projected_frame_rejects_malformed_snapshots_and_round_trips_main_state() {
        // Each fallible step surfaces its own error before anything is swapped.
        assert!(ProjectedFrame::enter(&mut Session::new(), &json!({}))
            .err()
            .unwrap()
            .contains("missing HTML"));
        assert!(
            ProjectedFrame::enter(&mut Session::new(), &json!({"html":"<p>x</p>"}))
                .err()
                .unwrap()
                .contains("canvas frames")
        );
        assert!(ProjectedFrame::enter(
            &mut Session::new(),
            &json!({"html":"<input>","_canvas_frames":"{}","_paint_controls":[]})
        )
        .err()
        .unwrap()
        .contains("match"));
        assert!(ProjectedFrame::enter(
            &mut Session::new(),
            &json!({"html":"<p>x</p>","_canvas_frames":"{}","_paint_controls":[]})
        )
        .err()
        .unwrap()
        .contains("missing URL"));

        // A successful enter swaps the read state onto the child document and
        // restore puts the borrowed main-frame state back verbatim.
        let mut session = Session::new();
        session.load("https://main.test/", "<p>main</p>");
        session.live_paint_html = Some("main-paint".into());
        session.indeterminate_input_indices = vec![9];
        let snapshot = json!({
            "html":"<p>child</p>","url":"https://child.test/",
            "_canvas_frames":"{}","_paint_controls":[]
        });
        let saved = ProjectedFrame::enter(&mut session, &snapshot).unwrap();
        assert_eq!(session.url, "https://child.test/");
        assert!(serialize_doc(session.tree.as_ref().unwrap()).contains("child"));
        assert!(session.live_paint_html.as_ref().unwrap().contains("child"));
        assert!(session.indeterminate_input_indices.is_empty());
        saved.restore(&mut session);
        assert_eq!(session.url, "https://main.test/");
        assert!(serialize_doc(session.tree.as_ref().unwrap()).contains("main"));
        assert_eq!(session.live_paint_html.as_deref(), Some("main-paint"));
        assert_eq!(session.indeterminate_input_indices, vec![9]);
    }

    const FRAME_APP: &str = r#"<main><h1>Parent page</h1><a href="/parent">parent link</a></main>
<iframe srcdoc="<main><h2>First child</h2><a href='/child-a'>child-a link</a><input name=who></main>"></iframe>
<iframe srcdoc="<main><h2>Second child</h2></main>"></iframe>"#;

    async fn frame_children(session: &mut Session) -> Vec<Value> {
        let opened = call_tool(
            session,
            "create_page",
            &json!({"url":"https://host.test/","html":FRAME_APP}),
        )
        .await
        .unwrap();
        opened["targets"][0]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|frame| frame["main"] == false)
            .cloned()
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn frame_reads_route_through_the_addressed_child_without_disturbing_main() {
        let mut session = Session::new();
        let children = frame_children(&mut session).await;
        assert_eq!(children.len(), 2);
        let first = children[0]["id"].as_str().unwrap().to_owned();

        // html + markdown + text read the addressed child, never the parent.
        let html = call_tool(&mut session, "html", &json!({"frame":first}))
            .await
            .unwrap();
        assert!(html.as_str().unwrap().contains("First child"));
        assert!(!html.as_str().unwrap().contains("Parent page"));
        let markdown = call_tool(&mut session, "markdown", &json!({"frame":first}))
            .await
            .unwrap();
        assert!(markdown.as_str().unwrap().contains("First child"));

        // extract and the combined snapshot (no `view`) reflect the child doc.
        let extract = call_tool(
            &mut session,
            "extract",
            &json!({"frame":first,"schema":{"heading":{"selector":"h2"}}}),
        )
        .await
        .unwrap();
        assert_eq!(extract["heading"], json!("First child"));
        let snapshot = call_tool(&mut session, "snapshot", &json!({"frame":first}))
            .await
            .unwrap();
        let snapshot_text = serde_json::to_string(&snapshot).unwrap();
        assert!(snapshot_text.contains("child-a"));
        assert!(!snapshot_text.contains("parent link"));

        // screenshot rasters the child paint; the history-index combo is refused.
        let shot = call_tool(
            &mut session,
            "screenshot",
            &json!({"frame":first,"width":40,"height":40}),
        )
        .await
        .unwrap();
        assert_eq!(shot["format"], "png");
        assert!(call_tool(
            &mut session,
            "screenshot",
            &json!({"frame":first,"snapshot":0})
        )
        .await
        .unwrap_err()
        .contains("history index"));

        // An unknown frame id rejects honestly; a read whose args are invalid still
        // restores the borrowed main state before returning the error.
        assert!(
            call_tool(&mut session, "html", &json!({"frame":"frame-missing"}))
                .await
                .is_err()
        );
        assert!(call_tool(
            &mut session,
            "get_attribute",
            &json!({"frame":first,"selector":"input"})
        )
        .await
        .unwrap_err()
        .contains("name"));

        // The selected page is untouched: a frame-less read still sees the parent.
        let main = call_tool(&mut session, "html", &json!({})).await.unwrap();
        assert!(main.as_str().unwrap().contains("Parent page"));
        assert_eq!(session.url, "https://host.test/");
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
    // ===== end frame addressability (#564) =====
}

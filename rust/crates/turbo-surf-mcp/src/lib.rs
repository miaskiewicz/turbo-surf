//! turbo-surf MCP server core (port of `mcp/`) — a stateful agent session over
//! a current page `Tree`, exposed via stdio JSON-RPC 2.0. No Node, no SDK: the
//! JSON-RPC envelope is hand-rolled (`initialize` / `tools/list` / `tools/call`).
//!
//! `goto` fetches + parses into the session; the read tools (markdown / text /
//! html / links / interactive_elements / accessibility_tree / aria_snapshot /
//! extract / hydration_state / query / get_by / detect) run over that `Tree`.
//! Action tools (click/fill/submit) need the navigation state machine and land
//! with the tier-2 `Page` wiring.

mod auto_crawl;
mod auto_mode;
mod background_tasks;
mod sidecar_runtime;
mod sidecar_tools;
mod strategy_probe;
mod strategy_profile;
mod strategy_tools;
mod task_access;
pub use task_access::TaskAccess;
mod clipboard_tools;
mod crawl_tools;
mod event_access;
mod event_hub;
mod event_tools;
mod init_scripts;
mod input_tools;
mod layer_stack_tools;
mod opening_control;
mod target_address;
mod target_tools;
mod timezone_tools;
pub use opening_control::OpeningAccess;
mod network_tools;
mod visual_diff;
pub use event_access::EventAccess;
pub use event_hub::EventHub;

pub mod checkpoints;
mod named_sessions;
mod network_config;
mod output_policy;
mod output_sources;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use turbo_dom_parser::rtdom::serialize::serialize_inner;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::Tree;
use turbo_dom_raster as raster;
use turbo_surf_core::challenge::{self, ChallengeSolver, SolveContext};
use turbo_surf_core::consent;
use turbo_surf_core::cookies::CookieJar;
use turbo_surf_core::crawl::{crawl as run_crawl, CrawlOptions};
use turbo_surf_core::fingerprint;
use turbo_surf_core::net::{fetch_bytes, fetch_html, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};
use turbo_surf_core::robots::{RobotsCache, RobotsFetcher};
use turbo_surf_page::{batch as batch_urls, favicon, TurboNavigator};
use turbo_surf_view as view;
use view::{Field, FieldType, QueryType, TextMode};

mod a11y_audit;
mod annotated_screenshot;
mod artifact_tools;
mod artifacts;
mod downloads;
mod file_payloads;
pub use artifacts::{
    sanitize_artifact_name, ArtifactDescriptor, SessionArtifact, MAX_ARTIFACT_BYTES,
    MAX_ARTIFACT_TOTAL_BYTES,
};
mod capture_tools;
pub mod dialog_tools;
mod element_inspect;
mod enid;
mod locator_tools;
mod performance_tools;
mod snapshot_hints;
mod wait_tools;
// ===== ad_refresh_watch (#579) =====
mod ad_refresh_watch;
// ===== end ad_refresh_watch (#579) =====
// ===== mcp collection (#550) =====
mod collect;
// ===== end mcp collection (#550) =====
// ===== extraction contract (#553) =====
mod extract_contract;
// ===== end extraction contract (#553) =====
// ===== form plans (#548) =====
mod form_plans;
// ===== end form plans (#548) =====
// ===== frame_map (#563) =====
mod frame_map;
// ===== end frame_map (#563) =====
mod human_input;
// ===== list_scripts (#562) =====
mod list_scripts;
// ===== end list_scripts (#562) =====
// ===== network_inventory (#565) =====
mod network_inventory;
// ===== end network_inventory (#565) =====
mod render_policy;
mod retained;
mod retained_cursor;
// ===== mcp keyboard+gestures (#543) =====
mod retained_keyboard;
// ===== end mcp keyboard+gestures (#543) =====
// ===== mcp native mouse (#539) =====
mod retained_mouse;
// ===== end mcp native mouse (#539) =====
mod retained_schemas;
mod retained_tools;
mod root_navigation;
// ===== scan_affordances (#560) =====
mod scan_affordances;
// ===== end scan_affordances (#560) =====
// ===== set_of_mark_screenshot (#561) =====
mod set_of_mark;
mod set_of_mark_overlay;
// ===== end set_of_mark_screenshot (#561) =====
mod snapshot_dom;
mod snapshot_pixels;
mod snapshot_shape;
mod snapshot_tools;
mod snapshot_views;
// ===== storage_inspect (#566) =====
mod storage_dispatch;
mod storage_inspect;
mod storage_tools;
// ===== end storage_inspect (#566) =====
// ===== workflows (#549) =====
mod workflows;
// ===== end workflows (#549) =====
// ===== compact tool profile + guidance (#552) =====
mod tool_profile;
// ===== end compact tool profile (#552) =====
use enid::{EnidCache, EnidCookie};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// --- native-google SERP diagnostics (env-gated) ------------------------------
// `TURBO_SURF_TRACE` (any non-empty, non-"0" value) turns on single-line `serp:`
// diagnostics on stderr for the native google path: the cache-vs-mint decision, the
// native response shape (status / final_url / body_len), the enablejs-shell verdict
// (which marker was/wasn't found + a body prefix), the re-mint retry, and the /sorry
// outcome — all otherwise observable only through the final `Err` string. Off by
// default; one cached env read when off, zero formatting cost.
fn serp_trace_on() -> bool {
    #[cfg(test)]
    if FORCE_TRACE.with(std::cell::Cell::get) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("TURBO_SURF_TRACE")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
    })
}

// Tests turn tracing on for their own thread (the process-wide env read is cached).
#[cfg(test)]
thread_local! {
    static FORCE_TRACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

macro_rules! strace {
    ($($arg:tt)*) => {
        if $crate::serp_trace_on() {
            eprintln!("serp: {}", format_args!($($arg)*));
        }
    };
}

/// Comma-joined cookie names (diagnostics; values are secrets, never logged).
fn cookie_names(cookies: &[EnidCookie]) -> String {
    cookies
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// A one-line, newline-flattened prefix of a page body (diagnostics only).
fn body_prefix(html: &str) -> String {
    html.chars()
        .take(160)
        .collect::<String>()
        .replace(['\n', '\r'], " ")
}

/// Which SERP marker `is_enablejs_shell` matched on (diagnostics for a real SERP).
fn serp_marker(html: &str) -> &'static str {
    if html.contains("id=\"rso\"") {
        "id=rso"
    } else {
        "<h3>"
    }
}

// --- generic human-interaction driver (the `human_interact` MCP tool) ----------

enum RenderProgram<'a> {
    Document {
        deadline: tokio::time::Instant,
    },
    Script {
        source: &'a str,
        await_final: bool,
    },
    Human {
        steps: &'a Value,
        options: &'a Value,
        deadline: tokio::time::Instant,
    },
}

impl RenderProgram<'_> {
    fn deadline(&self) -> Option<tokio::time::Instant> {
        match self {
            Self::Human { deadline, .. } | Self::Document { deadline } => Some(*deadline),
            Self::Script { .. } => None,
        }
    }

    async fn run(&self, page: &mut turbo_surf_render::PageSession) -> Result<(), String> {
        let (source, await_final) = match self {
            Self::Document { .. } => return Ok(()),
            Self::Human {
                steps,
                options,
                deadline,
            } => return human_input::run(page, steps, options, *deadline).await,
            Self::Script {
                source,
                await_final,
            } => (source, await_final),
        };
        let mut programs = source
            .split(turbo_surf_render::SCRIPT_BOUNDARY)
            .filter(|program| !program.trim().is_empty())
            .peekable();
        while let Some(program) = programs.next() {
            if *await_final && programs.peek().is_none() {
                page.eval_expression(program).await?;
            } else {
                page.eval(program).await?;
            }
        }
        Ok(())
    }
}

/// Saved interaction routines (named step-lists with `{param}` placeholders), e.g. `google-serp`.
fn interaction_routines() -> &'static Value {
    static R: OnceLock<Value> = OnceLock::new();
    R.get_or_init(|| {
        serde_json::from_str(include_str!("interaction-routines.json")).unwrap_or(Value::Null)
    })
}

/// Recursively replace whole-string `{param}` values from `params` (a JSON object).
fn substitute_params(v: &mut Value, params: &Value) {
    match v {
        Value::String(s) => {
            if let Some(inner) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
                if let Some(rep) = params.get(inner).and_then(Value::as_str) {
                    *s = rep.to_string();
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| substitute_params(x, params)),
        Value::Object(o) => o.values_mut().for_each(|x| substitute_params(x, params)),
        _ => {}
    }
}

/// First whole-string `{param}` value that survived substitution (an omitted/misspelled param).
/// Typing a literal `{query}` into a search box would be a silent, absurd failure, so callers
/// treat any survivor as an error.
fn unresolved_placeholder(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => s
            .strip_prefix('{')
            .and_then(|x| x.strip_suffix('}'))
            .filter(|inner| !inner.is_empty() && !inner.contains('{') && !inner.contains('}'))
            .map(|_| s.clone()),
        Value::Array(a) => a.iter().find_map(unresolved_placeholder),
        Value::Object(o) => o.values().find_map(unresolved_placeholder),
        _ => None,
    }
}

/// Resolve the step list + routine-level opts from `human_interact` args: either an inline
/// `steps` array, or a named `routine` (with `params` substituted).
fn resolve_interaction_steps(args: &Value) -> Result<(Value, Value), String> {
    if let Some(name) = args.get("routine").and_then(Value::as_str) {
        let r = interaction_routines()
            .get(name)
            .ok_or_else(|| format!("unknown interaction routine '{name}'"))?;
        let mut steps = r.get("steps").cloned().ok_or("routine has no 'steps'")?;
        substitute_params(&mut steps, args.get("params").unwrap_or(&Value::Null));
        if let Some(ph) = unresolved_placeholder(&steps) {
            return Err(format!(
                "routine '{name}' has unresolved placeholder {ph} — pass it in 'params'"
            ));
        }
        let mut opts = serde_json::Map::new();
        for k in ["startDelay", "startJitter", "timeout_ms"] {
            if let Some(v) = r.get(k) {
                opts.insert(k.to_string(), v.clone());
            }
        }
        return Ok((steps, Value::Object(opts)));
    }
    let steps = args
        .get("steps")
        .cloned()
        .ok_or("human_interact needs 'steps' (array) or 'routine' (name)")?;
    if !steps.is_array() {
        return Err("'steps' must be an array".into());
    }
    Ok((steps, Value::Null))
}

/// One agent session: the current page URL + parsed tree + nav history, plus the
/// browser-ish state agents expect (UA / extra headers / cookie jar / JS mode) and
/// the trails the JS server exposes (rendered-DOM history + a request log).
#[derive(Default)]
pub struct Session {
    background_tasks: background_tasks::Registry,
    task_protocol: bool,
    strategy: strategy_tools::State,
    sidecar: sidecar_tools::State,
    favicon_task: Option<favicon::IconTask>,
    favicon_urls: Vec<String>,
    favicon_enabled: bool,
    file_namespace: Option<String>,
    download_captures: downloads::Captures,
    download_artifacts: BTreeMap<String, downloads::Owner>,
    live: Option<retained::LiveActor>,
    /// None restores the frozen startup setting or native host default.
    timezone: timezone_tools::Selection,
    timezone_status: Option<Value>,
    // ===== mcp keyboard+gestures (#543) =====
    /// Session-default gesture profile (the Page precedence layer for the `gestures`
    /// tool), set atomically by `input_profile`. `None` leaves the `human-v1` library
    /// baseline. Cleared on `close_session`.
    gesture_profile: Option<turbo_surf_render::GestureProfilePatch>,
    // ===== end mcp keyboard+gestures (#543) =====
    snapshots: snapshot_views::SnapshotStore,
    locator_snapshots: snapshot_views::SnapshotStore,
    snapshot_document_generation: u64,
    named_sessions: BTreeMap<String, Session>,
    live_paint_html: Option<String>,
    pub url: String,
    tree: Option<Tree>,
    back: Vec<String>,
    forward: Vec<String>,
    ua: Option<String>,
    headers: BTreeMap<String, String>,
    jar: CookieJar,
    client_hints: ClientHints,
    response_headers: Vec<(String, String)>,
    response_metadata: turbo_surf_render::DocumentResponseMetadata,
    browsing_storage: turbo_surf_render::BrowserStorage,
    last_render_navigation_count: u64,
    /// "" / "no-js" = Lane A; "fast" / "secure" / "js" = render page JS after fetch.
    mode: String,
    /// Hydrated-HTML trail (one entry per render/inject), newest last.
    dom_history: Vec<String>,
    /// Flattened pixels belong to the same document as their indexes; old canvas
    /// transform/path/paint state is never restored into a fresh JS session.
    canvases: Arc<raster::CanvasContents>,
    canvas_history: Vec<Arc<raster::CanvasContents>>,
    /// Session request targets and final native document-navigation destinations.
    requests: Vec<String>,
    /// Optional challenge solver (Hyper/Scrapfly), configured from env / `.env`.
    /// `None` (the default) leaves the solve path inert.
    solver: Option<Box<dyn ChallengeSolver>>,
    /// Render-tier navigator fingerprint overrides (JSON object), applied via
    /// `set_fingerprint`. Empty = the registry default release (browser::DEFAULT_MAJOR).
    fingerprint: String,
    /// Stable only for this Session. Equal values in another owner get a new Arc.
    render_identity_cache: std::cell::RefCell<Option<Arc<turbo_surf_render::RenderIdentity>>>,
    /// Layout viewport for `screenshot` (and any future geometry). Defaults to a
    /// common desktop size; overridable via `set_viewport` or per-call args.
    viewport: raster::Viewport,
    /// Seed consent-wall cookies (google/youtube "before you continue") so the
    /// real page is served instead of a JS-gated interstitial. `None` = the
    /// default (on); set `Some(false)` to send the raw consent-gated response.
    bypass_consent: Option<bool>,
    /// Override the seeded `SOCS` consent value (param-driven). `None` = the built-in
    /// [`consent::DEFAULT_SOCS`]; `Some("")` seeds no `SOCS` (raw consent-gated
    /// response even with bypass on); `Some(v)` seeds a caller-chosen consent state.
    consent_socs: Option<String>,
    /// Session-scoped `web_search` parse-strategy overrides, keyed by engine id — the
    /// highest-precedence registry layer (see `resolve_strategy`). Populated by
    /// `web_search_load_strategy`; empty by default (falls through to user-dir/built-in).
    search_overrides: HashMap<String, Strategy>,
    /// Session default engine for `web_search` when a call omits `engine` — set via
    /// `web_search_set_engine`. `None` (the default) falls through to `"duckduckgo"`.
    default_search_engine: Option<String>,
    /// Tree-order indices (over `document.querySelectorAll('input')`) whose IDL
    /// `indeterminate` flag a script has set to `true`, captured from the last render.
    /// A static screenshot forwards them as [`raster::IdlStates::indeterminate_inputs`]
    /// (turbo-dom#371) so an indeterminate checkbox paints the Chrome glyph the
    /// serialized HTML does not express. Empty when no render ran or no input was set.
    pub indeterminate_input_indices: Vec<usize>,
    /// Retained MCP targets (#523, minimum deliverable): an opaque Page ID is
    /// minted for the root page on its first `goto` / `load`, and auxiliary
    /// pages (popups/children) register here with their opener's ID. `list_targets`
    /// / `close_target` act on this registry. Existing tools without a `target`
    /// argument keep operating on the root; frame-scoped waits and per-target
    /// cancellation are out of this minimum scope.
    targets: std::collections::BTreeMap<String, RetainedTarget>,
    /// The root target's ID — `None` until the first `goto` / `load`.
    root_target: Option<String>,
    /// Monotonic generation, used to produce fresh Page IDs that never recycle
    /// within a session.
    target_generation: u64,
    /// Session-side event log (#524, minimum deliverable): an opaque monotonic
    /// cursor keyed ring buffer. `events_read(after?)` returns `{events,
    /// nextCursor}` so an agent can pull diagnostics incrementally; the full
    /// console / pageerror / network / dialog surface is deferred follow-up.
    /// Capped at [`MAX_EVENTS`] with oldest-first eviction.
    event_hub: event_hub::EventHub,
    network_capture: network_tools::Capture,
    init_scripts: init_scripts::Registry,
    target_address: target_address::AddressState,
    opening_controls: opening_control::Registry,
    /// Bounded caller uploads and native downloads; byte IDs are session-scoped.
    artifacts: std::collections::BTreeMap<String, SessionArtifact>,
    artifact_total_bytes: u64,
    /// Client-storage snapshot captured at the end of the last render (#566):
    /// `{ localStorage, sessionStorage, indexedDB_summary }`. `None` until a JS
    /// render runs; reset on each navigation so `storage_inspect` reflects the
    /// current page. Cookies are read live from the jar, not from here.
    storage_capture: Option<serde_json::Value>,
    // ===== network_inventory per-resource timing (#583) =====
    /// Per-resource `PerformanceResourceTiming` captured at the end of the last
    /// render: each entry is `{ name, startTime, duration, responseEnd,
    /// initiatorType, encodedBodySize, frame }`, the frame path joining the
    /// `network_inventory` `frame` field. `None` until a JS render runs; reset
    /// on each navigation so folded timing reflects the current page. Only
    /// parser/declarative subresources (script/img/link/css) are recorded;
    /// fetch/XHR/beacon are not, and sizes are 0 (see `network_inventory`).
    resource_timing_capture: Option<Vec<serde_json::Value>>,
    // ===== list_scripts (#562) =====
    /// The last render's opt-in script-execution inventory snapshot
    /// (`TURBO_SURF_JS_TRACE`), merged into `list_scripts` as exact execution
    /// evidence. `None` on the no-JS tier or when tracing was not enabled.
    rendered_script_inventory: Option<Value>,
    // ===== form plans (#548) =====
    /// Registered, not-yet-committed `form_plan` entries, keyed by minted plan
    /// ID. Each binds the submission to a Page target + document generation so
    /// `form_commit` can enforce a stale-confirmation guard and one-shot commit.
    form_plans: std::collections::BTreeMap<String, form_plans::FormPlan>,
    /// Monotonic plan counter; plan IDs never recycle within a session.
    form_plan_seq: u64,
    // ===== end form plans (#548) =====
    // ===== compact tool profile (#552) =====
    /// The advertised tool surface for `tools/list`. Defaults to
    /// [`tool_profile::Profile::Full`]; `Session::new` picks up the launch
    /// override from `TURBO_SURF_MCP_PROFILE`, and `initialize` may narrow it per
    /// client. Never restricts which tools are *callable* — only what is listed.
    profile: tool_profile::Profile,
    // ===== end compact tool profile (#552) =====
}

#[cfg(test)]
mod favicon_session_tests {
    use super::Session;

    #[tokio::test]
    async fn manual_page_load_does_not_start_network_work() {
        let mut session = Session::new();
        session.load("https://example.test/", "<link rel=icon href='/x'>");
        session.schedule_favicon();
        assert!(session.favicon_task.is_none());
        assert!(session.favicon_urls.is_empty());
    }

    #[tokio::test]
    async fn unsupported_icon_scheme_and_media_do_not_fetch_the_icon() {
        let mut session = Session::new();
        session.load(
            "https://example.test/",
            "<link rel=icon href='javascript:alert(1)'>",
        );
        session.favicon_enabled = true;
        session
            .favicon_urls
            .push("https://example.test/old.png".into());
        session.schedule_favicon();
        assert!(session.favicon_task.is_none());
        assert!(session.favicon_urls.is_empty());
        // A media condition that cannot be satisfied (color-gamut is not modeled, so
        // it evaluates as no-match) skips the icon and falls back to favicon.ico.
        session.load(
            "https://example.test/",
            "<link rel=icon href='/x' media='(color-gamut:p3)'>",
        );
        session.favicon_enabled = true;
        session.schedule_favicon();
        assert_eq!(
            session.favicon_urls,
            vec!["https://example.test/favicon.ico"]
        );
    }
}

/// Oldest-first eviction cap on the session event buffer. Keeps a bounded
/// memory footprint across long-lived sessions without surprising agents.
pub const MAX_EVENTS: usize = 1024;

/// A diagnostic event the MCP session surfaces through `events_read` (#524).
/// Kinds are open to extension; today only `target.closed` is produced.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SessionEvent {
    /// Opaque monotonic cursor. `events_read(after)` returns events whose
    /// cursor is strictly greater than `after`. Cursors never recycle inside a
    /// session.
    pub cursor: u64,
    pub kind: String,
    pub target: Option<String>,
    /// Seconds-since-epoch of registration.
    pub at_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

/// A retained MCP target (#523). Minimal metadata today; later work adds
/// per-target document generation, frame registry and cancellation handles.
#[derive(Clone, Debug, serde::Serialize)]
pub struct RetainedTarget {
    pub id: String,
    pub url: String,
    /// The target that opened this one (window.open / target=_blank). `None`
    /// for the session root.
    pub opener: Option<String>,
    /// Seconds-since-epoch of registration.
    pub created_at_secs: u64,
}

const MAX_RETAINED_CANVAS_BYTES: u64 = 64 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct CapturedCanvasFrame {
    width: u32,
    height: u32,
    ops: String,
}

impl CapturedCanvasFrame {
    fn has_pixels(&self) -> bool {
        self.width != 0 && self.height != 0 && self.ops.trim() != "[]"
    }

    fn bytes(&self) -> Result<u64, String> {
        u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "Canvas snapshot dimensions overflow the RGBA budget".to_owned())
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasSeedImage<'a> {
    width: u32,
    height: u32,
    data: &'a [u8],
    color_space: &'static str,
    pixel_format: &'static str,
}

fn canvas_seed(content: &raster::CanvasContent) -> Result<String, String> {
    let raster::CanvasContent::Rgba {
        width,
        height,
        pixels,
    } = content
    else {
        return Err("Retained canvas state must be a flattened RGBA bitmap".to_owned());
    };
    let image = CanvasSeedImage {
        width: *width,
        height: *height,
        data: pixels,
        color_space: "srgb",
        pixel_format: "rgba-unorm8",
    };
    // Seed pixels only: an injection still starts with fresh JS globals and
    // default transform/path/paint state, as the existing one-shot renderer does.
    serde_json::to_string(&[("putImageData", (image, 0, 0, 0, 0, width, height))])
        .map_err(|error| format!("Cannot encode retained canvas pixels: {error}"))
}

fn canvas_pixel_bytes(canvases: &raster::CanvasContents) -> Result<u64, String> {
    let mut bytes = 0_u64;
    for content in canvases.values() {
        let raster::CanvasContent::Rgba { pixels, .. } = content else {
            return Err("Retained canvas state must be a flattened RGBA bitmap".to_owned());
        };
        bytes = bytes.saturating_add(pixels.len() as u64);
    }
    Ok(bytes)
}

fn check_canvas_frame_budget(frames: &BTreeMap<usize, CapturedCanvasFrame>) -> Result<(), String> {
    let mut bytes = 0_u64;
    for frame in frames.values().filter(|frame| frame.has_pixels()) {
        bytes = bytes.saturating_add(frame.bytes()?);
        if bytes > MAX_RETAINED_CANVAS_BYTES {
            return Err(
                "Canvas snapshot exceeds the 64 MiB RGBA budget before rasterization".to_owned(),
            );
        }
    }
    Ok(())
}

/// Install process-global render hooks once: a raster-backed text measurer (system fonts on) that
/// backs the render isolate's offsetWidth/offsetHeight, so a font-detection probe sees per-family
/// metrics. The render crate has no font stack, so the host (this crate, which owns raster) injects it.
// Named so tarpaulin can instrument the body (the equivalent closure stored in
// Box<dyn Fn> does not get line-level coverage attributed through the dyn dispatch).
fn measure_text_hook(text: &str, family: &str, size: f64) -> (f64, f64) {
    let (w, h) = raster::measure_text(text, family, size as f32, true);
    (w as f64, h as f64)
}

fn ensure_render_hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        turbo_surf_render::set_measure_fn(Box::new(measure_text_hook));
        // Raster-backed canvas toDataURL: replay the isolate's 2D display list into a real PNG
        // so canvas readback isn't an implausible ~94-byte stub (a fingerprint tell).
        turbo_surf_render::set_raster_fn(Box::new(|w, h, ops_json| {
            raster::canvas_ops_png(w, h, ops_json).ok()
        }));
        // Raw-RGBA rasterizer for getImageData: read back the ACTUAL rendered pixels (the vendored
        // synthetic getImageData returned unrelated bytes — `fillRect(red); getImageData` ≠ red, a
        // broken-canvas tell). Raw pixels (no encoder) → shapes/solids match a real browser exactly.
        turbo_surf_render::set_raster_rgba_fn(Box::new(|w, h, ops_json| {
            raster::canvas_ops_rgba(w, h, ops_json).ok()
        }));
        // WebGL→GPU bridge: execute a recorded WebGL draw batch on the real GPU so readPixels
        // returns genuine Apple-GPU pixels (only under `gpu-metal`; else the synthetic stub stands).
        #[cfg(feature = "gpu-metal")]
        turbo_surf_render::set_webgl_fn(Box::new(|w, h, calls| {
            raster::webgl_readback(w, h, calls)
        }));
        #[cfg(feature = "gpu-metal")]
        turbo_surf_render::set_webgl_metadata_fn(Box::new(raster::webgl_metadata));
    });
}

/// Initialize the compiled text, canvas and GPU render hooks without creating a session.
///
/// Diagnostic embedders can use these hooks without loading solver configuration or `.env`.
/// Repeated calls are safe; [`Session::new`] installs the same hooks automatically.
pub fn initialize_render_hooks() {
    ensure_render_hooks();
}

impl Session {
    async fn reap_favicon(&mut self) {
        if self
            .favicon_task
            .as_ref()
            .is_some_and(favicon::IconTask::finished)
        {
            if let Some(jar) = self.favicon_task.take().unwrap().finish().await {
                self.jar.merge_request_changes(jar);
            }
        }
    }

    fn schedule_favicon(&mut self) {
        if !self.favicon_enabled {
            return;
        }
        // Enabling icon requests follows installation of a document tree.
        let Some(tree) = self.tree.as_ref() else {
            return;
        };
        let html = serialize_doc(tree);
        let urls = turbo_surf_page::favicon::candidates(&html, &self.url, |media| {
            turbo_surf_render::favicon_media_matches(
                media,
                self.viewport.width,
                self.viewport.height,
            )
            .unwrap_or(false)
        });
        if urls == self.favicon_urls {
            return;
        }
        self.favicon_task = None;
        self.favicon_urls = urls.clone();
        let candidates = urls
            .into_iter()
            .take(16)
            .map(|url| {
                let profile = self.profile_for(&url);
                (url, profile)
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }
        let request = favicon::IconRequest {
            document: self.url.clone(),
            candidates,
            headers: self.request_headers(),
            jar: self.jar.fork_for_request(),
            hints: self.profile_hints(),
            cache: self.browsing_storage.http_cache(),
            response_headers: self.response_headers.clone(),
            response_effects: self.browsing_storage.response_storage_effects(),
        };
        self.favicon_task = Some(favicon::start(request));
    }

    pub fn task_access(&self) -> TaskAccess {
        TaskAccess {
            enabled: self.task_protocol,
            owners: std::iter::once(self.background_tasks.access())
                .chain(
                    self.named_sessions
                        .values()
                        .map(|session| session.background_tasks.access()),
                )
                .collect(),
        }
    }

    pub fn new() -> Self {
        initialize_render_hooks();
        Self {
            // Pick up a solver from env/`.env` if one is configured (else inert).
            // Supply the V8 engines: the PoW engine runs a Cloudflare/AWS challenge's
            // own JS (the proper path), and the reCAPTCHA engine drives the in-isolate
            // token flow when `TURBO_SURF_SOLVER=recaptcha`.
            solver: challenge::solver_from_env_pow(
                Some(Box::new(turbo_surf_render::V8PowEngine)),
                Some(Box::new(turbo_surf_render::V8RecaptchaEngine)),
            ),
            // Launch-time advertised surface (#552); unset env keeps Full.
            profile: tool_profile::Profile::from_env(),
            ..Self::default()
        }
    }

    async fn apply_timezone(&mut self, timezone: Option<String>) -> Result<Value, String> {
        let status = if let Some(actor) = self.live.as_ref() {
            actor
                .command(
                    retained::Address::default(),
                    retained::LiveCommand::Timezone(timezone.clone()),
                    retained::MAX_COMMAND_MS,
                )
                .await?
        } else {
            json!(turbo_surf_render::validate_timezone(timezone.as_deref())?)
        };
        self.timezone.set(timezone);
        self.timezone_status = Some(status.clone());
        Ok(status)
    }

    async fn refresh_timezone_status(&mut self) -> Result<(), String> {
        let status = if let Some(actor) = self.live.as_ref() {
            actor
                .command(
                    retained::Address::default(),
                    retained::LiveCommand::TimezoneStatus,
                    retained::MAX_COMMAND_MS,
                )
                .await?
        } else {
            json!(turbo_surf_render::validate_timezone(
                self.timezone.get().as_deref()
            )?)
        };
        self.timezone_status = Some(status);
        Ok(())
    }

    /// Construct with an explicit solver (used by the e2e harness to inject a
    /// fake/sidecar solver without touching process env).
    pub fn with_solver(solver: Box<dyn ChallengeSolver>) -> Self {
        Self {
            solver: Some(solver),
            ..Self::default()
        }
    }

    fn render_identity(&self) -> Result<Arc<turbo_surf_render::RenderIdentity>, String> {
        let identity = turbo_surf_render::RenderIdentity::new(
            self.ua.as_deref(),
            (!self.fingerprint.is_empty()).then_some(self.fingerprint.as_str()),
        )?;
        let mut cached = self.render_identity_cache.borrow_mut();
        if let Some(current) = cached
            .as_ref()
            .filter(|current| current.as_ref() == &identity)
        {
            return Ok(current.clone());
        }
        let identity = Arc::new(identity);
        *cached = Some(identity.clone());
        Ok(identity)
    }

    fn profile_for(&self, url: &str) -> fingerprint::Profile {
        self.strategy
            .profiles
            .profile_for(url, session_profiles::selection())
    }

    /// Inject a parsed tree (test seam, bypasses the network).
    pub fn load(&mut self, url: &str, html: &str) {
        self.favicon_task = None;
        self.favicon_urls.clear();
        self.favicon_enabled = false;
        self.live_paint_html = None;
        self.url = url.to_string();
        self.snapshot_document_generation = self.snapshot_document_generation.wrapping_add(1);
        self.tree = Some(Tree::parse(html));
        self.response_headers.clear();
        self.response_metadata = turbo_surf_render::DocumentResponseMetadata::default();
        self.last_render_navigation_count = 0;
        self.indeterminate_input_indices.clear();
        self.canvases = Arc::default();
        // storage_inspect (#566): a fresh navigation clears the stale capture so
        // the tool reflects the page now loading, not the previous one.
        self.storage_capture = None;
        // network_inventory timing (#583): the stale per-resource timeline belongs
        // to the previous page; drop it so folded timing reflects the page now loading.
        self.resource_timing_capture = None;
        // list_scripts (#562): a fresh no-JS document carries no execution evidence.
        self.rendered_script_inventory = None;
        self.sync_root_target(url);
    }

    /// Ensure the root target is registered under a stable Page ID; subsequent
    /// `goto` / `load` calls update its URL in place. Minimum-deliverable
    /// scaffolding for #523 — auxiliary target discovery (popups / children)
    /// comes with the frame-addressing work the full issue covers.
    fn sync_root_target(&mut self, url: &str) {
        let id = match self.root_target.clone() {
            Some(id) => id,
            None => {
                let id = self.mint_target_id();
                self.root_target = Some(id.clone());
                id
            }
        };
        let created_at_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = self.targets.entry(id.clone()).or_insert(RetainedTarget {
            id: id.clone(),
            url: url.to_string(),
            opener: None,
            created_at_secs,
        });
        entry.url = url.to_string();
    }

    fn mint_target_id(&mut self) -> String {
        self.target_generation = self.target_generation.wrapping_add(1);
        format!("page-{}", self.target_generation)
    }

    /// Return every retained target in registration order.
    pub fn list_targets(&self) -> Vec<RetainedTarget> {
        self.targets.values().cloned().collect()
    }

    /// Drop a target by opaque ID. Closing the root clears the session's live
    /// tree AND its navigation history / response metadata so a later `goto`
    /// is a fresh start (no `go_back` into the dropped target's URLs). Closing
    /// any other target drops only its registry entry. An opener close does
    /// NOT implicitly kill surviving popups (per the issue).
    pub fn close_target(&mut self, id: &str) -> Result<RetainedTarget, String> {
        let removed = self
            .targets
            .remove(id)
            .ok_or_else(|| format!("unknown target: {id}"))?;
        if self.root_target.as_deref() == Some(id) {
            self.favicon_task = None;
            self.favicon_urls.clear();
            self.favicon_enabled = false;
            self.root_target = None;
            self.tree = None;
            self.url.clear();
            self.back.clear();
            self.forward.clear();
            self.response_headers.clear();
            self.response_metadata = turbo_surf_render::DocumentResponseMetadata::default();
            self.last_render_navigation_count = 0;
            self.indeterminate_input_indices.clear();
            self.requests.clear();
            self.dom_history.clear();
        }
        self.record_event(
            "target.closed",
            Some(id.to_string()),
            Some(json!({ "url": removed.url })),
        );
        Ok(removed)
    }

    /// Append a diagnostic event. Oldest entries evict past [`MAX_EVENTS`] so
    /// the buffer stays bounded. Cursors never recycle; an agent that observes
    /// a cursor value `n` can pass `after: n` to a later `events_read` to only
    /// receive events that landed after its observation.
    fn record_event(&mut self, kind: &str, target: Option<String>, body: Option<Value>) {
        self.event_hub.record(kind, target, body);
    }

    /// Return every event strictly after `after` (or every retained event when
    /// `after` is `None`), plus the current cursor to resume from.
    pub fn events_read(&self, after: Option<u64>) -> (Vec<SessionEvent>, u64) {
        self.event_hub.read(after)
    }

    /// Drop every retained event without resetting the cursor. An agent that
    /// held a cursor `n` can still pass it as `after`; it will see every event
    /// recorded after the clear.
    pub fn events_clear(&mut self) {
        self.event_hub.clear();
    }

    /// Pump console / pageerror / request / response events from a render
    /// `drain_network_log()` snapshot into the session event log (#524 full
    /// scope). Redacts `cookie`, `authorization`, `proxy-authorization` and
    /// `set-cookie` headers on each entry before storing so default
    /// diagnostics cannot leak HttpOnly credentials. Response bodies are
    /// dropped before storage; agents that need body bytes should use the
    /// deliberate `fetch_raw` path. `responsebody` entries are dropped — their
    /// headers already landed under the `response` event via drain_snapshot.
    pub fn capture_network_events(&mut self, snapshot: &str) {
        let Ok(events) = serde_json::from_str::<Value>(snapshot) else {
            return;
        };
        let Some(rows) = events.as_array() else {
            return;
        };
        for event in rows {
            self.network_capture.observe(event);
            self.download_captures.observe_network(event);
            event_tools::capture_row(self, event);
        }
    }

    fn capture_live_network(&mut self, events: &Value) -> Result<(), String> {
        let rows = events
            .as_array()
            .ok_or("Native network log was not an array")?;
        self.download_captures
            .set_budget(MAX_ARTIFACT_TOTAL_BYTES.saturating_sub(self.artifact_total_bytes));
        for event in rows {
            self.network_capture.observe(event);
            self.download_captures.observe_network(event);
        }
        Ok(())
    }

    // Collect the tree-order indices (over `document.querySelectorAll('input')`) of
    // inputs whose IDL `indeterminate` flag is `true`. Best-effort: a parse / JSON
    // failure in the one-shot probe leaves the list empty (no IDL overlay). Guest
    // replacement of a query helper or interrupted execution can reject the probe;
    // neither should invent IDL state for the static screenshot.
    async fn snapshot_indeterminate_inputs(
        page: &mut turbo_surf_render::PageSession,
    ) -> Vec<usize> {
        // `eval_json_expression` already JSON-stringifies the expression's result;
        // the inner `.reduce` is the array itself, not a pre-serialized string.
        const PROBE: &str = "Array.prototype.reduce.call(\
             document.querySelectorAll('input'),\
             (acc,el,i)=>{if(el.indeterminate)acc.push(i);return acc;},[])";
        let Ok(json) = page.eval_json_expression(PROBE).await else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<usize>>(&json).unwrap_or_default()
    }

    fn load_response(
        &mut self,
        url: &str,
        html: &str,
        headers: Vec<(String, String)>,
        response_metadata: turbo_surf_render::DocumentResponseMetadata,
    ) {
        self.load(url, html);
        self.favicon_enabled = true;
        self.response_headers = headers;
        self.response_metadata = response_metadata;
    }

    fn tree(&self) -> Result<&Tree, String> {
        self.tree
            .as_ref()
            .ok_or_else(|| "no page loaded (call goto first)".to_string())
    }

    fn tree_mut(&mut self) -> Result<&mut Tree, String> {
        self.tree
            .as_mut()
            .ok_or_else(|| "no page loaded (call goto first)".to_string())
    }

    // Headers to send: the configured extra headers + the UA (if set).
    fn request_headers(&self) -> BTreeMap<String, String> {
        let mut h = self.headers.clone();
        if let Some(ua) = &self.ua {
            h.insert("user-agent".to_string(), ua.clone());
        }
        h
    }

    fn request_headers_for(&self, url: &str) -> BTreeMap<String, String> {
        let mut headers = self.request_headers();
        headers.extend(self.sidecar.headers_for(url, sidecar_tools::now_ms()));
        headers
    }

    // Fetch + parse into the session (UA / headers / cookie jar applied; the URL is
    // logged; the page's own JS is rendered when a JS mode is active).
    // Construct navigation state before polling it, leaving stack room for V8 startup.
    fn fetch_into<'a>(
        &'a mut self,
        url: &'a str,
        method: Option<String>,
        body: Option<String>,
    ) -> std::pin::Pin<Box<impl std::future::Future<Output = Result<Value, String>> + 'a>> {
        Box::pin(async move {
            if self.mode == "auto" {
                let budget = std::time::Duration::from_millis(self.strategy.deadline_ms);
                tokio::time::timeout(budget, self.fetch_into_inner(url, method, body))
                    .await
                    .map_err(|_| "Automatic navigation deadline exceeded".to_string())?
            } else {
                self.fetch_into_inner(url, method, body).await
            }
        })
    }

    async fn fetch_into_inner(
        &mut self,
        url: &str,
        method: Option<String>,
        body: Option<String>,
    ) -> Result<Value, String> {
        self.reap_favicon().await;
        self.favicon_task = None;
        self.requests.push(url.to_string());
        self.canvases = Arc::default();
        let hints = self.profile_hints();
        let profile = self.profile_for(url);
        let mut context = RequestContext::navigation(
            (!self.url.is_empty() && self.url != "about:blank").then(|| self.url.clone()),
            true,
        );
        context.apply_referrer_policy_headers(&self.response_headers);
        let storage_effects = self.browsing_storage.response_storage_effects();
        let opts = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            method,
            body,
            context: Some(context),
            client_hints: Some(&hints),
            allow_non_html: true,
            headers: self.request_headers_for(url),
            now: sidecar_tools::now_ms(),
            jar: Some(&mut self.jar),
            profile: Some(&profile),
            bypass_consent: self.bypass_consent.unwrap_or(true),
            consent_socs: self.consent_socs.clone(),
            ..Default::default()
        };
        let (mut cur_url, mut cur_html, mut status, headers, response_metadata) =
            fetch_document_with(url, opts).await?;
        self.load_response(&cur_url, &cur_html, headers, response_metadata);
        // If the response is a Google "Before you continue" consent interstitial,
        // replay its Accept-all form to earn the real trusted session (`NID`) into the
        // jar, then re-fetch — the synthetic `SOCS` un-hides the page, but only this
        // handshake mints the cookie a JS-free `/search` needs. Runs before challenge
        // solving so the re-fetched (consented) page is what a `/sorry` check sees.
        if let Some((u, h, s)) = self.try_consent_handshake(&cur_url, &cur_html).await? {
            cur_url = u;
            cur_html = h;
            status = s;
        }
        // If the response is a JS-challenge / PoW wall and a solver is configured,
        // solve it, inject the cleared cookies, and re-fetch on the fast path.
        let strategy = if self.mode == "auto" {
            let (detected_status, decision) = strategy_tools::after_fetch(self, status).await?;
            status = detected_status;
            Some(decision)
        } else {
            if let Some(new_status) = self
                .try_solve_challenge(&cur_url, status, &cur_html)
                .await?
            {
                status = new_status;
            }
            if self.render_mode() {
                self.render_current().await?;
            }
            None
        };
        self.schedule_favicon();
        let mut result = json!({ "url": self.url, "status": if self.last_render_navigation_count > 0 { self.response_metadata.status } else { status }, "title": title_of(self.tree.as_ref().unwrap()) });
        if let Some(strategy) = strategy {
            result["strategy"] = strategy;
        }
        Ok(result)
    }

    // Detect a Google consent interstitial on a just-fetched response and, if
    // `bypass_consent` is on, replay its Accept-all form (the real
    // `consent.google.com/save` handshake) to earn the trusted session (`NID`) into
    // the session jar, then re-fetch the same URL with the earned cookies. Returns the
    // re-fetched `(url, html, status)` when it ran, else `None` (not a consent wall /
    // bypass off / handshake earned nothing). A parse/handshake failure leaves the
    // interstitial in place rather than aborting the navigation.
    async fn try_consent_handshake(
        &mut self,
        url: &str,
        body: &str,
    ) -> Result<Option<(String, String, u16)>, String> {
        if !self.bypass_consent.unwrap_or(true) {
            return Ok(None);
        }
        if !consent::is_consent_interstitial(url, body) {
            return Ok(None);
        }
        let ua = self.ua.clone().unwrap_or_default();
        let earned = match consent::handshake_if_consent(
            &mut self.jar,
            url,
            body,
            &ua,
            sidecar_tools::now_ms(),
        )
        .await
        {
            Ok(Some(e)) if e.earned_nid => e,
            // No accept form, handshake error, or no NID minted: leave the page as-is.
            _ => return Ok(None),
        };
        // Re-fetch (prefer the consent `continue` URL; fall back to the current URL).
        // The jar now replays NID, and the synthetic SOCS still un-hides the page, so
        // this returns the real post-consent content.
        let target = earned.continue_url.as_deref().unwrap_or(url).to_string();
        let hints = self.profile_hints();
        let profile = self.profile_for(&target);
        let mut context = RequestContext::navigation(Some(url.to_string()), false);
        context.apply_referrer_policy_headers(&self.response_headers);
        let storage_effects = self.browsing_storage.response_storage_effects();
        let opts = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            allow_non_html: true,
            context: Some(context),
            client_hints: Some(&hints),
            headers: self.request_headers_for(&target),
            now: sidecar_tools::now_ms(),
            jar: Some(&mut self.jar),
            profile: Some(&profile),
            bypass_consent: true,
            consent_socs: self.consent_socs.clone(),
            ..Default::default()
        };
        let (url, html, status, headers, response_metadata) =
            fetch_document_with(&target, opts).await?;
        self.load_response(&url, &html, headers, response_metadata);
        Ok(Some((url, html, status)))
    }

    // Detect an anti-bot wall on a just-fetched response and, if a solver is set,
    // solve → inject token cookies/headers → re-fetch once. Returns the re-fetch
    // status when it solved, else `None` (no solver / not a challenge / solve
    // failed — the original page stands). Uses the session jar's cookies as the
    // header signal (set-cookie was already ingested into the jar).
    async fn solve_challenge_token(
        &mut self,
        url: &str,
        challenge: &challenge::Challenge,
        context: &SolveContext,
    ) -> Result<challenge::ScopedToken, String> {
        if self
            .solver
            .as_ref()
            .is_some_and(|solver| solver.name() == "browser")
        {
            if let Some(managed) = sidecar_tools::managed_profile_solver(self, url)? {
                let report = managed
                    .solver
                    .solve_profiled(challenge, &managed.context)
                    .await
                    .map_err(|error| error.to_string())?;
                if let Some(identity) = report.identity {
                    self.record_event(
                        "browser_profile",
                        self.root_target.clone(),
                        Some(json!({"identity":identity})),
                    );
                }
                return Ok(report.scoped);
            }
        }
        self.solver
            .as_ref()
            .ok_or("No challenge solver selected")?
            .solve_scoped(challenge, context)
            .await
            .map_err(|error| error.to_string())
    }

    async fn try_solve_challenge(
        &mut self,
        url: &str,
        status: u16,
        body: &str,
    ) -> Result<Option<u16>, String> {
        if self.solver.is_none() {
            return Ok(None);
        }
        let cookie_line = self.jar.cookie_header(url, sidecar_tools::now_ms());
        let signal: Vec<(String, String)> = cookie_line
            .split("; ")
            .filter(|s| !s.is_empty())
            .map(|c| ("set-cookie".to_string(), c.to_string()))
            .collect();
        let Some(ch) = challenge::detect(url, status, &signal, body) else {
            return Ok(None);
        };
        let ctx = SolveContext {
            user_agent: self
                .ua
                .clone()
                .unwrap_or_else(|| self.profile_for(url).user_agent.clone()),
            proxy: std::env::var("TURBO_SURF_PROXY")
                .ok()
                .filter(|s| !s.is_empty()),
        };
        let solved = self.solve_challenge_token(url, &ch, &ctx).await;
        let scoped = match solved {
            Ok(value) => value,
            Err(_) => return Ok(None), // Leave the challenge page in place.
        };
        let now = sidecar_tools::now_ms();
        let token = scoped.token;
        if let Some(records) = scoped.cookie_records {
            self.jar.import_cookies(records, now)?;
        } else {
            let host = url::Url::parse(url)
                .map_err(|_| "Invalid solver response origin")?
                .host_str()
                .ok_or("Missing solver response host")?
                .to_owned();
            let records = token
                .cookies
                .iter()
                .map(|(name, value)| turbo_surf_core::cookies::Cookie {
                    name: name.clone(),
                    value: value.clone(),
                    domain: host.clone(),
                    host_only: true,
                    path: "/".into(),
                    secure: false,
                    http_only: false,
                    same_site: "lax".into(),
                    expires_at: now + token.ttl.as_secs_f64() * 1000.0,
                })
                .collect();
            self.jar.import_cookies(records, now)?;
        }
        for (k, v) in &token.headers {
            self.headers.insert(k.to_ascii_lowercase(), v.clone());
        }
        // Re-fetch with the cleared cookies (same profile/headers/jar).
        let profile = self.profile_for(url);
        let mut context = RequestContext::navigation(Some(url.to_string()), false);
        context.apply_referrer_policy_headers(&self.response_headers);
        let storage_effects = self.browsing_storage.response_storage_effects();
        let opts = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            allow_non_html: true,
            context: Some(context),
            client_hints: Some(&self.client_hints),
            headers: self.request_headers_for(url),
            now: sidecar_tools::now_ms(),
            jar: Some(&mut self.jar),
            profile: Some(&profile),
            ..Default::default()
        };
        let (url, html, status, headers, response_metadata) =
            fetch_document_with(url, opts).await?;
        self.load_response(&url, &html, headers, response_metadata);
        Ok(Some(status))
    }

    // Mint a reCAPTCHA token in-isolate for `url` (optionally with an explicit
    // sitekey/action) via the V8 render tier, independent of the env-selected solver.
    // Honest boundary: works for v3/invisible/score flows (and the google `/sorry`
    // wall paired with a clean IP); a v2 image-grid challenge returns a clear error.
    async fn solve_recaptcha(
        &self,
        url: &str,
        sitekey: Option<String>,
        action: Option<String>,
    ) -> Result<Value, String> {
        use turbo_surf_core::recaptcha::RecaptchaSolver;
        let solver =
            RecaptchaSolver::new().with_engine(Box::new(turbo_surf_render::V8RecaptchaEngine));
        let ch = challenge::Challenge {
            vendor: challenge::Vendor::Recaptcha,
            page_url: url.to_string(),
            sitekey,
            action,
        };
        let ctx = SolveContext {
            user_agent: self.ua.clone().unwrap_or_default(),
            proxy: std::env::var("TURBO_SURF_PROXY")
                .ok()
                .filter(|s| !s.is_empty()),
        };
        let token = solver.solve(&ch, &ctx).await.map_err(|e| e.to_string())?;
        let response = token
            .headers
            .iter()
            .find(|(k, _)| k == "g-recaptcha-response")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        Ok(json!({ "url": url, "token": response, "sitekey": ch.sitekey }))
    }

    fn render_mode(&self) -> bool {
        matches!(self.mode.as_str(), "fast" | "secure" | "js" | "render")
    }

    // Concatenated executable scripts of the current page (inline code + fetched
    // external `src`), in source order — what the render tier runs.
    async fn page_script(&mut self) -> String {
        let mut scripts = Vec::new();
        if let Some(tree) = &self.tree {
            for &h in tree.query_selector_all("script").iter() {
                match tree.get_attribute(h, "src") {
                    Some(src) => {
                        if let Some(abs) = turbo_surf_core::url::resolve(&self.url, src) {
                            scripts.push((Some(abs), String::new()));
                        }
                    }
                    None => scripts.push((None, tree.text_content(h))),
                }
            }
        }
        let mut parts = Vec::new();
        for (url, code) in scripts {
            let Some(url) = url else {
                parts.push(code);
                continue;
            };
            if let Ok(r) = self.fetch_resource(&url, Destination::Script).await {
                parts.push(format!("{}\n//# sourceURL={}", r.html, r.final_url));
            }
        }
        // Join with the render tier's script boundary (not a bare `;`) so each
        // `<script>` body runs as its own top-level program — a throw in one is
        // isolated from the rest, like a browser (see `render` `SCRIPT_BOUNDARY`).
        parts.join(turbo_surf_render::SCRIPT_BOUNDARY)
    }

    // Run the page's own scripts over its DOM (the render tier) and reload the
    // session from the hydrated HTML; appends to the DOM-history trail.
    async fn render_current(&mut self) -> Result<(), String> {
        let html = self.tree.as_ref().map(serialize_doc).unwrap_or_default();
        let hydrated = self.render_script(&html, &self.url.clone(), "").await?;
        self.record_rendered_snapshot(&hydrated);
        Ok(())
    }

    async fn render_current_before(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        let html = self.tree.as_ref().map(serialize_doc).unwrap_or_default();
        let base = self.url.clone();
        let hydrated =
            Box::pin(self.render_program(&html, &base, RenderProgram::Document { deadline }))
                .await?;
        self.record_rendered_snapshot(&hydrated);
        Ok(())
    }

    // A regular factory drops construction storage before the render future is polled.
    fn render_script<'a>(
        &'a mut self,
        html: &'a str,
        base: &'a str,
        script: &'a str,
    ) -> std::pin::Pin<Box<impl std::future::Future<Output = Result<String, String>> + 'a>> {
        Box::pin(self.render_script_with_completion(html, base, script, false))
    }

    fn record_rendered_snapshot(&mut self, html: &str) {
        self.snapshot_document_generation = self.snapshot_document_generation.wrapping_add(1);
        self.dom_history.push(html.to_string());
        self.canvas_history.push(Arc::clone(&self.canvases));
        self.tree = Some(Tree::parse(html));
        self.schedule_favicon();
    }

    fn previous_canvases(&self, html: &str) -> Arc<raster::CanvasContents> {
        if self
            .tree
            .as_ref()
            .is_some_and(|tree| serialize_doc(tree) == html)
        {
            Arc::clone(&self.canvases)
        } else {
            Arc::default()
        }
    }

    fn restore_canvases(
        page: &mut turbo_surf_render::PageSession,
        canvases: &raster::CanvasContents,
    ) -> Result<(), String> {
        if canvases.is_empty() || page.navigation_snapshot().0 != 0 {
            return Ok(());
        }
        let logs: HashMap<_, _> = canvases
            .iter()
            .map(|(index, content)| canvas_seed(content).map(|seed| (*index, seed)))
            .collect::<Result<_, _>>()?;
        let encoded = serde_json::to_string(&logs)
            .map_err(|error| format!("Cannot encode retained canvas snapshot: {error}"))?;
        drop(logs);
        let source = format!(
            "__tsNs.restoreScreenshotCanvases({}); return null;",
            serde_json::to_string(&encoded).map_err(|error| error.to_string())?
        );
        drop(encoded);
        let root = page.auxiliary_root_id()?;
        page.read_target_engine(root, &source).map(|_| ())
    }

    fn retained_canvas_bytes(
        &self,
        candidate: &Arc<raster::CanvasContents>,
    ) -> Result<u64, String> {
        let mut seen = HashSet::new();
        let mut bytes = 0_u64;
        for canvases in self
            .canvas_history
            .iter()
            .chain(std::iter::once(&self.canvases))
            .chain(std::iter::once(candidate))
        {
            if seen.insert(Arc::as_ptr(canvases)) {
                bytes = bytes.saturating_add(canvas_pixel_bytes(canvases)?);
            }
        }
        Ok(bytes)
    }

    fn retain_canvases(
        &self,
        canvases: raster::CanvasContents,
        previous: &Arc<raster::CanvasContents>,
    ) -> Result<Arc<raster::CanvasContents>, String> {
        let mut seen = HashSet::new();
        let existing = std::iter::once(previous)
            .chain(self.canvas_history.iter().rev())
            .find(|stored| seen.insert(Arc::as_ptr(stored)) && stored.as_ref() == &canvases);
        let retained = existing.map_or_else(|| Arc::new(canvases), Arc::clone);
        if self.retained_canvas_bytes(&retained)? > MAX_RETAINED_CANVAS_BYTES {
            return Err("Canvas history exceeds the 64 MiB retained RGBA budget".to_owned());
        }
        Ok(retained)
    }

    fn snapshot_canvases(
        &self,
        page: &mut turbo_surf_render::PageSession,
        root: u64,
        previous: &Arc<raster::CanvasContents>,
    ) -> Result<Arc<raster::CanvasContents>, String> {
        let values = page.read_target_engine(root, "return __tsNs.screenshotCanvasFrames();")?;
        self.capture_canvas_values(&values, previous)
    }

    fn capture_canvas_values(
        &self,
        values: &str,
        previous: &Arc<raster::CanvasContents>,
    ) -> Result<Arc<raster::CanvasContents>, String> {
        let frames: BTreeMap<usize, CapturedCanvasFrame> = serde_json::from_str(values)
            .map_err(|error| format!("Invalid canvas snapshot: {error}"))?;
        // Include offscreen painted canvases and validate the complete document
        // BEFORE allocating any raster output. Retained history has a second cap.
        check_canvas_frame_budget(&frames)?;
        let mut canvases = raster::CanvasContents::new();
        for (index, frame) in frames.into_iter().filter(|(_, frame)| frame.has_pixels()) {
            let pixels = raster::canvas_ops_rgba(frame.width, frame.height, &frame.ops)?;
            canvases.insert(
                index,
                raster::CanvasContent::Rgba {
                    width: frame.width,
                    height: frame.height,
                    pixels,
                },
            );
        }
        self.retain_canvases(canvases, previous)
    }

    async fn render_script_with_completion(
        &mut self,
        html: &str,
        base: &str,
        script: &str,
        await_final_program: bool,
    ) -> Result<String, String> {
        Box::pin(self.render_program(
            html,
            base,
            RenderProgram::Script {
                source: script,
                await_final: await_final_program,
            },
        ))
        .await
    }

    fn open_render_program<'a>(
        &'a self,
        html: &'a str,
        base: &'a str,
        human_deadline: Option<tokio::time::Instant>,
        render_deadline: tokio::time::Instant,
        previous_canvases: &'a Arc<raster::CanvasContents>,
    ) -> std::pin::Pin<
        Box<impl std::future::Future<Output = Result<turbo_surf_render::PageSession, String>> + 'a>,
    > {
        Box::pin(async move {
            let budget = human_deadline
                .map(human_input::remaining_ms)
                .transpose()?
                .unwrap_or(turbo_surf_render::DEFAULT_RENDER_BUDGET_MS);
            // Keep initialization state off nested MCP dispatch frames so V8 lazy
            // extension startup retains its native stack headroom.
            let opening_cookies = self.jar.storage_state();
            let opening = Box::pin(
                turbo_surf_render::PageSession::open_with_document_response_and_options(
                    html,
                    base,
                    &opening_cookies,
                    self.ua.as_deref().unwrap_or(""),
                    budget,
                    "",
                    self.profile_hints(),
                    &self.response_headers,
                    self.browsing_storage.clone(),
                    self.response_metadata.clone(),
                    None,
                    turbo_surf_render::PageSessionOptions {
                        identity: Some(self.render_identity()?),
                        timezone: self.timezone.get(),
                        initial_hydration_deadline: human_deadline
                            .map(tokio::time::Instant::into_std),
                        initial_hydration_budget_ms: human_deadline.map(|_| budget),
                        ..Default::default()
                    },
                ),
            );
            let mut page = if human_deadline.is_some() {
                tokio::time::timeout_at(render_deadline, opening)
                    .await
                    .map_err(|_| human_input::TIMEOUT.to_string())??
            } else {
                opening.await?
            };
            if let Err(error) =
                human_input::read_with_remaining(&mut page, human_deadline, |page| {
                    Self::restore_canvases(page, previous_canvases)
                })
            {
                page.close();
                return Err(error);
            }
            Ok(page)
        })
    }

    async fn render_program(
        &mut self,
        html: &str,
        base: &str,
        program: RenderProgram<'_>,
    ) -> Result<String, String> {
        let previous_canvases = self.previous_canvases(html);
        self.canvases = Arc::default();
        let human_deadline = program.deadline();
        let render_deadline = human_deadline.unwrap_or_else(|| {
            tokio::time::Instant::now()
                + std::time::Duration::from_millis(turbo_surf_render::DEFAULT_RENDER_BUDGET_MS)
        });
        let mut page = self
            .open_render_program(
                html,
                base,
                human_deadline,
                render_deadline,
                &previous_canvases,
            )
            .await?;
        let mut program_error = Box::pin(program.run(&mut page)).await.err();
        if let Err(error) =
            human_input::finish_navigation(&mut page, human_deadline, render_deadline).await
        {
            program_error.get_or_insert(error);
        }
        // Never resume guest tasks after the caller's deadline while capturing failure.
        self.indeterminate_input_indices =
            match human_input::snapshot_indeterminate(&mut page, human_deadline).await {
                Ok(indices) => indices,
                Err(error) => {
                    program_error.get_or_insert(error);
                    Vec::new()
                }
            };
        let (count, url, metadata) = page.navigation_snapshot();
        let headers = page.response_headers_snapshot();
        let root = page.auxiliary_root_id()?;
        let canvases = if program_error.is_none() {
            human_input::read_with_remaining(&mut page, human_deadline, |page| {
                self.snapshot_canvases(page, root, &previous_canvases)
            })
        } else {
            Ok(Arc::default())
        };
        if matches!(program, RenderProgram::Human { .. }) && program_error.is_none() && count == 0 {
            if let Err(error) =
                human_input::read_with_remaining(&mut page, human_deadline, |page| {
                    let _ = page.read_engine("document.body.setAttribute('data-hi-done','1');null");
                    Ok(())
                })
            {
                program_error = Some(error);
            }
        }
        let html = page.serialize_target(root);
        let cookies = page.cookies();
        let network_snapshot = page.drain_network_log();
        // storage_inspect (#566): snapshot client storage while the isolate is
        // live (reads only — no event-loop pumping), for a later read-only tool.
        self.storage_capture = storage_inspect::capture(&mut page);
        // network_inventory timing (#583): snapshot each realm's ResourceTiming
        // buffer while the isolate is live (reads only — no event-loop pumping),
        // for a later read-only fold onto the inventory rows.
        self.resource_timing_capture = Some(page.resource_timing_snapshots());
        // list_scripts (#562): retain this render's opt-in script-execution
        // inventory (None unless TURBO_SURF_JS_TRACE is set) before the page drops.
        self.rendered_script_inventory = page.script_inventory_snapshot();
        page.close();
        self.capture_network_events(&network_snapshot);
        let html = html?;
        let (canvases, capture_error) = match canvases {
            Ok(canvases) => (canvases, None),
            Err(error) => (Arc::default(), Some(error)),
        };
        self.jar = CookieJar::from_storage_state(&cookies);
        self.last_render_navigation_count = count;
        if count > 0 {
            self.back.push(base.to_string());
            self.forward.clear();
            self.url = url;
            self.response_headers = headers;
            self.response_metadata = metadata;
            self.requests.push(self.url.clone());
        }
        if let Some(error) = program_error.or(capture_error) {
            if count > 0 {
                self.record_rendered_snapshot(&html);
            }
            return Err(error);
        }
        self.canvases = canvases;
        Ok(html)
    }

    async fn goto(&mut self, url: &str) -> Result<Value, String> {
        if !self.url.is_empty() && self.url != "about:blank" {
            self.back.push(self.url.clone());
        }
        self.forward.clear();
        self.fetch_into(url, None, None).await
    }

    async fn reload(&mut self) -> Result<Value, String> {
        let url = self.url.clone();
        self.fetch_into(&url, None, None).await
    }

    async fn go_back(&mut self) -> Result<Value, String> {
        let prev = self.back.pop().ok_or("no back history")?;
        self.forward.push(self.url.clone());
        self.fetch_into(&prev, None, None).await
    }

    async fn go_forward(&mut self) -> Result<Value, String> {
        let next = self.forward.pop().ok_or("no forward history")?;
        self.back.push(self.url.clone());
        self.fetch_into(&next, None, None).await
    }

    // Mutate a control located by selector; returns the new title (or ok).
    fn mutate<F: FnOnce(&mut Tree, Handle)>(
        &mut self,
        selector: &str,
        f: F,
    ) -> Result<Value, String> {
        let tree = self.tree_mut()?;
        let h = tree
            .query_selector(selector)
            .ok_or_else(|| format!("no element matches {selector}"))?;
        f(tree, h);
        self.snapshot_document_generation = self.snapshot_document_generation.wrapping_add(1);
        Ok(json!({ "ok": true }))
    }

    async fn click(&mut self, selector: &str) -> Result<Value, String> {
        let base = self.url.clone();
        let intent = {
            let tree = self.tree()?;
            let h = tree
                .query_selector(selector)
                .ok_or_else(|| format!("no element matches {selector}"))?;
            view::click_intent(tree, h, &base)
        };
        match intent {
            view::ClickIntent::Navigate(url) => self.goto(&url).await,
            view::ClickIntent::Submit(s) => {
                let method = (s.method != "GET").then_some(s.method);
                self.back.push(base);
                self.forward.clear();
                self.fetch_into(&s.url, method, s.body).await
            }
            view::ClickIntent::Inert => Ok(json!({ "action": "inert" })),
        }
    }

    // Submit a form (selected, else the first <form>) — builds the submission from
    // the form graph and fetches the result.
    async fn submit(&mut self, selector: Option<&str>) -> Result<Value, String> {
        let base = self.url.clone();
        let sub = {
            let tree = self.tree()?;
            let form = match selector {
                Some(s) => tree
                    .query_selector(s)
                    .ok_or_else(|| format!("no element matches {s}"))?,
                None => tree.query_selector("form").ok_or("no form on page")?,
            };
            view::build_submission(tree, form, &base, None)
        };
        let method = (sub.method != "GET").then_some(sub.method);
        self.back.push(base);
        self.forward.clear();
        self.fetch_into(&sub.url, method, sub.body).await
    }

    // Evaluate JS against the current DOM, returning its result (no mutation kept).
    fn eval_js(&self, script: &str) -> Result<Value, String> {
        let html = serialize_doc(self.tree()?);
        turbo_surf_render::run_with_dom_and_options(
            &html,
            script,
            turbo_surf_render::PageSessionOptions {
                identity: Some(self.render_identity()?),
                timezone: self.timezone.get(),
                ..Default::default()
            },
        )
        .map(Value::String)
    }

    // Run JS that mutates the DOM; reload the session from the hydrated result and
    // append to the DOM-history trail.
    async fn inject_js(&mut self, script: &str) -> Result<Value, String> {
        let html = serialize_doc(self.tree()?);
        let base = self.url.clone();
        let hydrated = self.render_script(&html, &base, script).await?;
        self.record_rendered_snapshot(&hydrated);
        Ok(json!({ "ok": true }))
    }

    // Generic human-interaction driver: play an ordered sequence of scripted input
    // gestures on the CURRENT page — move (curved, browser-sampled ~12ms), click (down→dwell→up→
    // click), focus/blur (+focusin/out), human typing, hover (enter/leave/over/out), wait — then
    // reload the session from the hydrated result. Steps target CSS selectors (resolved in-page
    // to elements + their box centers) or explicit coords. `steps` is inline, or a saved `routine`
    // (e.g. "google-serp") with `params` substituted. This is the general "string interactions
    // together on a loaded page" capability; the google flow is just one saved routine.
    async fn human_interact(&mut self, args: &Value) -> Result<Value, String> {
        let (steps, routine_opts) = resolve_interaction_steps(args)?;
        let budget = human_input::timeout_ms(args, &routine_opts)?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(budget);
        // Opts: explicit args win over the routine's defaults.
        let pick = |k: &str| args.get(k).or_else(|| routine_opts.get(k)).cloned();
        let mut opts = serde_json::Map::new();
        for k in ["startDelay", "startJitter", "startX", "startY"] {
            if let Some(v) = pick(k) {
                if !v.is_null() {
                    opts.insert(k.to_string(), v);
                }
            }
        }
        let options = Value::Object(opts);
        let html = serialize_doc(self.tree()?);
        let base = self.url.clone();
        let hydrated = Box::pin(self.render_program(
            &html,
            &base,
            RenderProgram::Human {
                steps: &steps,
                options: &options,
                deadline,
            },
        ))
        .await?;
        let completed = self.last_render_navigation_count == 0;
        self.record_rendered_snapshot(&hydrated);
        let n_steps = steps.as_array().map(|a| a.len()).unwrap_or(0);
        // A native form commit retires the gesture realm before its completion markers
        // can run. The response is already installed; replaying it would lose POST data
        // or submit twice, including when the destination URL did not change.
        if self.last_render_navigation_count > 0 {
            return Ok(json!({
                "ok": true, "completed": completed, "steps": n_steps,
                "navigated": true, "navigated_to": self.url.clone(),
            }));
        }
        // Only native navigation admission can follow a request. A DOM marker is
        // authored content, even when the interaction driver wrote it originally.
        Ok(json!({ "ok": true, "completed": completed, "steps": n_steps, "navigated": false }))
    }

    // Debug/probe mode: run the current page's own scripts with the fingerprint
    // globals (navigator/screen/chrome/canvas) instrumented, and report what they
    // touched + which reads came back undefined — i.e. what an anti-bot check read
    // and what we still need to shim. Recon, not a render (the page isn't mutated).
    async fn probe(&mut self) -> Result<Value, String> {
        crate::strategy_probe::probe(self).await
    }

    // EXPERIMENTAL: reconstruct an Akamai sensor from the live page. Find the
    // Akamai script, hash it (the key Akamai seeds its shuffle/encryption from),
    // probe what it reads (the shim surface), and build a CANDIDATE sensor_data for
    // every stored SensorVersion seeded by that hash. This is the recon → rebuild
    // loop; candidates still need testing against the live edge (key rotation means
    // a hash-seeded candidate may not be accepted — that's the open question).
    async fn analyze_akamai(&mut self, retry: bool) -> Result<Value, String> {
        use turbo_surf_core::akamai::{generate_sensor_versioned, SensorInput, SensorVersion};
        // Locate the Akamai script: an external <script src> whose body carries the
        // Akamai markers (bmak / sensor_data / _abck).
        let mut script_url = None;
        let mut script_body = String::new();
        let urls = self.tree.as_ref().map_or_else(Vec::new, |tree| {
            tree.query_selector_all("script[src]")
                .iter()
                .filter_map(|&h| {
                    turbo_surf_core::url::resolve(&self.url, tree.get_attribute(h, "src")?)
                })
                .collect::<Vec<_>>()
        });
        for abs in urls {
            if let Ok(response) = self.fetch_resource(&abs, Destination::Script).await {
                if response.html.contains("bmak") || response.html.contains("sensor_data") {
                    script_url = Some(abs);
                    script_body = response.html;
                    break;
                }
            }
        }
        if script_body.is_empty() {
            return Err("no Akamai script found on the current page".into());
        }
        let script_hash = format!("{:016x}", fnv_hex(&script_body));
        // What the script reads — the shim surface to satisfy.
        let probe =
            crate::strategy_probe::probe_program(self, "<html><body></body></html>", &script_body)
                .await
                .ok()
                .and_then(|report| {
                    serde_json::from_value::<Vec<String>>(report["shim_needed"].clone()).ok()
                })
                .unwrap_or_default();
        // A candidate sensor per stored version, seeded by the script hash.
        let input = SensorInput {
            user_agent: self.ua.clone().unwrap_or_default(),
            page_url: self.url.clone(),
            abck: self.jar.cookie_header(&self.url, 0.0),
            bm_sz: String::new(),
            script_hash: script_hash.clone(),
        };
        let built: Vec<(SensorVersion, String)> = SensorVersion::all()
            .iter()
            .map(|&v| (v, generate_sensor_versioned(&input, v)))
            .collect();

        // RETRY MODE: POST each candidate to the sensor endpoint and test whether it
        // clears the wall (the live-acceptance loop). On a hit, the cleared `_abck`
        // is left in the session jar and that candidate is returned as accepted.
        let mut accepted: Option<Value> = None;
        let mut candidates = Vec::new();
        for (v, sensor) in &built {
            let mut entry = json!({ "version": format!("{v:?}"), "sensor_data": sensor });
            if retry && accepted.is_none() {
                let ok = self.test_sensor(sensor).await;
                entry["accepted"] = json!(ok);
                if ok {
                    // Persist the working sensor locally, keyed by script hash +
                    // version, so it can be reused while it stays valid.
                    let saved = save_sensor(&script_hash, &format!("{v:?}"), sensor, &self.url);
                    entry["savedTo"] = json!(saved);
                    accepted = Some(json!({ "version": format!("{v:?}"), "savedTo": saved }));
                }
            }
            candidates.push(entry);
        }
        Ok(json!({
            "scriptUrl": script_url,
            "scriptHash": script_hash,
            "scriptBytes": script_body.len(),
            "shimNeeded": probe,
            "candidates": candidates,
            "retried": retry,
            "accepted": accepted,
            "note": "EXPERIMENTAL — candidates are hash-seeded structural rebuilds. \
                     `retry` POSTs each to the sensor endpoint and tests live \
                     acceptance; key rotation may reject all (none accepted = the \
                     per-version encoding still needs reversing off this script).",
        }))
    }

    // POST a candidate sensor_data to the current page (Akamai's sensor endpoint)
    // and test whether the wall clears: re-fetch with the returned _abck and check
    // the page is no longer a challenge. On success the jar holds the cleared cookie.
    async fn test_sensor(&mut self, sensor: &str) -> bool {
        let url = self.url.clone();
        let body = json!({ "sensor_data": sensor }).to_string();
        let profile = self.profile_for(&url);
        let storage_effects = self.browsing_storage.response_storage_effects();
        // Post the sensor (cookies round-trip through the jar).
        let post = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            context: Some(RequestContext::resource(
                &url,
                Destination::Empty,
                RequestMode::Cors,
            )),
            client_hints: Some(&self.client_hints),
            profile: Some(&profile),
            method: Some("POST".into()),
            body: Some(body),
            allow_non_html: true,
            headers: self.request_headers(),
            jar: Some(&mut self.jar),
            ..Default::default()
        };
        if fetch_html_with(&url, post).await.is_err() {
            return false;
        }
        // Re-fetch the page with the (possibly cleared) cookies; accepted if it is
        // no longer detected as an Akamai wall.
        let get = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            context: Some(RequestContext::navigation(Some(url.clone()), false)),
            client_hints: Some(&self.client_hints),
            profile: Some(&profile),
            allow_non_html: true,
            headers: self.request_headers(),
            jar: Some(&mut self.jar),
            ..Default::default()
        };
        // Accepted when the re-fetched page is a 200 with no wall markers and every
        // `_abck` the jar would send carries Akamai's cleared marker (`~0~`). Akamai
        // sites keep `_abck`/`bm_sz` in the jar either way, so their mere presence is
        // not a wall signal here (turbo-surf#58).
        match fetch_html_with(&url, get).await {
            Ok((u, html, status)) => {
                let abck_cleared = self
                    .jar
                    .cookies_for(&u, 0.0)
                    .iter()
                    .filter(|c| c.name == "_abck")
                    .all(|c| c.value.contains("~0~"));
                status == 200 && abck_cleared && challenge::detect(&u, status, &[], &html).is_none()
            }
            Err(_) => false,
        }
    }

    // Override render-tier navigator fingerprint fields (JSON object merged over
    // the registry default release; every field is individually overridable). Persisted
    // on the session and pushed to the render isolate. `{}` resets to defaults.
    fn set_fingerprint(&mut self, overrides: &Value) -> Result<Value, String> {
        let json = if overrides.is_null() {
            "{}".to_string()
        } else {
            overrides.to_string()
        };
        turbo_surf_render::RenderIdentity::new(self.ua.as_deref(), Some(&json))?;
        self.fingerprint = json.clone();
        self.sidecar.clear_headers();
        Ok(json!({ "ok": true, "fingerprint": overrides.clone() }))
    }

    // Set the session's default layout viewport (px). Zero/absent dimensions are
    // left unchanged. Drives `screenshot` layout when a call omits its own size.
    fn set_viewport(&mut self, args: &Value) -> Result<Value, String> {
        check_dimensions("set_viewport", args)?;
        if let Some(w) = arg_u32(args, "width") {
            self.viewport.width = w;
        }
        if let Some(h) = arg_u32(args, "height") {
            self.viewport.height = h;
        }
        Ok(json!({ "viewport": { "width": self.viewport.width, "height": self.viewport.height } }))
    }

    /// Set or clear a per-session proxy override (#628). The URL is validated
    /// with the same rules as `TURBO_SURF_PROXY` (http/https/socks4/socks5/
    /// socks5h, host present, no query/fragment/userinfo in path). Enforcement
    /// reaches both the native transport and the render tier because every
    /// HTTP client flows through the session's `ClientHints`. An empty object
    /// or `{"proxy": null}` clears the override and falls back to the process
    /// env default.
    fn set_proxy(&mut self, args: &Value) -> Result<Value, String> {
        if !args.is_object() {
            return Err("set_proxy: arguments must be an object".into());
        }
        let value = match args.get("proxy") {
            None | Some(Value::Null) => None,
            Some(Value::String(url)) if url.is_empty() => None,
            Some(Value::String(url)) => Some(url.as_str()),
            Some(_) => {
                return Err("set_proxy: proxy must be a string or null".into());
            }
        };
        self.client_hints
            .set_proxy_override(value)
            .map_err(|error| format!("set_proxy: {error}"))?;
        Ok(json!({
            "proxy": self.client_hints.proxy_override_label(),
            "active": self.client_hints.proxy_override_label().is_some(),
        }))
    }

    /// Wire the already-built browser-emulation surface to a single MCP tool.
    /// Timezone is pinned at session boot (and moved by `set_timezone`); every
    /// other knob flows through `BrowserStorage::configure_emulation`.
    fn set_emulation(&mut self, args: &Value) -> Result<Value, String> {
        if !args.is_object() {
            return Err("set_emulation: arguments must be an object".into());
        }
        if args.get("timezone").is_some() {
            return Err(
                "set_emulation: timezone is pinned at session boot; use set_timezone".into(),
            );
        }
        // The render-side BrowserEmulation is a strict schema: forward only
        // the fields it knows so an invalid key fails fast instead of being
        // silently dropped.
        let known = [
            "colorScheme",
            "reducedMotion",
            "forcedColors",
            "locale",
            "geolocation",
            "permissions",
            "extraHTTPHeaders",
            "httpCredentials",
            "animations",
        ];
        let mut emulation = serde_json::Map::new();
        for (key, value) in args.as_object().unwrap() {
            if key == "offline" {
                continue;
            }
            if !known.contains(&key.as_str()) {
                return Err(format!("set_emulation: unknown field '{key}'"));
            }
            emulation.insert(key.clone(), value.clone());
        }
        let payload = Value::Object(emulation).to_string();
        self.browsing_storage
            .configure_emulation(&payload)
            .map_err(|error| format!("set_emulation: {error}"))?;
        if let Some(offline) = args.get("offline") {
            let offline = offline
                .as_bool()
                .ok_or("set_emulation: offline must be a boolean")?;
            self.client_hints.network_conditions().set_offline(offline);
        }
        Ok(self.emulation_status())
    }

    /// Report the currently applied emulation state. HTTP credentials are
    /// reported as a masked object by the render-tier snapshot — the password
    /// is not echoed.
    fn emulation_status(&self) -> Value {
        let mut snapshot = self.browsing_storage.emulation_snapshot();
        snapshot["offline"] = json!(self.client_hints.network_conditions().is_offline());
        snapshot
    }

    // Render an HTML snapshot into an image (no browser). `snapshot` selects a
    // hydration-trail entry (index into the rendered-DOM history); omitted =
    // the current page. `format` is "png" (default) or "svg". `width`/`height`
    // override the session viewport for this call only. The page's external
    // `<link rel="stylesheet">` sheets are fetched (via the same client — so an
    // impersonated session pulls them with the real fingerprint + cookies) and
    // cascaded, unless `{ external_css: false }`. PNG comes back base64 (MCP
    // transports JSON text), SVG as the document string.
    async fn screenshot(&mut self, args: &Value) -> Result<Value, String> {
        self.screenshot_capture(args, |html, css, vp, images, options| {
            let scaled = capture_tools::pixel_size(vp.width, vp.height, options.device_scale)?;
            match arg_str(args, "format").unwrap_or("png") {
            "svg" => {
                let svg = raster::screenshot_svg_with_options(html, css, vp, images, options)?;
                Ok(json!({
                    "format": "svg", "mimeType": "image/svg+xml",
                    "width": scaled[0], "height": svg_height(&svg).unwrap_or(scaled[1]), "svg": svg,
                }))
            }
            "png" => {
                let png = raster::screenshot_png_with_options(html, css, vp, images, options)?;
                let (w, h) = png_dims(&png).unwrap_or((scaled[0], scaled[1]));
                Ok(json!({
                    "format": "png", "mimeType": "image/png",
                    "width": w, "height": h, "base64": BASE64.encode(&png),
                }))
            }
            other => Err(format!("screenshot: unknown format '{other}' (png|svg)")),
        }
        })
        .await
    }

    async fn screenshot_capture<T>(
        &mut self,
        args: &Value,
        capture: impl FnOnce(
            &str,
            &str,
            raster::Viewport,
            &raster::ImageAssets,
            &raster::ScreenshotOptions<'_>,
        ) -> Result<T, String>,
    ) -> Result<T, String> {
        let (html, canvases) = match args.get("snapshot").and_then(Value::as_u64) {
            Some(i) => {
                let html = self.dom_history.get(i as usize).cloned().ok_or_else(|| {
                    format!(
                        "screenshot: snapshot {i} out of range (have {})",
                        self.dom_history.len()
                    )
                })?;
                (
                    html,
                    self.canvas_history
                        .get(i as usize)
                        .cloned()
                        .unwrap_or_default(),
                )
            }
            None => (
                self.live_paint_html
                    .clone()
                    .unwrap_or(serialize_doc(self.tree()?)),
                Arc::clone(&self.canvases),
            ),
        };
        check_dimensions("screenshot", args)?;
        let vp = raster::Viewport {
            width: arg_u32(args, "width").unwrap_or(self.viewport.width),
            height: arg_u32(args, "height").unwrap_or(self.viewport.height),
        };
        let pixels = u64::from(vp.width) * u64::from(vp.height);
        if pixels > MAX_SCREENSHOT_PIXELS {
            return Err(format!(
                "screenshot: {}x{} exceeds the {MAX_SCREENSHOT_PIXELS}-pixel limit (16384x16384)",
                vp.width, vp.height
            ));
        }
        let device_scale = capture_tools::device_scale(args)?;
        capture_tools::pixel_size(vp.width, vp.height, device_scale)?;
        let want_css = args
            .get("external_css")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let sheets = if want_css {
            self.fetch_linked_sheets(&html).await
        } else {
            Vec::new()
        };
        let mut css: String = sheets.iter().map(|(_, body)| format!("{body}\n")).collect();
        // #634: turbo-dom-layout does not yet resolve the UA Canvas/CanvasText
        // keywords against color-scheme, so a page that leaves the root bg to
        // the UA always paints white. Prepend a UA-style default when the
        // caller requested dark emulation so the screenshot background and
        // the computed root style actually follow the scheme. Author styles
        // still win on specificity.
        if self.browsing_storage.emulation_snapshot()["colorScheme"].as_str() == Some("dark") {
            css = format!("html{{background:#121212;color:#ffffff;}}\n{css}");
        }
        // `<img>` + `background-image` bytes, fetched over the session client
        // (impersonation + cookies apply), unless `{ images: false }`.
        let want_images = args.get("images").and_then(Value::as_bool).unwrap_or(true);
        let images = if want_images {
            self.fetch_page_images(&html, &css).await
        } else {
            raster::ImageAssets::new()
        };
        // `full_page: true` grows the image to the full content height instead of
        // clipping to the viewport height (width still drives layout).
        let full_page = args
            .get("full_page")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // The page's `@font-face` faces, fetched over the session client, unless
        // `{ fonts: false }` (turbo-surf#142).
        let want_fonts = args.get("fonts").and_then(Value::as_bool).unwrap_or(true);
        let fonts = if want_fonts {
            self.fetch_page_fonts(&html, &sheets).await
        } else {
            None
        };
        // IDL `indeterminate` flags captured from the last render (turbo-dom#371):
        // the serialized HTML does not express them, so a static screenshot paints
        // plain checkboxes without this overlay.
        let idl_states =
            (!self.indeterminate_input_indices.is_empty()).then(|| raster::IdlStates {
                indeterminate_inputs: self.indeterminate_input_indices.iter().copied().collect(),
            });
        let mut options = raster::ScreenshotOptions::default();
        options.full_page = full_page;
        options.device_scale = device_scale;
        options.fonts = fonts.as_ref();
        options.idl_states = idl_states.as_ref();
        options.canvases = (!canvases.is_empty()).then_some(canvases.as_ref());
        options.media = self
            .browsing_storage
            .screenshot_media_for_sources(&html, &css, vp.width, vp.height)?;
        capture(&html, &css, vp, &images, &options)
    }

    // Fetch the page's `<link rel="stylesheet">` sheets and concatenate their
    // bodies in source order, resolving each href against the current page URL
    // via the session client (impersonation + cookies apply). Failures + non-URL
    // hrefs are skipped; the count is capped so a hostile page can't fan out.
    // Each fetched sheet is kept with its URL: its `@font-face` sources resolve against it.
    async fn fetch_linked_sheets(&mut self, html: &str) -> Vec<(String, String)> {
        const MAX_SHEETS: usize = 40;
        let base = self.url.clone();
        let mut sheets = Vec::new();
        for href in raster::stylesheet_hrefs(html).into_iter().take(MAX_SHEETS) {
            let Some(url) = turbo_surf_core::url::resolve(&base, &href) else {
                continue;
            };
            if let Ok(body) = self.fetch_resource_body(&url, Destination::Style).await {
                sheets.push((url, body));
            }
        }
        sheets
    }

    // The page's `@font-face` faces for the static screenshot (turbo-surf#142): the rules
    // of its `<style>` blocks (resolved against the page URL) and of its fetched sheets
    // (against each sheet's URL), each face's first `url()` source that fetches and parses
    // (WOFF / WOFF2 unwrapped), registered over the bundled faces the screenshot otherwise
    // uses. `None` when the page declares no face. Capped so a hostile page can't fan out.
    async fn fetch_page_fonts(
        &mut self,
        html: &str,
        sheets: &[(String, String)],
    ) -> Option<turbo_dom_layout::FontRegistry> {
        const MAX_FACES: usize = 20;
        let tree = Tree::parse(html);
        let inline = tree
            .query_selector_all("style")
            .iter()
            .map(|&style| tree.text_content(style))
            .collect::<Vec<_>>()
            .join("\n");
        let page = (self.url.clone(), inline);
        let sources: Vec<_> = std::iter::once(&page)
            .chain(sheets)
            .flat_map(|(base, css)| {
                turbo_surf_render::font_face_sources(css)
                    .into_iter()
                    .map(move |source| (base.clone(), source))
            })
            .take(MAX_FACES)
            .collect();
        if sources.is_empty() {
            return None;
        }
        let mut registry = turbo_dom_layout::FontRegistry::new();
        for (base, source) in sources {
            if let Some(face) = self.fetch_font_face(&base, &source).await {
                registry.add(face);
            }
        }
        Some(registry)
    }

    // A face's first `url()` source that fetches and parses, as Chrome tries them in order.
    async fn fetch_font_face(
        &mut self,
        base: &str,
        source: &turbo_surf_render::WebFontSource,
    ) -> Option<turbo_dom_layout::text::FontFace> {
        for reference in &source.urls {
            let Some(url) = turbo_surf_core::url::resolve(base, reference) else {
                continue;
            };
            let Ok(bytes) = self.fetch_asset_bytes(&url, Destination::Font).await else {
                continue;
            };
            if let Some(face) = turbo_surf_render::web_font_face(&bytes, source) {
                return Some(face);
            }
        }
        None
    }

    // Fetch the page's `<img>` + `background-image` bytes, keyed by their raw
    // reference (the resolver key the raster expects), resolving each against the
    // current page URL via the session client. Non-URL / `data:` refs and fetch
    // failures are skipped; the count is capped so a hostile page can't fan out.
    async fn fetch_page_images(&mut self, html: &str, css: &str) -> raster::ImageAssets {
        const MAX_IMAGES: usize = 60;
        let base = self.url.clone();
        let mut assets = raster::ImageAssets::new();
        // `<img>`/inline-style/`<style>`-block refs from the HTML, plus
        // `background-image` refs from the external `<link>` stylesheets — the layout
        // paints those backgrounds, but a HTML-only scan never fetches their bytes.
        let names = raster::image_urls(html)
            .into_iter()
            .chain(raster::image_urls_in_css(css))
            .take(MAX_IMAGES);
        let mut seen = std::collections::HashSet::new();
        for name in names {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(url) = turbo_surf_core::url::resolve(&base, &name) else {
                continue;
            };
            if let Ok(bytes) = self.fetch_image_bytes(&url).await {
                assets.insert(name, bytes);
            }
        }
        assets
    }

    // Fetch a single resource as raw bytes (no charset decode — image data must
    // survive verbatim) over the session client/jar/profile.
    async fn fetch_image_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
        self.fetch_asset_bytes(url, Destination::Image).await
    }

    // An image or font subresource's raw bytes: a no-cors image request, or the CORS-mode
    // request Chrome makes for a font.
    async fn fetch_asset_bytes(
        &mut self,
        url: &str,
        destination: Destination,
    ) -> Result<Vec<u8>, String> {
        self.requests.push(url.to_string());
        let hints = self.profile_hints();
        let profile = self.profile_for(url);
        let storage_effects = self.browsing_storage.response_storage_effects();
        let opts = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            allow_non_html: true,
            context: Some(RequestContext::resource(
                &self.url,
                destination,
                if destination == Destination::Font {
                    RequestMode::Cors
                } else {
                    RequestMode::NoCors
                },
            )),
            client_hints: Some(&hints),
            headers: self.request_headers_for(url),
            now: sidecar_tools::now_ms(),
            jar: Some(&mut self.jar),
            profile: Some(&profile),
            ..Default::default()
        };
        Ok(fetch_bytes(url, opts).await.map_err(|e| e.to_string())?.1)
    }

    // Report the active stealth posture: the per-host fingerprint profile this
    // session would send, whether a challenge solver is wired, and the pool size.
    fn stealth_status(&self) -> Value {
        let key = if self.url.is_empty() {
            "about:blank"
        } else {
            &self.url
        };
        let p = self.profile_for(key);
        json!({
            "profile": {
                "userAgent": p.user_agent,
                "platform": p.nav_platform,
                "chromeMajor": p.chrome_major,
                "acceptLanguage": p.accept_language,
            },
            "solver": self.solver.as_ref().map(|s| s.name()),
            "poolSize": fingerprint::pool_size(),
            "timezone": self.timezone_status,
            "renderFingerprintOverrides": if self.fingerprint.is_empty() {
                json!({})
            } else {
                serde_json::from_str(&self.fingerprint).unwrap_or(json!({}))
            },
            "emulation": self.emulation_status(),
            "proxy": {
                "override": self.client_hints.proxy_override_label(),
                "active": self.client_hints.proxy_override_label().is_some(),
            },
        })
    }

    async fn fetch_body(&mut self, url: &str) -> Result<String, String> {
        self.fetch_resource_body(url, Destination::Empty).await
    }

    async fn fetch_resource_body(
        &mut self,
        url: &str,
        destination: Destination,
    ) -> Result<String, String> {
        Ok(self.fetch_resource(url, destination).await?.html)
    }

    async fn fetch_resource(
        &mut self,
        url: &str,
        destination: Destination,
    ) -> Result<turbo_surf_core::net::FetchResult, String> {
        self.requests.push(url.to_string());
        let hints = self.profile_hints();
        let profile = self.profile_for(url);
        let storage_effects = self.browsing_storage.response_storage_effects();
        let opts = FetchOptions {
            response_side_effects: Some(storage_effects.as_ref()),
            allow_non_html: true,
            context: Some(RequestContext::resource(
                &self.url,
                destination,
                if matches!(destination, Destination::Style | Destination::Script) {
                    RequestMode::NoCors
                } else {
                    RequestMode::Cors
                },
            )),
            client_hints: Some(&hints),
            headers: self.request_headers_for(url),
            now: sidecar_tools::now_ms(),
            jar: Some(&mut self.jar),
            profile: Some(&profile),
            ..Default::default()
        };
        fetch_html(url, opts)
            .await
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod timezone_integration_tests {
    use super::*;

    #[test]
    fn timezone_tool_is_advertised_once_without_document_addressing() {
        let advertised = tools();
        let matches: Vec<_> = advertised["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|tool| tool["name"] == "set_timezone")
            .collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(*matches[0], timezone_tools::schema());
        assert_eq!(
            matches[0]["inputSchema"]["properties"]["target"],
            Value::Null
        );
        assert_eq!(
            matches[0]["inputSchema"]["properties"]["frame"],
            Value::Null
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fresh_status_uses_native_default_and_new_named_sessions_do_not_inherit_override() {
        let mut root = Session::new();
        let initial = call_tool(&mut root, "stealth_status", &json!({}))
            .await
            .unwrap();
        assert!(!initial["timezone"]["timezone"].as_str().unwrap().is_empty());
        assert_eq!(initial["timezone"]["scope"], "isolate");
        assert_ne!(initial["timezone"]["source"], "explicit");
        assert_eq!(root.timezone_status.as_ref(), Some(&initial["timezone"]));
        call_tool(&mut root, "set_timezone", &json!({"timezone":"UTC"}))
            .await
            .unwrap();
        call_tool(&mut root, "session_create", &json!({"name":"fresh"}))
            .await
            .unwrap();
        let named = call_tool(
            &mut root,
            "stealth_status",
            &json!({"session_name":"fresh"}),
        )
        .await
        .unwrap();
        assert_eq!(named["timezone"], initial["timezone"]);
        assert!(root.named_sessions["fresh"].timezone.get().is_none());
        assert_eq!(root.timezone.get().as_deref(), Some("UTC"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn static_eval_sets_timezone_without_running_authored_scripts() {
        let mut session = Session::new();
        session.load(
            "https://timezone.test/",
            "<body><script>throw Error('authored scripts must stay inert')</script></body>",
        );
        call_tool(
            &mut session,
            "set_timezone",
            &json!({"timezone":"America/New_York"}),
        )
        .await
        .unwrap();
        assert_eq!(
            session
                .eval_js("new Date('2026-01-01T00:00:00Z').getTimezoneOffset()")
                .unwrap(),
            json!("300")
        );
        call_tool(
            &mut session,
            "set_timezone",
            &json!({"timezone":"Asia/Kolkata"}),
        )
        .await
        .unwrap();
        assert_eq!(
            session
                .eval_js("new Date('2026-01-01T00:00:00Z').getTimezoneOffset()")
                .unwrap(),
            json!("-330")
        );
    }
}

#[cfg(test)]
mod request_context_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(flavor = "current_thread")]
    async fn session_hydration_retains_hints_cookies_and_script_source_order() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut chunk = [0; 1024];
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..n]);
                    if bytes.windows(4).any(|s| s == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&bytes);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                requests.push(
                    request
                        .lines()
                        .skip(1)
                        .filter_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            Some((name.to_ascii_lowercase(), value.trim().to_string()))
                        })
                        .collect::<BTreeMap<String, String>>(),
                );
                let (body, extra) = if path == "/external.js" {
                    (
                        "window.order.push(2);document.cookie='earned=yes; Path=/';",
                        "",
                    )
                } else {
                    ("<body><script>window.order=[1]</script><script src='/external.js'></script><script>window.order.push(3);document.body.setAttribute('data-order',window.order.join(''));document.body.setAttribute('data-cookie',document.cookie)</script></body>", "Accept-CH: Sec-CH-UA-Arch\r\nSet-Cookie: secret=server; HttpOnly; Path=/\r\n")
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}", body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            requests
        });
        let mut session = Session::new();
        session.mode = "js".into();
        session.bypass_consent = Some(false);
        session.goto(&format!("{base}/")).await.unwrap();
        let html = serialize_doc(session.tree().unwrap());
        assert!(html.contains("data-order=\"123\""), "{html}");
        assert!(html.contains("data-cookie=\"earned=yes\""), "{html}");
        let cookie = session.jar.cookie_header(&base, 0.0);
        assert!(cookie.contains("secret=server"), "{cookie}");
        assert!(cookie.contains("earned=yes"), "{cookie}");
        let requests = tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(requests[0]["sec-fetch-dest"], "document");
        assert!(!requests[0].contains_key("sec-ch-ua-arch"));
        let script = &requests[1];
        assert_eq!(script["sec-fetch-dest"], "script");
        assert_eq!(script["sec-fetch-mode"], "no-cors");
        assert!(script.contains_key("sec-ch-ua-arch"));
        assert_eq!(script["cookie"], "secret=server");
        assert!(!script.contains_key("origin"));
        assert!(!script.contains_key("upgrade-insecure-requests"));
    }
}

// Fetch returning (final_url, html, status) — small adapter over net.
async fn fetch_html_with(
    url: &str,
    opts: FetchOptions<'_>,
) -> Result<(String, String, u16), String> {
    let res = fetch_html(url, opts).await.map_err(|e| e.to_string())?;
    Ok((res.final_url, res.html, res.status))
}

// Document responses retain final-hop policy headers across consent/challenge refetches.
async fn fetch_document_with(
    url: &str,
    mut opts: FetchOptions<'_>,
) -> Result<
    (
        String,
        String,
        u16,
        Vec<(String, String)>,
        turbo_surf_render::DocumentResponseMetadata,
    ),
    String,
> {
    let context = opts.context.clone().unwrap_or_default();
    let metadata = std::sync::Mutex::new(
        turbo_surf_render::DocumentResponseMetadata::from_request(200, &context, url),
    );
    let prior = opts.response_policy;
    let policy = |context: &RequestContext, target: &str, headers: &[(String, String)]| {
        *metadata.lock().unwrap() =
            turbo_surf_render::DocumentResponseMetadata::from_request(200, context, target);
        prior.is_none_or(|prior| prior(context, target, headers))
    };
    opts.response_policy = Some(&policy);
    let res = fetch_html(url, opts)
        .await
        .map_err(|error| error.to_string())?;
    let mut metadata = metadata.into_inner().unwrap();
    metadata.status = res.status;
    Ok((res.final_url, res.html, res.status, res.headers, metadata))
}

// The (width, height) in a PNG's IHDR (big-endian at bytes 16..24), so the
// screenshot reply reports the real image size — important for `full_page`,
// where the height is the content height, not the viewport.
fn png_dims(png: &[u8]) -> Option<(u32, u32)> {
    let b = png.get(16..24)?;
    let w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let h = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
    Some((w, h))
}

// The `height="N"` of the raster's SVG `<svg>` header (the raster emits an
// integer px height), for the same `full_page`-aware size reporting as PNG.
fn svg_height(svg: &str) -> Option<u32> {
    let at = svg.find("height=\"")? + "height=\"".len();
    let rest = &svg[at..];
    let end = rest.find('"')?;
    rest[..end].trim().parse().ok()
}

// FNV-1a (64-bit) over a string — the Akamai script-hash seed for analyze_akamai.
fn fnv_hex(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

// Persist a working Akamai sensor locally so it can be reused while valid. Dir is
// `TURBO_SURF_SENSOR_DIR` (default `./akamai-sensors`); file is keyed by script
// hash + version. Returns the path written, or None on failure (best-effort).
fn save_sensor(script_hash: &str, version: &str, sensor: &str, page_url: &str) -> Option<String> {
    let dir = std::env::var("TURBO_SURF_SENSOR_DIR").unwrap_or_else(|_| "akamai-sensors".into());
    std::fs::create_dir_all(&dir).ok()?;
    let path = format!("{dir}/{script_hash}-{version}.json");
    let blob = json!({
        "scriptHash": script_hash,
        "version": version,
        "pageUrl": page_url,
        "sensor_data": sensor,
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&blob).ok()?).ok()?;
    Some(path)
}

fn title_of(tree: &Tree) -> String {
    tree.query_selector("title")
        .map(|h| tree.text_content(h).trim().to_string())
        .unwrap_or_default()
}

fn serialize_doc(tree: &Tree) -> String {
    serialize_inner(tree, tree.root())
}

// --- tool registry ----------------------------------------------------------

/// `tools/list` descriptors (name + one-line description + minimal input schema).
// A compact Playwright-shaped API defined over the render isolate's live `document`
// (rtdom). Backs the `run_playwright` tool — a script using `page`/`locator`/`getBy*`/
// `expect` runs against the engine, no browser. `console.*` is captured into __LOGS;
// `test(...)` blocks are collected and run by the wrapper. goto inside a script does a
// best-effort no-JS re-fetch+reparse (load the initial page via the tool's `url`/mode
// for SPA hydration).
const PLAYWRIGHT_PRELUDE: &str = r###"
(function(){
  globalThis.__LOGS = [];
  var cap = function(){ try { globalThis.__LOGS.push(Array.prototype.map.call(arguments, String).join(' ')); } catch(e){} };
  globalThis.console = { log: cap, info: cap, warn: cap, error: cap, debug: function(){} };
  var TID = globalThis.__TESTID_ATTR || 'data-testid';
  var norm = function(s){ return String(s==null?'':s).replace(/ /g,' ').replace(/\s+/g,' ').trim(); };
  function cssq(v){ return '"' + String(v).replace(/"/g,'\\"') + '"'; }
  function mk(getEls){
    return {
      _get: getEls,
      first: function(){ return mk(function(){ var e=getEls(); return e.length?[e[0]]:[]; }); },
      last: function(){ return mk(function(){ var e=getEls(); return e.length?[e[e.length-1]]:[]; }); },
      nth: function(i){ return mk(function(){ var e=getEls(); return e[i]?[e[i]]:[]; }); },
      locator: function(s){ return mk(function(){ var out=[]; getEls().forEach(function(el){ Array.prototype.push.apply(out, Array.prototype.slice.call(el.querySelectorAll(s))); }); return out; }); },
      getByTestId: function(id){ return this.locator('['+TID+'='+cssq(id)+']'); },
      count: function(){ return Promise.resolve(getEls().length); },
      _one: function(){ var e=getEls(); if(!e.length) throw new Error('locator matched no elements'); return e[0]; },
      textContent: function(){ var e=getEls(); return Promise.resolve(e.length? e[0].textContent : null); },
      innerText: function(){ var e=getEls(); return Promise.resolve(e.length? norm(e[0].textContent) : ''); },
      getAttribute: function(n){ var e=getEls(); return Promise.resolve(e.length? e[0].getAttribute(n) : null); },
      inputValue: function(){ var e=getEls(); return Promise.resolve(e.length? (e[0].value!=null?e[0].value:'') : ''); },
      isVisible: function(){ return Promise.resolve(getEls().length>0); },
      isChecked: function(){ var e=getEls(); return Promise.resolve(e.length? !!e[0].checked : false); },
      fill: function(v){ this._one().value = v; return Promise.resolve(); },
      type: function(v){ this._one().value = v; return Promise.resolve(); },
      check: function(){ this._one().checked = true; return Promise.resolve(); },
      uncheck: function(){ this._one().checked = false; return Promise.resolve(); },
      click: function(){ var el=this._one(); if (el.click) el.click(); return Promise.resolve(); },
    };
  }
  var byCss = function(s){ return mk(function(){ return Array.prototype.slice.call(document.querySelectorAll(s)); }); };
  var byPred = function(pred){ return mk(function(){ return Array.prototype.slice.call(document.querySelectorAll('*')).filter(pred); }); };
  globalThis.page = {
    goto: function(u){ return fetch(u).then(function(r){ return r.text(); }).then(function(b){
        try { var m=/<body[^>]*>([\s\S]*?)<\/body>/i.exec(b); if (document.body) document.body.innerHTML = m? m[1] : b; } catch(e){}
        return { status: function(){ return 200; }, ok: function(){ return true; }, url: function(){ return u; } };
      }); },
    locator: byCss,
    getByTestId: function(id){ return byCss('['+TID+'='+cssq(id)+']'); },
    getByRole: function(r, o){ var name = o && o.name; return byPred(function(el){ var role=el.getAttribute('role')||IMPLICIT_ROLE(el); if (role!==r) return false; if (name==null) return true; return norm(el.textContent).indexOf(norm(name))>=0 || (el.getAttribute('aria-label')||'').indexOf(name)>=0; }); },
    getByText: function(t){ return byPred(function(el){ return norm(el.textContent).indexOf(norm(t))>=0; }); },
    getByLabel: function(t){ return byCss('[aria-label='+cssq(t)+']'); },
    getByPlaceholder: function(t){ return byCss('[placeholder*='+cssq(t)+']'); },
    title: function(){ var e=document.querySelector('title'); return Promise.resolve(e? e.textContent : ''); },
    content: function(){ return Promise.resolve(document.documentElement ? document.documentElement.outerHTML : ''); },
    innerText: function(s){ return byCss(s).innerText(); },
    url: function(){ return globalThis.location ? globalThis.location.href : ''; },
    fill: function(s,v){ return byCss(s).fill(v); },
    click: function(s){ return byCss(s).click(); },
    check: function(s){ return byCss(s).check(); },
    waitForTimeout: function(){ return Promise.resolve(); },
    waitForLoadState: function(){ return Promise.resolve(); },
    waitForURL: function(){ return Promise.resolve(); },
    waitForSelector: function(s){ return Promise.resolve(byCss(s)); },
  };
  function IMPLICIT_ROLE(el){ var t=(el.tagName||'').toLowerCase(); return ({a:'link',button:'button',h1:'heading',h2:'heading',h3:'heading',nav:'navigation',input:'textbox',select:'combobox'})[t] || ''; }
  function assert(pass, msg){ if(!pass) throw new Error(msg); }
  globalThis.expect = function(v){
    var make = function(neg){ return {
      get not(){ return make(!neg); },
      toBeVisible: function(){ return v.count().then(function(c){ assert((c>0)!==neg, 'expected element to be visible'); }); },
      toBeHidden: function(){ return v.count().then(function(c){ assert((c===0)!==neg, 'expected element to be hidden'); }); },
      toHaveCount: function(n){ return v.count().then(function(c){ assert((c===n)!==neg, 'expected count '+n+', got '+c); }); },
      toHaveText: function(s){ return v.textContent().then(function(t){ t=norm(t); var p=(s instanceof RegExp)?s.test(t):(t===norm(s)); assert(p!==neg, 'expected text '+s+', got "'+t+'"'); }); },
      toContainText: function(s){ return v.textContent().then(function(t){ t=norm(t); var p=(s instanceof RegExp)?s.test(t):(t.indexOf(norm(s))>=0); assert(p!==neg, 'expected text to contain '+s+', got "'+t+'"'); }); },
      toHaveValue: function(s){ return v.inputValue().then(function(got){ var p=(s instanceof RegExp)?s.test(got):(got===s); assert(p!==neg, 'expected value '+s+', got "'+got+'"'); }); },
      toHaveAttribute: function(n, val){ return v.getAttribute(n).then(function(got){ var p=(val===undefined)?got!==null:got===val; assert(p!==neg, 'expected attribute '+n+'='+val+', got '+got); }); },
      toBeChecked: function(){ return v.isChecked().then(function(c){ assert(c!==neg, 'expected element to be checked'); }); },
      toBe: function(x){ assert((v===x)!==neg, 'expected '+x+', got '+v); },
      toEqual: function(x){ assert((JSON.stringify(v)===JSON.stringify(x))!==neg, 'expected equal'); },
      toContain: function(x){ assert(((typeof v==='string'? v.indexOf(x)>=0 : (Array.isArray(v)&&v.indexOf(x)>=0)))!==neg, 'expected to contain '+x); },
      toBeTruthy: function(){ assert((!!v)!==neg, 'expected truthy'); },
      toBeFalsy: function(){ assert((!v)!==neg, 'expected falsy'); },
      toBeNull: function(){ assert((v===null)!==neg, 'expected null'); },
      toBeGreaterThan: function(n){ assert((v>n)!==neg, 'expected > '+n); },
      toBeLessThan: function(n){ assert((v<n)!==neg, 'expected < '+n); },
    }; };
    return make(false);
  };
  globalThis.__TESTS = [];
  globalThis.test = function(name, fn){ globalThis.__TESTS.push({ name: name, fn: fn }); };
  globalThis.test.describe = function(n, fn){ if (fn) fn(); };
  globalThis.test.skip = function(){};
  globalThis.test.beforeEach = function(){}; globalThis.test.afterEach = function(){};
  globalThis.test.beforeAll = function(){}; globalThis.test.afterAll = function(){};
})();
"###;

async fn tool_run_playwright(session: &mut Session, args: &Value) -> Result<Value, String> {
    let script = arg_str(args, "script").ok_or("run_playwright: missing 'script'")?;
    let test_id = arg_str(args, "testIdAttribute").unwrap_or("data-testid");
    if let Some(url) = arg_str(args, "url") {
        session.goto(url).await?; // honors session.mode (hydrates SPA when a JS mode is set)
    }
    let (html, base) = {
        let tree = session.tree()?;
        let html = serialize_inner(tree, tree.root());
        let base = if session.url.is_empty() {
            "about:blank".to_string()
        } else {
            session.url.clone()
        };
        (html, base)
    };
    // Frame: config + prelude + the user's script (+ run any test() blocks) → __RESULT.
    let program = format!(
        "globalThis.__TESTID_ATTR={};\n{}\nglobalThis.__RESULT='';(async function(){{ try {{\n{}\n; if (globalThis.__TESTS && globalThis.__TESTS.length) {{ for (var i=0;i<globalThis.__TESTS.length;i++) {{ await globalThis.__TESTS[i].fn({{ page: globalThis.page, expect: globalThis.expect }}); }} }} globalThis.__RESULT = JSON.stringify({{ ok:true, ran:(globalThis.__TESTS||[]).map(function(t){{return t.name;}}), logs:globalThis.__LOGS }}); }} catch (e) {{ globalThis.__RESULT = JSON.stringify({{ ok:false, error:String((e&&e.stack)||e), logs:globalThis.__LOGS }}); }} }})();",
        serde_json::to_string(test_id).unwrap_or_else(|_| "\"data-testid\"".into()),
        PLAYWRIGHT_PRELUDE,
        script,
    );
    let out = turbo_surf_render::eval_async_with_options(
        &html,
        &base,
        &program,
        turbo_surf_render::PageSessionOptions {
            identity: Some(session.render_identity()?),
            timezone: session.timezone.get(),
            ..Default::default()
        },
    )
    .await?;
    serde_json::from_str(&out).map_err(|e| format!("run_playwright: bad result ({e}); raw={out}"))
}

// One-shot `goto` + `markdown`: fetch a URL and return its rendered markdown in a
// single call, so a caller can treat surf as stateless instead of driving a
// `goto` then `markdown` pair over a long-lived session. It composes the same
// internals those two tools use — no new behaviour. `mode` (opt-in) selects the JS
// render tier for this fetch; `links:true` also returns the page's absolute links.
async fn tool_fetch_markdown(session: &mut Session, args: &Value) -> Result<Value, String> {
    let url = arg_str(args, "url").ok_or("fetch_markdown: missing 'url'")?;
    // Opt-in only: leave the session's current tier untouched when unset.
    if let Some(mode) = arg_str(args, "mode") {
        session.mode = mode.to_string();
    }
    // `goto` already yields { url, status, title }; extend it with the content.
    let mut out = session.goto(url).await?;
    let tree = session.tree()?;
    let base = session.url.clone();
    out["markdown"] = json!(view::markdown(tree, tree.root(), &base));
    if args.get("links").and_then(Value::as_bool).unwrap_or(false) {
        out["links"] = json!(view::links(tree, &base));
    }
    Ok(out)
}

// Concurrent, order-preserving, no-JS sibling of `fetch_markdown`: fetch + parse
// + render markdown for each URL. A per-URL failure lands as `{url,error}` and
// never aborts the batch (mirroring `turbo_surf_page::batch`'s per-URL `Err`).
// It runs its own bounded loop rather than routing through `page::batch` — that
// path returns `crawl::Nav`, which discards the parse tree we render markdown off.
async fn tool_fetch_markdown_batch(args: &Value) -> Result<Value, String> {
    use futures_util::stream::{self, StreamExt};
    let urls: Vec<String> = args
        .get("urls")
        .and_then(Value::as_array)
        .ok_or("fetch_markdown_batch: missing 'urls' array")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let concurrency = args.get("concurrency").and_then(Value::as_u64).unwrap_or(4) as usize;
    let want_links = args.get("links").and_then(Value::as_bool).unwrap_or(false);
    let out: Vec<Value> = stream::iter(urls)
        .map(|url| async move {
            match fetch_markdown_entry(&url, want_links).await {
                Ok(entry) => entry,
                Err(e) => json!({ "url": url, "error": e }),
            }
        })
        .buffered(concurrency.max(1))
        .collect()
        .await;
    Ok(json!(out))
}

// Fetch + parse + render markdown for one URL (the batch's per-URL unit). The
// tree is kept locally so markdown/links render off the same parse — hence the
// self-contained fetch instead of `page::batch`, whose `Nav` drops the tree.
async fn fetch_markdown_entry(url: &str, want_links: bool) -> Result<Value, String> {
    let opts = FetchOptions {
        allow_non_html: true,
        ..Default::default()
    };
    let res = fetch_html(url, opts).await.map_err(|e| e.to_string())?;
    let tree = Tree::parse(&res.html);
    let base = res.final_url;
    let mut entry = json!({
        "url": base,
        "status": res.status,
        "title": title_of(&tree),
        "markdown": view::markdown(&tree, tree.root(), &base),
    });
    if want_links {
        entry["links"] = json!(view::links(&tree, &base));
    }
    Ok(entry)
}

// --- web search (SERP scrape) -----------------------------------------------

// A declarative parse strategy: everything the interpreter needs to build a SERP
// query URL and pull organic results out of the response — all DATA, no engine
// selector lives in compiled code. Loaded from the bundled `search-strategies.json`,
// a user strategies dir, or `web_search_load_strategy` at runtime (see the registry).
#[derive(Clone, Debug, serde::Deserialize)]
struct Strategy {
    /// The id callers pass as `engine`.
    engine: String,
    /// The dated markup snapshot this strategy targets (informational).
    #[serde(default)]
    version: String,
    /// `{query}` (%-encoded), `{limit}`, `{base}` are interpolated into this.
    query_url: String,
    /// "html" (selectors) | "json" (`json_path`). Defaults to html.
    #[serde(default = "default_html_format")]
    format: String,
    /// Fetch tier: "no-js" | "fast" | "secure". Empty == no-js. fast/secure render
    /// the SERP's own JS on a throwaway session before parsing.
    #[serde(default)]
    mode: String,
    /// Extra request headers applied to the SERP fetch (per-strategy, data-driven — e.g. a
    /// `Referer` + `sec-fetch-site` that make the request look like a real in-site navigation).
    /// Merged over the impersonate/rustls defaults. Empty for most engines.
    #[serde(default)]
    headers: BTreeMap<String, String>,
    /// Hosts to treat as engine-internal (nav/asset/account links) in the `structural` extractor,
    /// so they're never emitted as organic results. A pattern starting with `.` matches as a
    /// substring (e.g. `.google.`), otherwise as a host suffix (e.g. `gstatic.com`). Data-driven
    /// per engine — empty means no filtering (the `structural` format is not google-only).
    #[serde(default)]
    internal_hosts: Vec<String>,
    // --- html strategies: selectors, `title`/`link`/`snippet` scoped to `result_container` ---
    #[serde(default)]
    result_container: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    link: String,
    /// Optional: unwrap `/url?<param>=<real>` or `//host/l/?<param>=<real>` redirect
    /// wrappers (Google `q`, DuckDuckGo `uddg`).
    #[serde(default)]
    link_redirect_param: Option<String>,
    #[serde(default)]
    snippet: Option<String>,
    // --- json strategies (searxng, …): dotted paths into the response ---
    #[serde(default)]
    json_path: Option<JsonPath>,
}

// The response shape for a `format:"json"` engine: `results` is the (dot-pathed)
// array of hits; `title`/`url`/`snippet` are dot-paths within each hit.
#[derive(Clone, Debug, serde::Deserialize)]
struct JsonPath {
    results: String,
    title: String,
    url: String,
    #[serde(default)]
    snippet: Option<String>,
}

fn default_html_format() -> String {
    "html".to_string()
}

impl Strategy {
    // Load-time validation for `web_search_load_strategy`: engine id + a `{query}` slot
    // are always required; the rest depends on `format`.
    fn validate(&self) -> Result<(), String> {
        if self.engine.trim().is_empty() {
            return Err("web_search_load_strategy: 'engine' must be non-empty".into());
        }
        if !self.query_url.contains("{query}") {
            return Err("web_search_load_strategy: 'query_url' must contain '{query}'".into());
        }
        match self.format.as_str() {
            "json" => {
                let jp = self
                    .json_path
                    .as_ref()
                    .ok_or("web_search_load_strategy: format 'json' requires 'json_path'")?;
                if jp.results.is_empty() || jp.title.is_empty() || jp.url.is_empty() {
                    return Err(
                        "web_search_load_strategy: 'json_path' needs results/title/url".into(),
                    );
                }
            }
            "html" => {
                if self.result_container.is_empty() || self.title.is_empty() || self.link.is_empty()
                {
                    return Err("web_search_load_strategy: format 'html' requires \
                                result_container/title/link"
                        .into());
                }
            }
            // Classname-free structural extraction (google): no selectors to validate.
            "structural" => {}
            other => {
                return Err(format!(
                    "web_search_load_strategy: unknown format '{other}' (html|json|structural)"
                ))
            }
        }
        Ok(())
    }
}

// One organic search hit. `snippet` is omitted from the JSON when the markup
// carried none, so the reply stays `[{title,url,snippet?}]`.
#[derive(Debug)]
struct SearchResult {
    title: String,
    url: String,
    snippet: Option<String>,
}

impl SearchResult {
    fn to_json(&self) -> Value {
        let mut o = json!({ "title": self.title, "url": self.url });
        if let Some(s) = &self.snippet {
            o["snippet"] = json!(s);
        }
        o
    }
}

// --- the interpreter (pure; no network) -------------------------------------

// Percent-encode a query string for a URL query value (spaces → `+`).
fn encode_query(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

// Collapse runs of whitespace to single spaces + trim — SERP markup is padded
// with newlines/indentation we don't want in titles/snippets.
fn norm_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// Build the fetch URL from a strategy's `query_url` template. `{query}` is
// %-encoded, `{limit}` is the count, `{base}` is the (trailing-slash-trimmed)
// instance root — an error if the template needs `{base}` but none was given.
fn build_query_url(
    strategy: &Strategy,
    query: &str,
    limit: usize,
    base: Option<&str>,
) -> Result<String, String> {
    let mut url = strategy.query_url.clone();
    if url.contains("{base}") {
        let base = base
            .ok_or_else(|| format!("web_search: engine '{}' requires 'base'", strategy.engine))?;
        url = url.replace("{base}", base.trim_end_matches('/'));
    }
    url = url.replace("{query}", &encode_query(query));
    url = url.replace("{limit}", &limit.to_string());
    Ok(url)
}

// PURE result parser: a fetched SERP body → organic results, rank order, capped at
// `limit`. Kept free of the network so it's unit-testable off saved fixtures.
fn parse_serp(strategy: &Strategy, body: &str, limit: usize) -> Vec<SearchResult> {
    match strategy.format.as_str() {
        "json" => parse_json_serp(strategy, body, limit),
        "structural" => parse_structural_serp(strategy, body, limit),
        _ => parse_html_serp(strategy, body, limit),
    }
}

/// True when `url`'s host matches one of the strategy's engine-internal host patterns
/// (nav/asset/account links) — never an organic result, so it's filtered out of the structural
/// pass. A pattern starting with `.` is a substring match (e.g. `.google.`), otherwise a host
/// suffix (e.g. `gstatic.com`). An empty list means no filtering.
fn is_serp_internal_host(url: &str, internal_hosts: &[String]) -> bool {
    let host = turbo_surf_core::url::host_of(url).unwrap_or_default();
    internal_hosts.iter().any(|p| {
        if p.starts_with('.') {
            host.contains(p.as_str()) // e.g. ".google." matches policies.google.de
        } else {
            host == *p || host.ends_with(&format!(".{p}"))
        }
    })
}

/// Classname-free organic-result extraction — for engines whose result container/title classes
/// are obfuscated and rotate frequently (google), making a selector strategy brittle. The stable
/// STRUCTURE doesn't change: an organic result is an `<a href="http…">` that CONTAINS an `<h3>`
/// (its title) and points off-site. We walk those anchors, take the h3 text as the title and the
/// anchor href as the URL, skip the strategy's engine-internal hosts, and dedup by URL.
fn parse_structural_serp(strategy: &Strategy, html: &str, limit: usize) -> Vec<SearchResult> {
    let tree = Tree::parse(html);
    let mut out: Vec<SearchResult> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for &a in tree.query_selector_all("a[href]").iter() {
        if out.len() >= limit {
            break;
        }
        let href = tree.get_attribute(a, "href").unwrap_or_default();
        let url = href.trim();
        if !url.starts_with("http") || is_serp_internal_host(url, &strategy.internal_hosts) {
            continue;
        }
        // The title-carrying <h3> must be INSIDE this anchor (the organic-result shape).
        let Some(h3) = find_desc(&tree, a, "h3") else {
            continue;
        };
        let title = norm_ws(&tree.text_content(h3));
        if title.is_empty() || !seen.insert(url.to_string()) {
            continue;
        }
        out.push(SearchResult {
            title,
            url: url.to_string(),
            snippet: None,
        });
    }
    out
}

// First descendant of `container` matching `selector` (scoped: we only walk the
// container's subtree, so `matches`' ancestor-aware combinators stay in-container).
fn find_desc(tree: &Tree, container: Handle, selector: &str) -> Option<Handle> {
    tree.descendants(container)
        .into_iter()
        .find(|&h| tree.matches(h, selector))
}

// Unwrap an engine redirect href to the real destination when the strategy names a
// wrapper param: DuckDuckGo's `//duckduckgo.com/l/?uddg=<enc-url>` and Google's
// `/url?q=<enc-url>` carry the target in that query param. No param (or the param
// absent from the href) → the href is already the real URL.
fn decode_redirect(param: Option<&str>, href: &str) -> Option<String> {
    let Some(key) = param else {
        return Some(href.to_string());
    };
    // Re-absolutize so `url::Url` will parse it: protocol-relative (`//host/..`)
    // and path-only (`/url?..`) wrappers both need a scheme+host to parse.
    let abs = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("https://redirect.invalid{href}")
    } else {
        href.to_string()
    };
    let parsed = url::Url::parse(&abs).ok()?;
    let unwrapped = parsed
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned());
    Some(unwrapped.unwrap_or_else(|| href.to_string()))
}

// Scoped selector extraction: one hit per `result_container`, with `title`/`link`/
// `snippet` matched inside it and `link_redirect_param` decoded. `title` falls back
// to the link anchor when its selector misses (DDG/Bing: the anchor *is* the title).
fn parse_html_serp(strategy: &Strategy, html: &str, limit: usize) -> Vec<SearchResult> {
    let tree = Tree::parse(html);
    let mut out = Vec::new();
    for &container in tree.query_selector_all(&strategy.result_container).iter() {
        if out.len() >= limit {
            break;
        }
        let Some(link_h) = find_desc(&tree, container, &strategy.link) else {
            continue;
        };
        let href = tree.get_attribute(link_h, "href").unwrap_or_default();
        // Skip entries whose url is empty / unparseable / not http(s).
        let url = match decode_redirect(strategy.link_redirect_param.as_deref(), href.trim())
            .filter(|u| u.starts_with("http"))
        {
            Some(u) => u,
            None => continue,
        };
        let title_h = find_desc(&tree, container, &strategy.title).unwrap_or(link_h);
        let title = norm_ws(&tree.text_content(title_h));
        let snippet = strategy
            .snippet
            .as_deref()
            .and_then(|s| find_desc(&tree, container, s))
            .map(|h| norm_ws(&tree.text_content(h)))
            .filter(|s| !s.is_empty());
        out.push(SearchResult {
            title,
            url,
            snippet,
        });
    }
    out
}

// Walk a dot-separated path (`a.b.c`) into a JSON value.
fn json_lookup<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path.split('.') {
        cur = cur.get(seg)?;
    }
    Some(cur)
}

// JSON-API engines (searxng, …): walk `json_path` — `results[]` of
// `{title,url,snippet}` by dotted path. Entries missing a url are skipped.
fn parse_json_serp(strategy: &Strategy, body: &str, limit: usize) -> Vec<SearchResult> {
    let Some(jp) = &strategy.json_path else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = json_lookup(&v, &jp.results).and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|r| {
            let url = json_lookup(r, &jp.url)
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty())?;
            let title = json_lookup(r, &jp.title)
                .and_then(Value::as_str)
                .unwrap_or("");
            let snippet = jp
                .snippet
                .as_deref()
                .and_then(|s| json_lookup(r, s))
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            Some(SearchResult {
                title: title.to_string(),
                url: url.to_string(),
                snippet,
            })
        })
        .take(limit)
        .collect()
}

// --- the layered registry ----------------------------------------------------

// The bundled default strategies (duckduckgo/bing/google/searxng/baidu), embedded
// at compile time. Still DATA — parsed at load into the registry, never a Rust
// table — so a release that only edits this JSON updates every engine.
const BUNDLED_STRATEGIES_JSON: &str = include_str!("search-strategies.json");

// The two process-wide registry layers, loaded once: the bundled defaults and any
// user-dir strategies (from `TURBO_SURF_SEARCH_STRATEGIES`). The session override
// map is the third, highest-precedence layer and lives on `Session`.
struct StaticRegistry {
    built_in: HashMap<String, Strategy>,
    user_dir: HashMap<String, Strategy>,
}

// Parse a JSON array of strategy objects into an engine-keyed map (a malformed
// document yields an empty map; a gate test asserts the bundled default parses).
fn strategies_from_json_array(json: &str) -> HashMap<String, Strategy> {
    serde_json::from_str::<Vec<Strategy>>(json)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.engine.clone(), s))
        .collect()
}

// Load user-supplied strategies from `TURBO_SURF_SEARCH_STRATEGIES` (a dir of
// `*.json`, one strategy per file). Non-fatal: an unset/absent dir yields an empty
// map, and a bad file is logged and skipped (it never blocks startup).
fn load_user_dir() -> HashMap<String, Strategy> {
    let mut map = HashMap::new();
    let Ok(dir) = std::env::var("TURBO_SURF_SEARCH_STRATEGIES") else {
        return map;
    };
    if dir.is_empty() {
        return map;
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Strategy>(&text) {
                Ok(s) if !s.engine.trim().is_empty() => {
                    map.insert(s.engine.clone(), s);
                }
                Ok(_) => eprintln!("search: skipping {} (empty engine id)", path.display()),
                Err(e) => eprintln!("search: skipping {} ({e})", path.display()),
            },
            Err(e) => eprintln!("search: cannot read {} ({e})", path.display()),
        }
    }
    map
}

fn static_registry() -> &'static StaticRegistry {
    static REG: OnceLock<StaticRegistry> = OnceLock::new();
    REG.get_or_init(|| StaticRegistry {
        built_in: strategies_from_json_array(BUNDLED_STRATEGIES_JSON),
        user_dir: load_user_dir(),
    })
}

// Resolve an engine id to its active strategy + source, precedence high→low:
// session override → user dir → bundled default.
fn resolve_strategy(session: &Session, engine: &str) -> Result<(Strategy, &'static str), String> {
    resolve_strategy_in(static_registry(), session, engine)
}

fn resolve_strategy_in(
    reg: &StaticRegistry,
    session: &Session,
    engine: &str,
) -> Result<(Strategy, &'static str), String> {
    if let Some(s) = session.search_overrides.get(engine) {
        return Ok((s.clone(), "custom"));
    }
    if let Some(s) = reg.user_dir.get(engine) {
        return Ok((s.clone(), "user-dir"));
    }
    if let Some(s) = reg.built_in.get(engine) {
        return Ok((s.clone(), "built-in"));
    }
    Err(format!(
        "unknown engine '{engine}' (load one with web_search_load_strategy)"
    ))
}

// List every active strategy with its winning source, sorted by engine id. Layers
// are inserted low→high precedence so the higher layer overwrites the entry.
fn list_active_strategies(session: &Session) -> Vec<Value> {
    list_active_strategies_in(static_registry(), session)
}

fn list_active_strategies_in(reg: &StaticRegistry, session: &Session) -> Vec<Value> {
    let mut seen: BTreeMap<String, (String, &'static str, String)> = BTreeMap::new();
    let mut add = |engine: &str, s: &Strategy, source: &'static str| {
        seen.insert(
            engine.to_string(),
            (s.version.clone(), source, s.format.clone()),
        );
    };
    for (e, s) in &reg.built_in {
        add(e, s, "built-in");
    }
    for (e, s) in &reg.user_dir {
        add(e, s, "user-dir");
    }
    for (e, s) in &session.search_overrides {
        add(e, s, "custom");
    }
    seen.into_iter()
        .map(|(engine, (version, source, format))| {
            json!({ "engine": engine, "version": version, "source": source, "format": format })
        })
        .collect()
}

// --- the search tools --------------------------------------------------------

// Fetch a SERP for a strategy. STATELESS re: the caller's session — it uses a fresh
// per-host Chrome identity + consent-cookie seeding, and for a render-tier strategy
// (mode fast/secure) runs the page's own JS on a THROWAWAY session, so the caller's
// current page/jar are never touched.
async fn fetch_serp(
    strategy: &Strategy,
    url: &str,
    force_browser: bool,
    headless: Option<bool>,
    remint: bool,
) -> Result<String, String> {
    // Browser mode: hand the SERP URL to a real-browser sidecar (opt-in, chromium
    // stays OUT of the engine) and parse the rendered results HTML it returns. An
    // explicit `browser:true` escape hatch still routes the WHOLE SERP through the
    // real browser (for a walled engine that even ENID reuse can't clear).
    // `headless` (from the caller) picks the sidecar's mode; None lets the sidecar
    // default (headed — headless trips google's /sorry). A custom `mode:"browser"`
    // strategy still routes the whole SERP through the browser as before.
    if force_browser || strategy.mode == "browser" {
        return browser_fetch_serp(url, headless).await;
    }
    // ENID mode (google): fetch `/search` NATIVELY (wreq, the impersonate stack)
    // reusing a trusted `__Secure-ENID` minted rarely by the headed sidecar — NOT
    // routing every SERP through the browser. A stale/missing token (the response
    // is the `enablejs` shell) triggers exactly one re-mint + native retry.
    if strategy.mode == "enid" {
        return google_enid_fetch(url, headless, remint, &strategy.headers).await;
    }
    let profile = fingerprint::select(&turbo_surf_core::url::host_of(url).unwrap_or_default());
    // A throwaway jar so a google /sorry clearance's exemption cookie can be captured
    // and replayed on the re-fetch — the caller's session jar is never touched (this
    // function is stateless re: the session).
    let mut jar = CookieJar::new();
    let opts = FetchOptions {
        allow_non_html: true, // json engines return non-HTML bodies
        profile: Some(&profile),
        bypass_consent: true,
        headers: strategy.headers.clone(), // per-strategy request headers (data-driven)
        jar: Some(&mut jar),
        ..Default::default()
    };
    let res = fetch_html(url, opts).await.map_err(|e| e.to_string())?;
    // If the SERP fetch was bounced to google's /sorry unusual-traffic wall, run the
    // reCAPTCHA → GOOGLE_ABUSE_EXEMPTION → SERP clearance loop and continue with the
    // cleared SERP HTML (a no-op for any other engine / a non-walled response).
    let (final_url, html) = maybe_clear_sorry(&mut jar, res.final_url, res.html).await?;
    if matches!(strategy.mode.as_str(), "fast" | "secure" | "js") {
        let mut tmp = Session::new();
        tmp.load(&final_url, &html);
        tmp.render_current().await?;
        return Ok(serialize_doc(tmp.tree()?));
    }
    Ok(html)
}

// --- native google SERP via a reused, sidecar-minted `__Secure-ENID` -----------

/// The sidecar dir (holds `fetch-serp.mjs` + the gitignored ENID cache). Override
/// with `TURBO_SURF_SIDECAR_DIR`; defaults to the committed `scripts/browser-sidecar`.
fn sidecar_dir() -> String {
    std::env::var("TURBO_SURF_SIDECAR_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "scripts/browser-sidecar".to_string())
}

/// Fetch a google SERP NATIVELY (no browser) reusing a trusted `__Secure-ENID`,
/// reading the sidecar command from `TURBO_SURF_BROWSER_FETCH_CMD` and the cache
/// from the default location. See [`google_enid_flow`] for the mechanism.
async fn google_enid_fetch(
    url: &str,
    headless: Option<bool>,
    remint: bool,
    headers: &BTreeMap<String, String>,
) -> Result<String, String> {
    let cmd = std::env::var("TURBO_SURF_BROWSER_FETCH_CMD").map_err(|_| {
        "google web_search needs the TURBO_SURF_BROWSER_FETCH_CMD env var (the headed \
         sidecar that mints a trusted __Secure-ENID; run web_search_setup_browser, or \
         `node scripts/browser-sidecar/fetch-serp.mjs`)"
            .to_string()
    })?;
    let cache = EnidCache::default_for(&sidecar_dir());
    google_enid_flow(url, &cache, &cmd, headless, remint, headers).await
}

/// The testable core of the native-google path (no env reads):
///  1. Reuse the cached trusted `__Secure-ENID` (unless `remint` forces a fresh one
///     or the cache misses/expired) — minting via the headed sidecar only when
///     needed. Minting is rare; the token is long-lived + client-agnostic.
///  2. Fetch `/search` NATIVELY (wreq, the impersonate stack) with the token in the
///     jar. Google's `/sorry` IP-reputation wall (orthogonal) is still cleared.
///  3. If the response is the `enablejs` shell (a stale/untrusted token — no
///     `id="rso"`/`<h3>`), re-mint via the sidecar EXACTLY once, cache it, and retry
///     the native fetch. A second shell is surfaced as an error (don't loop).
async fn google_enid_flow(
    url: &str,
    cache: &EnidCache,
    mint_cmd: &str,
    headless: Option<bool>,
    remint: bool,
    headers: &BTreeMap<String, String>,
) -> Result<String, String> {
    strace!("enid: cache path {}", cache.path_str());
    let cookies = match (remint, cache.get_valid(enid::now_secs())) {
        (false, Some(c)) => {
            let age = cache
                .minted_at()
                .map(|m| format!("{:.0}s ago", (enid::now_secs() - m).max(0.0)))
                .unwrap_or_else(|| "age unknown".to_string());
            strace!(
                "enid: cache hit — {} cookie(s) [{}], minted {age}",
                c.len(),
                cookie_names(&c)
            );
            c
        }
        (true, _) => {
            strace!("enid: remint forced (remint:true) → sidecar mint");
            mint_and_cache(cache, mint_cmd, headless).await?
        }
        (false, None) => {
            strace!("enid: cache miss (no live __Secure-ENID) → sidecar mint");
            mint_and_cache(cache, mint_cmd, headless).await?
        }
    };
    let html = native_google_fetch(url, &cookies, headers).await?;
    if !is_enablejs_shell(&html) {
        strace!("verdict: real SERP (matched {})", serp_marker(&html));
        return Ok(html);
    }
    // Stale/untrusted token → re-mint once and retry natively.
    strace!(
        "verdict: enablejs shell (no id=rso / <h3>); body_len={} prefix={:?}",
        html.len(),
        body_prefix(&html)
    );
    strace!("remint: stale/untrusted token → one re-mint + native retry");
    let fresh = mint_and_cache(cache, mint_cmd, headless).await?;
    let retry = native_google_fetch(url, &fresh, headers).await?;
    if is_enablejs_shell(&retry) {
        strace!(
            "verdict: no SERP markers after fresh mint (body_len={}); rejection cause unknown",
            retry.len()
        );
        return Err(
            "google served the enablejs shell even after a fresh __Secure-ENID mint — the \
             rejection cause is unknown. This path does not execute the shell challenge; \
             use the detection harness to diagnose it, or the browser:true sidecar"
                .to_string(),
        );
    }
    Ok(retry)
}

/// Mint a fresh trusted ENID via the sidecar and persist it. A cache-write failure
/// is non-fatal (log-and-continue): the freshly minted cookies still drive this
/// call; only cross-restart reuse is lost.
async fn mint_and_cache(
    cache: &EnidCache,
    mint_cmd: &str,
    headless: Option<bool>,
) -> Result<Vec<EnidCookie>, String> {
    let cookies = enid::mint_enid_cmd(mint_cmd, headless).await?;
    if let Err(e) = cache.set(&cookies) {
        eprintln!("web_search: ENID minted but cache write failed ({e}); reuse won't persist");
    }
    Ok(cookies)
}

/// One native `/search` fetch with the minted cookies injected into a throwaway jar
/// (the caller's session jar is never touched). Google's `/sorry` clearance loop
/// still applies (IP-reputation is orthogonal to the ENID token).
async fn native_google_fetch(
    url: &str,
    cookies: &[EnidCookie],
    headers: &BTreeMap<String, String>,
) -> Result<String, String> {
    let profile = fingerprint::select(&turbo_surf_core::url::host_of(url).unwrap_or_default());
    let mut jar = CookieJar::new();
    for c in cookies {
        jar.add(&c.name, &c.value, &c.domain, &c.path, c.expires);
    }
    strace!(
        "native fetch {url} with cookies [{}] headers {:?}",
        cookie_names(cookies),
        headers.keys().collect::<Vec<_>>()
    );
    // Extra request headers come from the strategy config (data-driven, not hardcoded) — e.g. the
    // google strategy sets a `Referer` + `sec-fetch-site: same-origin` so the SERP fetch looks
    // like a real in-site navigation. Merged over the impersonate/rustls defaults.
    let opts = FetchOptions {
        allow_non_html: true,
        profile: Some(&profile),
        bypass_consent: true,
        headers: headers.clone(),
        jar: Some(&mut jar),
        ..Default::default()
    };
    let res = fetch_html(url, opts).await.map_err(|e| e.to_string())?;
    strace!(
        "native response status={} final_url={} body_len={}",
        res.status,
        res.final_url,
        res.html.len()
    );
    let (_final_url, html) = maybe_clear_sorry(&mut jar, res.final_url, res.html).await?;
    Ok(html)
}

/// True when `html` is google's `enablejs` JS shell rather than the real SERP. The
/// real SERP carries the results container (`id="rso"`) and organic `<h3>` titles;
/// the shell has neither (it's the "enable JavaScript" bootstrap). Cheap substring
/// checks — the SERP is large and we only need presence.
fn is_enablejs_shell(html: &str) -> bool {
    !(html.contains("id=\"rso\"") || html.contains("<h3"))
}

/// If `html` (fetched from `final_url`) is google's `/sorry` unusual-traffic wall, run
/// the [`turbo_surf_core::sorry`] clearance loop and return the cleared `(url, SERP)`;
/// otherwise pass the page through unchanged. The token is minted in-isolate by the V8
/// [`turbo_surf_render::V8RecaptchaEngine`] (v3/invisible/score flows); a v2 image grid
/// surfaces [`SolveError::VisualChallenge`], which defers to the env-configured external
/// solver ([`challenge::solver_from_env`]) if one is present, else a clear error.
async fn maybe_clear_sorry(
    jar: &mut CookieJar,
    final_url: String,
    html: String,
) -> Result<(String, String), String> {
    maybe_clear_sorry_with(jar, final_url, html, challenge::solver_from_env).await
}

// [`maybe_clear_sorry`] with the external-solver lookup injected (tests pass a stub).
async fn maybe_clear_sorry_with(
    jar: &mut CookieJar,
    final_url: String,
    html: String,
    external_solver: fn() -> Option<Box<dyn ChallengeSolver>>,
) -> Result<(String, String), String> {
    use turbo_surf_core::challenge::SolveError;
    use turbo_surf_core::recaptcha::RecaptchaSolver;
    use turbo_surf_core::sorry;
    if !sorry::is_sorry_wall(&final_url, &html) {
        return Ok((final_url, html));
    }
    strace!("sorry: unusual-traffic wall at {final_url} → in-isolate reCAPTCHA clearance");
    let ctx = SolveContext {
        user_agent: fingerprint::default_profile().user_agent,
        proxy: std::env::var("TURBO_SURF_PROXY")
            .ok()
            .filter(|s| !s.is_empty()),
    };
    // In-isolate first (no external cost); it produces a token for score/invisible flows.
    let in_isolate =
        RecaptchaSolver::new().with_engine(Box::new(turbo_surf_render::V8RecaptchaEngine));
    match sorry::clear_if_sorry(&in_isolate, jar, &final_url, &html, &ctx, 0.0).await {
        Ok(Some(c)) => Ok((c.final_url, c.serp_html)),
        Ok(None) => unreachable!("clear_if_sorry is None only for a non-wall, checked above"),
        // v2 image grid / no engine: defer to a configured external solver if present.
        Err(e @ (SolveError::VisualChallenge | SolveError::NotConfigured)) => {
            match external_solver() {
                Some(external) => {
                    match sorry::clear_if_sorry(
                        external.as_ref(),
                        jar,
                        &final_url,
                        &html,
                        &ctx,
                        0.0,
                    )
                    .await
                    {
                        Ok(Some(c)) => Ok((c.final_url, c.serp_html)),
                        Ok(None) => unreachable!("a /sorry wall was detected above"),
                        Err(ext) => Err(format!(
                            "google /sorry clearance failed (in-isolate: {e}; external {}: {ext})",
                            external.name()
                        )),
                    }
                }
                None => Err(format!(
                    "google /sorry is a v2 image / score-gated challenge the in-isolate flow \
                     can't clear ({e}); configure an external solver (TURBO_SURF_SOLVER + key) \
                     or use the headed browser sidecar"
                )),
            }
        }
        Err(e) => Err(format!("google /sorry clearance failed: {e}")),
    }
}

/// Cookie NAMES from a jar storage_state JSON array (values are secrets — never
/// surfaced). `[]`/malformed → empty.
fn earned_cookie_names(storage: &str) -> Vec<String> {
    serde_json::from_str::<Value>(storage)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| c.get("name").and_then(Value::as_str).map(String::from))
        .collect()
}

/// BROWSERLESS anti-bot recon for the native-mint goal: fetch `url` natively (the
/// impersonate stack), then run its OWN scripts to completion in the V8 render
/// isolate under the instrumented fingerprint globals, and report (a) `shim_needed`
/// — the env surface the page's integrity JS (BotGuard/reCAPTCHA-class) read that we
/// still return `undefined`, i.e. the exact shims to add to satisfy it in-isolate —
/// and (b) the cookies the isolate earned, flagging whether a trusted `__Secure-ENID`
/// was set with no browser. This answers "what do we need in our env to execute
/// [BotGuard], and did executing it mint anything?" — it does NOT itself defeat
/// server-side scoring (a completed run can still be IP/score-rejected).
async fn probe_mint(url: &str) -> Result<Value, String> {
    let profile = fingerprint::select(&turbo_surf_core::url::host_of(url).unwrap_or_default());
    let mut jar = CookieJar::new();
    let res = fetch_html(
        url,
        FetchOptions {
            allow_non_html: true,
            profile: Some(&profile),
            bypass_consent: true,
            jar: Some(&mut jar),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    // Reuse the session's script collector (inline + external <script src>, fetched).
    let mut tmp = Session::new();
    tmp.load(&res.final_url, &res.html);
    let script = tmp.page_script().await;
    let ua = profile.user_agent.clone();
    let (report, storage) =
        turbo_surf_render::probe_page_async_with_options(
            &res.html, &res.final_url, &ua, "", &script, 8000,
            turbo_surf_render::PageSessionOptions {
                identity: Some(Arc::new(turbo_surf_render::RenderIdentity::new(
                    Some(&ua), Some(&json!({"chromeMajor": profile.chrome_major, "fullVersion": profile.full_version}).to_string()),
                )?)),
                ..Default::default()
            },
        ).await?;
    let earned = earned_cookie_names(&storage);
    let minted_enid = earned.iter().any(|n| n == enid::ENID_NAME);
    strace!(
        "probe_mint {} status={} scripts_len={} shim_gaps={} earned=[{}] enid={}",
        res.final_url,
        res.status,
        script.len(),
        report.shim_needed.len(),
        earned.join(","),
        minted_enid
    );
    Ok(json!({
        "url": res.final_url,
        "status": res.status,
        "scripts_bytes": script.len(),
        "shim_needed": report.shim_needed,
        "accesses": report.accesses,
        "earned_cookies": earned,
        "minted_enid": minted_enid,
    }))
}

/// FULLY BROWSERLESS google SERP attempt — no sidecar, no Chromium, at all. Does the REAL
/// consent Accept-all handshake (a net-trace of real Chrome shows the trusted `__Secure-ENID`
/// is minted by `consent.google.com/save` + `/gen_204`, alongside `NID`/`AEC` — NOT by a bare
/// homepage GET, and a synthetic `SOCS` suppresses it). Flow: GET homepage → if it's the consent
/// interstitial, POST its Accept-all form (mints `NID`/`SOCS`/`__Secure-BUCKET`/trusted ENID into
/// the jar) → load the real homepage → run its integrity JS to completion in-isolate under the
/// fidelity globals (refresh cookies) → replay the FULL earned jar on a native `/search`, and
/// report the earned cookie set + whether the ENID is trusted (real SERP vs `enablejs` shell).
pub async fn browserless_google_serp(query: &str) -> Result<Value, String> {
    let session = Session::new();
    let (strategy, _src) = resolve_strategy(&session, "google")?;
    browserless_serp(&strategy, "https://www.google.com/", query).await
}

// The network-parameterised core of [`browserless_google_serp`]: `home` is the engine
// homepage and `strategy` builds the `/search` URL (google in production; a localhost
// engine in tests).
async fn browserless_serp(strategy: &Strategy, home: &str, query: &str) -> Result<Value, String> {
    let profile = fingerprint::select(&turbo_surf_core::url::host_of(home).unwrap_or_default());
    let ua = profile.user_agent.clone();
    let now = enid::now_secs();
    let mut jar = CookieJar::new();

    // 1) Homepage WITHOUT a synthetic SOCS, so google serves the real consent interstitial
    //    (a bare GET sets only AEC + ENID, never NID; a fake SOCS suppresses even that).
    let res = fetch_html(
        home,
        FetchOptions {
            allow_non_html: true,
            profile: Some(&profile),
            max_redirects: Some(5),
            jar: Some(&mut jar),
            now,
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    // 2) Real Accept-all consent handshake → mints NID/SOCS/__Secure-BUCKET + trusted ENID.
    let consent = turbo_surf_core::consent::handshake_if_consent(
        &mut jar,
        &res.final_url,
        &res.html,
        &ua,
        now,
    )
    .await?;

    // 3) Load the real homepage (the consent `continue` target, or the bare page if no wall).
    let home_html = match &consent {
        Some(c) => {
            let cont = c.continue_url.clone().unwrap_or_else(|| home.to_string());
            fetch_html(
                &cont,
                FetchOptions {
                    allow_non_html: true,
                    profile: Some(&profile),
                    max_redirects: Some(5),
                    jar: Some(&mut jar),
                    now,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?
            .html
        }
        None => res.html.clone(),
    };

    // 4) Run the homepage's own integrity JS to completion in-isolate (seeded with the earned
    //    jar), so any in-isolate cookie refresh happens on top of the trusted session.
    //    Push the wire profile's version into the render navigator so userAgentData
    //    (brands + fullVersionList) is coherent with the UA/sec-ch-ua we sent on the wire.
    let render_identity = Arc::new(turbo_surf_render::RenderIdentity::new(
        Some(&ua),
        Some(
            &json!({ "chromeMajor": profile.chrome_major, "fullVersion": profile.full_version })
                .to_string(),
        ),
    )?);
    let mut tmp = Session::new();
    tmp.load(home, &home_html);
    let script = tmp.page_script().await;
    let (_report, storage_out) = turbo_surf_render::probe_page_async_with_options(
        &home_html,
        home,
        &ua,
        &jar.storage_state(),
        &script,
        8000,
        turbo_surf_render::PageSessionOptions {
            identity: Some(render_identity),
            ..Default::default()
        },
    )
    .await?;
    for c in serde_json::from_str::<Vec<enid::EnidCookie>>(&storage_out).unwrap_or_default() {
        jar.add(&c.name, &c.value, &c.domain, &c.path, c.expires);
    }

    // 5) Replay the FULL earned jar on a native /search — no sidecar.
    let earned: Vec<String> = jar
        .cookies_for(home, now)
        .into_iter()
        .map(|c| c.name)
        .collect();
    let url = build_query_url(strategy, query, 10, None)?;
    let sres = fetch_html(
        &url,
        FetchOptions {
            allow_non_html: true,
            profile: Some(&profile),
            headers: strategy.headers.clone(),
            max_redirects: Some(5),
            jar: Some(&mut jar),
            now,
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    let (_fu, html) = maybe_clear_sorry(&mut jar, sres.final_url, sres.html).await?;
    let shell = is_enablejs_shell(&html);
    let results = if shell {
        vec![]
    } else {
        parse_serp(strategy, &html, 10)
    };
    Ok(json!({
        "consent_handshake": consent.is_some(),
        "earned_cookies": earned,
        "has_aec": jar.cookies_for(home, now).iter().any(|c| c.name == "AEC"),
        "has_nid": jar.cookies_for(home, now).iter().any(|c| c.name == "NID"),
        "minted_enid": jar.cookies_for(home, now).iter().any(|c| c.name == enid::ENID_NAME),
        "enid_trusted": !shell, // Legacy field: marker heuristic, not token attestation.
        "has_serp_markers": !shell,
        "challenge_executed": false,
        "verdict": if shell {
            "no SERP markers — search challenge not executed; cookie trust unknown"
        } else {
            "SERP markers present — cookie trust not independently verified"
        },
        "marker": if shell { "" } else { serp_marker(&html) },
        "body_len": html.len(),
        "results": results.iter().map(SearchResult::to_json).collect::<Vec<_>>(),
    }))
}

/// Fetch a SERP through the opt-in browser sidecar named by the
/// `TURBO_SURF_BROWSER_FETCH_CMD` env var (e.g. `node harness/browser-solver/fetch-serp.mjs`).
/// Contract: we write `{"url":"…","headless"?:bool}\n` to its stdin; it navigates a
/// real browser and writes `{"html":"…","finalUrl":"…","status":200}` to stdout.
/// Chromium is never linked into the engine — this shells out to a dev/deploy-provided
/// browser. `headless` (None = sidecar default, headed) is forwarded on stdin.
async fn browser_fetch_serp(url: &str, headless: Option<bool>) -> Result<String, String> {
    let cmd = std::env::var("TURBO_SURF_BROWSER_FETCH_CMD").map_err(|_| {
        "web_search browser mode needs the TURBO_SURF_BROWSER_FETCH_CMD env var (a \
         real-browser sidecar; run web_search_setup_browser, or `node scripts/browser-sidecar/fetch-serp.mjs`)"
            .to_string()
    })?;
    browser_fetch_serp_cmd(url, &cmd, headless).await
}

/// Run a specific browser-sidecar command for `url` (the env-independent core, so the
/// contract is unit-testable with a stub command). See [`browser_fetch_serp`].
async fn browser_fetch_serp_cmd(
    url: &str,
    cmd: &str,
    headless: Option<bool>,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    if turbo_surf_core::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    let mut parts = cmd.split_whitespace();
    let prog = parts
        .next()
        .ok_or("TURBO_SURF_BROWSER_FETCH_CMD is empty")?;
    let mut child = tokio::process::Command::new(prog)
        .args(parts)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .map_err(|e| format!("spawn browser sidecar ({prog}): {e}"))?;
    let req = match headless {
        Some(h) => json!({ "url": url, "headless": h }),
        None => json!({ "url": url }),
    }
    .to_string();
    child
        .stdin
        .take()
        .ok_or("no sidecar stdin")?
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "browser sidecar failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stdout)
                .chars()
                .take(200)
                .collect::<String>()
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("browser sidecar returned non-JSON: {e}"))?;
    // The sidecar flags an abuse wall (google /sorry captcha) — surface it as a clear
    // error instead of parsing a captcha page into zero silent results.
    if v.get("blocked").and_then(Value::as_bool).unwrap_or(false) {
        return Err(format!(
            "search engine served an anti-abuse captcha (blocked); the exit IP is likely \
             rate-limited — {}",
            v.get("finalUrl").and_then(Value::as_str).unwrap_or("")
        ));
    }
    v.get("html")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "browser sidecar response has no 'html'".to_string())
}

// `web_search`: a web search via a one-shot SERP scrape, driven entirely by the active
// parse Strategy (bundled / user-dir / session override — see `resolve_strategy`).
// STATELESS: it reads the session's override map but never touches the current page,
// cookie jar, or history — a caller's page survives a search. Returns organic
// results as `[{title,url,snippet?}]`. Engine precedence: explicit `engine` arg →
// session default (`web_search_set_engine`) → `"duckduckgo"`.
async fn tool_search(session: &Session, args: &Value) -> Result<Value, String> {
    let query = arg_str(args, "query").ok_or("web_search: missing 'query'")?;
    let engine = pick_search_engine(session, args);
    let (strategy, _source) = resolve_strategy(session, engine)?;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
    let url = build_query_url(&strategy, query, limit, arg_str(args, "base"))?;
    // `browser:true` forces the real-browser sidecar for this call (for engines gated
    // behind a browser-integrity wall like google); else the strategy's own mode drives.
    let force_browser = args
        .get("browser")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // `headless:true|false` picks the sidecar's Chrome mode for this call (browser mode
    // only); omit to let the sidecar default (headed — headless trips google's /sorry).
    let headless = args.get("headless").and_then(Value::as_bool);
    // `remint:true` (or TURBO_SURF_ENID_REMINT=1) forces a fresh sidecar mint on the
    // native-google (ENID) path, ignoring any cached token for this call.
    let remint = args.get("remint").and_then(Value::as_bool).unwrap_or(false)
        || std::env::var("TURBO_SURF_ENID_REMINT").is_ok_and(|v| v == "1");
    let body = fetch_serp(&strategy, &url, force_browser, headless, remint).await?;
    let results = parse_serp(&strategy, &body, limit);
    Ok(json!(results
        .iter()
        .map(SearchResult::to_json)
        .collect::<Vec<_>>()))
}

// Engine precedence for `web_search`: explicit `engine` arg → session default (set via
// `web_search_set_engine`) → the `"duckduckgo"` fallback.
fn pick_search_engine<'a>(session: &'a Session, args: &'a Value) -> &'a str {
    arg_str(args, "engine")
        .or(session.default_search_engine.as_deref())
        .unwrap_or("duckduckgo")
}

// `web_search_strategies`: list every active strategy → `[{engine,version,source,format}]`.
fn tool_search_strategies(session: &Session) -> Value {
    json!(list_active_strategies(session))
}

// `web_search_set_engine`: set the session default engine used by `web_search` when a
// call omits `engine`. Validates the id resolves in the strategy registry (unknown →
// the registry's "unknown engine" error) before storing it. Returns `{engine,ok:true}`.
fn tool_search_set_engine(session: &mut Session, args: &Value) -> Result<Value, String> {
    let engine = arg_str(args, "engine").ok_or("web_search_set_engine: missing 'engine'")?;
    resolve_strategy(session, engine)?;
    session.default_search_engine = Some(engine.to_string());
    Ok(json!({ "engine": engine, "ok": true }))
}

// `web_search_load_strategy`: validate a strategy JSON object and register it as a
// session-scoped override for its engine id (enables new engines / hotfixes a stale
// built-in with no release). Returns `{engine,version,ok:true}`.
fn tool_search_load_strategy(session: &mut Session, args: &Value) -> Result<Value, String> {
    let raw = args
        .get("strategy")
        .ok_or("web_search_load_strategy: missing 'strategy' object")?;
    let strategy: Strategy = serde_json::from_value(raw.clone())
        .map_err(|e| format!("web_search_load_strategy: invalid strategy ({e})"))?;
    strategy.validate()?;
    let engine = strategy.engine.clone();
    let version = strategy.version.clone();
    session.search_overrides.insert(engine.clone(), strategy);
    Ok(json!({ "engine": engine, "version": version, "ok": true }))
}

// `web_search_reset_strategy`: drop one session override (`engine`) or clear all →
// back to the user-dir/built-in layers. Returns what was dropped.
fn tool_search_reset_strategy(session: &mut Session, args: &Value) -> Result<Value, String> {
    match arg_str(args, "engine") {
        Some(engine) => {
            let dropped = session.search_overrides.remove(engine).is_some();
            Ok(json!({ "engine": engine, "dropped": dropped }))
        }
        None => {
            let dropped: Vec<String> = session.search_overrides.keys().cloned().collect();
            session.search_overrides.clear();
            Ok(json!({ "dropped": dropped }))
        }
    }
}

// `web_search_setup_browser`: build the hardened-Chrome sidecar (installs patchright +
// verifies Chrome) so `web_search {browser:true}` / google works. Runs the committed
// setup script; `dir` overrides its location (default `scripts/browser-sidecar`,
// relative to the process cwd). Returns the script output + the env var to export.
async fn tool_setup_browser(args: &Value) -> Result<Value, String> {
    if turbo_surf_core::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    let dir = arg_str(args, "dir").unwrap_or("scripts/browser-sidecar");
    let script = format!("{dir}/setup.sh");
    if !std::path::Path::new(&script).exists() {
        return Err(format!(
            "setup script not found at {script} — pass `dir` pointing at the committed \
             scripts/browser-sidecar (or run `bash <dir>/setup.sh` manually)"
        ));
    }
    let out = tokio::process::Command::new("bash")
        .arg(&script)
        .output()
        .await
        .map_err(|e| format!("run {script}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let fetch_cmd = format!("node {dir}/fetch-serp.mjs");
    Ok(json!({
        "ok": out.status.success(),
        "output": stdout,
        "stderr": stderr,
        "set_env": { "TURBO_SURF_BROWSER_FETCH_CMD": fetch_cmd },
        "hint": "export TURBO_SURF_BROWSER_FETCH_CMD then web_search {engine:'google'} or browser:true",
    }))
}

pub fn tools() -> Value {
    let specs: &[(&str, &str)] = &[
        // navigation
        ("goto", "Fetch + parse a URL into the session"),
        ("reload", "Re-fetch the current URL"),
        ("go_back", "Navigate to the previous URL"),
        ("go_forward", "Navigate forward"),
        // retained targets (#523, minimum deliverable)
        (
            "list_targets",
            "List retained MCP targets → {targets: [{id,url,opener?,createdAtSecs}]}. \
             The root target is minted on first goto/load with an opaque Page ID \
             that stays stable across navigations. Minimum scaffolding for #523 — \
             frame addressing and per-target cancellation come with the full issue",
        ),
        (
            "close_target",
            "Close a retained MCP target by opaque Page ID → {closed}. Closing the \
             root target clears the session's live tree; closing any other target \
             drops only its registry entry. An opener close does NOT implicitly \
             kill surviving popups. Arg: id",
        ),
        // event diagnostics (#524, minimum deliverable)
        (
            "events_read",
            "Read session diagnostic events incrementally → {events: \
             [{cursor,kind,target?,atSecs,body?}], nextCursor}. Pass the \
             returned nextCursor as `after` on the next call to only receive \
             later events. Owned console/pageerror/dialog/network diagnostics \
             remain readable while a dialog waits; credentials and bodies are \
             redacted. Bounded oldest-first history reports cursor gaps",
        ),
        (
            "events_clear",
            "Drop every retained session diagnostic event without resetting \
             the cursor → {ok}. An agent that held cursor `n` can still pass \
             it as `after` to a later events_read and receive only post-clear \
             events",
        ),
        // Bounded artifacts and retained-Page file transfer.
        (
            "artifact_create",
            "Register bounded caller-supplied bytes as a retained session \
             artifact → {id, name, mime, size, createdAtSecs}. Args: \
             bytesBase64 (required), name?, mime? (default \
             'application/octet-stream'). The suggested name is sanitized to \
             a bare basename — a value like '../../etc/passwd' can never \
             choose a host write path. Per-artifact cap 32 MiB; aggregate \
             session cap 128 MiB and 256 artifacts. Empty files are valid. \
             Use set_input_files with an artifactId to attach it to a live input",
        ),
        (
            "artifact_list",
            "List retained session artifacts (no byte payloads) → \
             {artifacts: [{id, name, mime, size, createdAtSecs}]}",
        ),
        (
            "artifact_read",
            "Fetch a retained artifact by opaque ID → {id, name, mime, size, \
             bytesBase64, createdAtSecs}. Arg: id",
        ),
        (
            "artifact_delete",
            "Drop a retained artifact by opaque ID, releasing bytes toward \
             the session aggregate cap → {deleted}. Arg: id. Unknown IDs are \
             explicit errors, not silent no-ops",
        ),
        (
            "set_user_agent",
            "Set the User-Agent for subsequent fetches",
        ),
        // content / reads
        (
            "fetch_markdown",
            "One-shot goto+markdown: fetch a URL → {url,title,status,markdown}. \
             mode? (no-js|fast|secure) sets the JS tier; links? also returns \
             absolute links",
        ),
        (
            "fetch_markdown_batch",
            "Concurrent, order-preserving no-js batch of fetch_markdown: fetch \
             urls[] → [{url,title,status,markdown}] (one entry per input, a \
             failure as {url,error}). concurrency? (default 4); links? also \
             returns absolute links per page. No-js only — the render/JS tier is \
             single-page via fetch_markdown { mode }",
        ),
        (
            "web_search",
            "Web search via a one-shot SERP scrape → organic results \
             [{title,url,snippet?}] in rank order, driven by a data-defined parse \
             strategy (see web_search_strategies). engine? (default duckduckgo — the \
             most reliable no-JS endpoint; google/bing are best-effort scrapes that \
             may drift or captcha; searxng/baidu also bundled; or set a session \
             default via web_search_set_engine). base? is the instance URL for \
             engine:searxng. limit? (default 10). engine:google fetches /search \
             NATIVELY (no browser) reusing a trusted __Secure-ENID minted rarely by \
             the headed sidecar (TURBO_SURF_BROWSER_FETCH_CMD); a stale/missing token \
             (google's enablejs shell) auto re-mints once + retries. remint? (or \
             TURBO_SURF_ENID_REMINT=1) forces a fresh mint. browser? instead routes \
             the WHOLE SERP through the real-browser sidecar (escape hatch for an \
             engine behind a browser-integrity wall). headless? picks the sidecar's \
             Chrome mode for a mint/browser fetch — omit for the reliable headed \
             default (headless trips google's /sorry); true only where there's no \
             display (xvfb). On the native path, a google /sorry unusual-traffic wall \
             is auto-cleared in-isolate (reCAPTCHA → GOOGLE_ABUSE_EXEMPTION → SERP) \
             for v3/invisible/score flows; a v2 image grid defers to an external \
             solver or errors. Stateless: does not touch the session page/jar",
        ),
        (
            "web_search_set_engine",
            "Set the session default search engine used by web_search when a call \
             omits engine. Arg: engine (must resolve in the strategy registry — see \
             web_search_strategies). Unknown engine → error → {engine,ok}",
        ),
        (
            "web_search_strategies",
            "List the active search parse-strategies → \
             [{engine,version,source,format}] (source: custom|user-dir|built-in, \
             highest precedence first). Strategies are DATA, not code — dated + \
             overridable",
        ),
        (
            "web_search_load_strategy",
            "Register/override a search parse-strategy (session-scoped) for its \
             engine id. Arg: strategy (the JSON object: engine, version, query_url \
             with {query}/{limit}/{base}, format html|json|structural, mode \
             no-js|fast|secure|enid|browser, selectors or json_path, and an optional \
             `headers` map of extra request headers applied to the SERP fetch — e.g. \
             {\"referer\":\"https://www.google.com/\",\"sec-fetch-site\":\"same-origin\"} \
             to shape the request as a real in-site navigation). Enables new engines or \
             hotfixes a stale built-in with no release → {engine,version,ok}",
        ),
        (
            "web_search_reset_strategy",
            "Drop a session strategy override (engine?) or clear all → back to the \
             user-dir/built-in layers. Returns what was dropped",
        ),
        (
            "web_search_setup_browser",
            "Build the hardened-Chrome sidecar (installs patchright + verifies Chrome) \
             so web_search {browser:true} / google works. Runs scripts/browser-sidecar/\
             setup.sh (override with dir?). Returns the output + the \
             TURBO_SURF_BROWSER_FETCH_CMD to export",
        ),
        (
            "markdown",
            "Markdown view of the current page's main content",
        ),
        ("text", "Plain-text view of the current page"),
        ("html", "Serialized HTML of the current page"),
        ("links", "Absolute http(s) links on the current page"),
        ("extract_links", "Absolute links (alias of links)"),
        ("interactive_elements", "Indexed interactive elements"),
        ("accessibility_tree", "Accessibility (role/name) tree"),
        ("aria_snapshot", "YAML-ish ARIA snapshot of <body>"),
        (
            "snapshot",
            "Combined orienting view; view: interactive|forms selects bounded controls with scoped refs. max_controls: 1..256 (default100), max_bytes:512..65536 (default32768). Saves one of eight baselines. Ref actions reject replaced documents.",
        ),
        ("snapshot_diff", "Compare saved semantic snapshots: baseline/current IDs, max_bytes?; reports changed, added, removed controls. Partial captures never claim missing controls were removed."),
        ("snapshot_compare", "Compare two image/png artifacts by decoded synthetic pixels: before/after artifact IDs. Encoded limit16MiB; pixel limit16megapixels. Returns dimensions and changed_pixels."),
        (
            "hydration_state",
            "No-JS hydration state (Next/JSON-LD/globals)",
        ),
        ("query", "Query by CSS or XPath"),
        ("get_by", "Locate by role/text/label/attr"),
        ("find_text", "Find elements containing text"),
        (
            "extract",
            "Structured extraction by a selector-bound schema",
        ),
        // ===== extraction contract (#553) =====
        (
            "extract_contract",
            "Selector-bound extraction (same `schema` as `extract`) validated \
             against an optional JSON-Schema `contract`, with per-field source \
             evidence. Returns {status: complete|partial|error, data, evidence, \
             source_url, document_revision, expected_revision, truncated, \
             summary}. Each evidence entry carries the field's selector, attr, \
             source_url, document_revision, match count, extracted value and a \
             status: present | missing | ambiguous (scalar selector matched >1) \
             | invalid (value fails the contract `type`) | stale. Optional args: \
             contract (JSON Schema: properties.<field>.type + required), \
             max_fields (cap fields evaluated), max_items (cap list length), \
             expect_revision (document revision the caller extracted against — a \
             mismatch marks the whole result stale/error). Additive sibling of \
             `extract`; existing callers unaffected",
        ),
        // ===== end extraction contract (#553) =====
        ("detect", "Lane B (JS-required) heuristic"),
        ("detect_js", "Lane B (JS-required) heuristic (alias)"),
        ("requests", "URLs fetched this session"),
        // interaction
        ("click", "Click an element (follow link / submit form)"),
        ("click_selector", "Click the first selector match (alias)"),
        ("submit", "Submit a form (selected, else the first form)"),
        ("fill", "Fill a control's value"),
        ("fill_selector", "Fill the first selector match (alias)"),
        (
            "fill_many",
            "Fill several controls from a {selector: value} map",
        ),
        ("check", "Check a checkbox/radio"),
        ("uncheck", "Uncheck a checkbox/radio"),
        ("select_option", "Select a <select> option by value/label"),
        // accessors (first selector match)
        ("get_attribute", "Attribute of the first selector match"),
        ("text_content", "Text content of the first selector match"),
        ("inner_html", "Inner HTML of the first selector match"),
        ("input_value", "Value of the first input match"),
        ("count", "Number of selector matches"),
        ("is_visible", "Visibility of the first selector match"),
        ("is_checked", "Checked state of the first selector match"),
        ("is_enabled", "Enabled state of the first selector match"),
        ("is_editable", "Editable state of the first selector match"),
        ("is_empty", "Emptiness of the first selector match"),
        ("is_focused", "Focus state (always false on a static DOM)"),
        ("aria_role", "ARIA role of the first selector match"),
        (
            "accessible_name",
            "Accessible name of the first selector match",
        ),
        (
            "accessible_description",
            "Accessible description of the first match",
        ),
        // render / JS tier
        (
            "probe",
            "Debug: run page JS with navigator/canvas instrumented; report what \
             fingerprinting code touched + what to shim",
        ),
        (
            "stealth_status",
            "Report the active fingerprint profile + whether a challenge solver is \
             wired + pool size",
        ),
        (
            "analyze_akamai",
            "EXPERIMENTAL: probe the live Akamai script on the current page, hash it, \
             and build candidate sensor_data per version. `{retry:true}` POSTs each \
             candidate, tests live acceptance, and saves a working one locally.",
        ),
        (
            "solve_recaptcha",
            "Mint a reCAPTCHA token in-isolate (V8 render tier, no browser) → \
             {url,token,sitekey}. Args: url (required); sitekey?/action? (else \
             auto-detected from the page). Works for v3/invisible/score flows (and the \
             google `/sorry` wall paired with a clean TURBO_SURF_PROXY IP — acceptance \
             is Google-scored server-side). A v2 image-grid challenge is NOT solvable \
             in-isolate → clear error (route to an external solver).",
        ),
        (
            "probe_mint",
            "BROWSERLESS anti-bot recon: fetch {url} natively, run its own integrity \
             JS (BotGuard/reCAPTCHA-class) to completion in the V8 isolate under \
             instrumented globals → {shim_needed (env surface still returning \
             undefined — the shims to add), accesses, earned_cookies, minted_enid}. \
             Point at https://www.google.com/ to see what BotGuard demands + whether \
             an in-isolate homepage run mints a trusted __Secure-ENID (no browser). \
             Recon only — a completed run can still be server-side/IP-score-rejected.",
        ),
        (
            "human_interact",
            "Play a sequence of scripted human input gestures on the CURRENT page \
             (goto first), then keep the hydrated result. Generic page-interaction driver: \
             string together move / click / focus / type / blur / wait steps — curved \
             browser-sampled (~12ms) mouse motion, a real mousedown→dwell→mouseup→click, \
             human-paced typing, hover (enter/leave) + focus/blur (+focusin/out), all \
             delivered through the private native input device with trusted events. Args: `steps` (array; each {move:{selector|\
             toX,toY}} | {click:selector|true} | {focus:selector} | {type:'…'} | {blur:true} | \
             {wait:ms}) OR `routine` (saved preset, e.g. 'google-serp') + `params` ({query:'…'}); \
             plus startDelay?/startJitter?. Static timeout_ms is one 1–30000 ms deadline for \
             setup, input and navigation (default 10000, or the routine preset; caller wins). \
             Events are dispatched in-isolate (no browser).",
        ),
        (
            "set_fingerprint",
            "Override render-tier navigator fields (JSON: userAgent, platform, \
             vendor, languages, hardwareConcurrency, deviceMemory, chromeMajor, \
             connection, userAgentData, screen, devicePixelRatio). {} resets.",
        ),
        ("set_mode", "Set JS render mode (no-js | fetch | fast | secure | js | render | auto). Auto probes each navigation; allowBrowser explicitly opts into an already provisioned sidecar. Optional animations enabled or disabled."),
        (
            "render",
            "Run the page's own scripts (or a given script) + re-render",
        ),
        ("eval_js", "Evaluate JS against the current DOM → result"),
        (
            "evaluate",
            "Evaluate JS against the current DOM → result (alias)",
        ),
        (
            "inject_js",
            "Run JS that mutates the DOM; keep the hydrated result",
        ),
        ("latest_dom", "Most recent rendered HTML"),
        ("dom_history", "Rendered-HTML history trail"),
        (
            "screenshot",
            "Synthetic screenshot of the current page or a hydration-trail \
             snapshot — native layout+paint, no browser. Honors CSS \
             position/z-index stacking. Fetches the page's external <link> \
             stylesheets and its <img>/background-image bytes (via the session \
             client, so impersonation + cookies apply); PNG/JPEG/GIF/WebP/SVG/BMP/ICO/AVIF/JPEG XL \
             images are painted, others fall back to a placeholder; @font-face faces (TTF/OTF/WOFF/WOFF2) \
             lay out and paint the text. Args: format (png|svg), \
             snapshot? (dom_history index), width?/height? (override viewport; \
             at most 16384x16384 px in all), external_css? (default true), images? (default true), \
             fonts? (default true), \
             full_page? (default false — true grows height to full content). \
             PNG returns base64; SVG returns the document string.",
        ),
        (
            "set_viewport",
            "Set the default layout viewport (width/height px) used by screenshot",
        ),
        (
            "set_proxy",
            "Set or clear a per-session proxy override. Accepts http://, \
             https://, socks4://, socks5:// or socks5h:// URLs with optional \
             basic-auth userinfo (SOCKS proxy auth is unsupported). Call with \
             `{}` or `{\"proxy\":null}` to clear and fall back to the process \
             `TURBO_SURF_PROXY` default. Enforcement reaches both the native \
             transport and the render tier. Reported (credentials stripped) \
             in `stealth_status`.",
        ),
        (
            "set_emulation",
            "Wire the built browser-emulation surface: colorScheme \
             (light|dark|no-preference), reducedMotion (reduce|no-preference), \
             locale (sets Accept-Language and navigator.language), geolocation \
             {latitude, longitude, accuracy?}, permissions [{origin?, \
             permissions:[]}], extraHTTPHeaders {name:value}, httpCredentials \
             {username,password,origin?}, and offline (bool). Any omitted field \
             clears that preference. Timezone is pinned at session boot and \
             changed by set_timezone, not here. Returns the resulting state.",
        ),
        (
            "set_bypass_consent",
            "Toggle consent-wall bypass (google/youtube 'before you continue' \
             interstitial). On by default: seeds the consent cookie so the real \
             page is served. Arg: enabled? (default true)",
        ),
        (
            "set_consent_socs",
            "Override the seeded SOCS consent value (param-driven). Arg: socs? \
             (string; omit/null = built-in default; \"\" = seed no SOCS, i.e. send \
             the raw consent-gated response so the real Accept-all handshake runs)",
        ),
        (
            "run_playwright",
            "Execute a Playwright-style script (page/locator/getBy*/expect, test() blocks) with config (script, url?, testIdAttribute?) over the engine — no browser",
        ),
        // session / network
        ("get_cookies", "Cookie jar as a storageState array"),
        // ===== storage_inspect (#566) =====
        (
            "storage_inspect",
            "Read the live page's client storage: { cookies, localStorage, \
             sessionStorage, indexedDB_summary }. Cookies always reflect the jar; \
             the JS stores are captured from the last render (null on the no-JS \
             tier). indexedDB_summary lists each database's name/version, object \
             store names and an approximate per-store record count (no full dumps). \
             On a retained Page the JS stores are read live; arg `frame?` (#578) \
             addresses a child document and reports that frame's own-origin \
             localStorage/sessionStorage (a frame with no held document rejects, \
             same as other frame reads; indexedDB_summary is the static-render \
             surface, null on the live read)",
        ),
        ("network_policy", "Configure immutable session host rules and independent default-off tracker blocking"),
        ("session_create", "Create isolated named session"),
        ("session_delete", "Delete named session"),
        (
            "session_list",
            "List named sessions and report the at-rest encryption posture \
             (algorithm, whether the key came from the host env var or was \
             auto-generated on first use)",
        ),
        ("session_checkpoint", "Save encrypted checkpoint for explicit origins"),
        ("session_restore", "Restore verified checkpoint into named session"),
        (
            "checkpoint_clean",
            "Delete checkpoint files older than `olderThanDays` (1-3650). \
             Keeps the auto-generated key file. Returns the deleted and kept \
             counts",
        ),
        ("checkpoint_delete", "Delete encrypted checkpoint"),
        ("set_cookie", "Add a cookie to the jar"),
        ("set_extra_headers", "Set extra request headers"),
        ("robots_check", "robots.txt allow check for a URL"),
        ("fetch_json", "Fetch a URL and parse JSON (no navigation)"),
        (
            "fetch_raw",
            "Fetch a URL and return the raw body (no navigation)",
        ),
        // bulk
        ("crawl", "Crawl a site (BFS) → page records"),
        ("batch", "Fetch + parse a list of URLs concurrently"),
        // ===== network_inventory (#565) =====
        (
            "network_inventory",
            "Structured inventory of the requests the page made → {requests: \
             [{url,method,status,ok,type,resourceType,target,frame,contextId,\
             kind,keepalive,beacon,phase,size,timing,observedAtSecs,\
             redirectFrom,provenance,downloadName,error}], \
             count, overflow, fields, relatedTool}. The structured network half \
             of events_read (#524): it reads the same captured network events \
             (never drains), rolling each response into one record. type is \
             xhr|fetch|document|script|img|other. method/url/status/type are \
             exact. frame is the owning document frame path (#582), the same \
             dotted index frame_map uses (joins the frame tree, works through \
             cross-origin SafeFrames); \"\"=main, null=no identity. kind/\
             keepalive/beacon mark tracking beacons (#584): sendBeacon=>\
             beacon:true, fetch keepalive=>keepalive:true. timing (#583) is \
             real startTime/duration/responseEnd/initiatorType from the engine \
             ResourceTiming buffer (script/img/link/css only; fetch/XHR/beacon \
             not recorded, sizes 0). size (Content-Length header only) and \
             initiator (resourceType + navigation) are best-effort — see the \
             `fields` map. Optional filters: target (opaque Page id), type, \
             frame (frame path, e.g. \"0.1\")",
        ),
        // ===== scan_affordances (#560) =====
        (
            "scan_affordances",
            "Grouped actionable-element taxonomy for the page/frame: form controls \
             (by owning form), submission points, links (internal/external/anchor/\
             mailto), buttons & click-handler elements, ARIA widgets, overlays/\
             consent banners and load-more triggers. Each entry carries a stable \
             ref, the native invoke verb and an effect honesty tag (exact via \
             native nav/submit/control or a real tracked listener; heuristic via \
             the onclick attribute). On a retained Page listeners are read live \
             (include_handlers) with delegated-ancestor attribution and optional \
             live-layout geometry (include_geometry); the static tier is heuristic",
        ),
        (
            "element_handlers",
            "Registered event listeners for one element (by selector): per event \
             type a count and capture/passive flags plus the source \
             (addEventListener | property). Live on a retained Page; null off it",
        ),
        // ===== end scan_affordances (#560) =====
        // ===== frame_map (#563) =====
        (
            "frame_map",
            "Enumerate the live iframe tree (nested frames, parent/child/depth) \
             with per-frame resolved src, same/cross-origin, sandbox, allow, \
             allowfullscreen, loading, name, live-layout geometry + \
             visibility/occlusion, loaded state and an ad/tracker/embed \
             classification. Requires create_page retained mode; honors \
             target/frame addressing (#537) and descends only into same-origin \
             content the engine holds",
        ),
        // ===== end frame_map (#563) =====
        // ===== list_scripts (#562) =====
        (
            "list_scripts",
            "Page-wide <script> inventory with full per-script metadata in one \
             call → {tier, count, scripts:[...], fieldExactness}. Each script: \
             resolved src (or inline content_sha256 + content_length), type \
             (classic|module|importmap|speculationrules|data), is_module, \
             is_async, defer, nomodule, crossorigin, integrity, referrerpolicy, \
             fetchpriority, the full attribute map (every data-* and other attr), \
             DOM index, owning frame, static_in_html, an ad/tracker/analytics \
             classification hint, and execution evidence. Attrs / src / order / \
             type are EXACT; classification is a HEURISTIC over an overridable \
             table (arg `classifiers`: [{pattern, category, vendor?}], highest \
             precedence). Execution (loaded/errored/executed, sourceHash/Bytes) \
             is EXACT on the render tier when the opt-in script inventory \
             (TURBO_SURF_JS_TRACE) captured it, and null on the no-JS tier — \
             never fabricated. Arg `frame?` filters by owning frame (the static \
             tier exposes only `main`). Arg `nested?` (retained Page only) also \
             reports scripts from same-origin child frames (friendly-iframe / ad \
             frames), each tagged with its frame id/url/origin/path; cross-origin \
             child frames stay invisible",
        ),
        // ===== set_of_mark_screenshot (#561) =====
        (
            "set_of_mark_screenshot",
            "Set-of-mark screenshot: a synthetic PNG (native layout + paint, no \
             browser — the `screenshot` raster path) with NUMBERED boxes drawn \
             over the actionable elements, plus a legend mapping each mark to the \
             element's stable ref, role, name and bbox so the agent can invoke a \
             ref next. Reuses scan_affordances (#560) for the element set + \
             live-layout geometry; marks only what it returns and only elements \
             it has a box for. Returns {artifact_id (the PNG), legend:[{mark,ref,\
             role,name,bbox}], count, truncated, view, image:{width,height,\
             mimeType}}. Requires a retained Page (create_page); geometry is \
             viewport-relative (page at scrollY 0). Bounded by max_marks \
             (default 50, cap 200); truncated reports when the set was larger",
        ),
        // ===== end set_of_mark_screenshot (#561) =====
        // ===== workflows (#549) =====
        (
            "workflow",
            "Run an ordered, bounded workflow over the retained Page (#523): a \
             list of steps, each naming a composable retained tool (navigation, \
             waits, reads/extraction, form-value setters, or a mutating action) \
             plus its args and an optional declared postcondition (expect: \
             {url_contains} or {selector,present}). Steps run in order via the \
             same per-tool dispatch; the run returns a per-step receipt \
             {index,tool,status,idempotent,postcondition?,result?}, a stop_reason \
             and a compact snapshot_delta (url/dom_len/title before→after). \
             Non-idempotent steps (click/submit/eval/key/mouse/drag) are BLOCKED \
             until approved per step (approve:true) or globally \
             (approve_side_effects:true) — the side effect is never executed \
             without a yes. The run stops at the first error, unmet \
             postcondition, blocked step or the deadline (deadline_ms); completed \
             receipts are preserved and the rest reported cancelled. The response \
             is bounded by max_bytes (largest results shed newest-first, \
             truncated flagged). Requires a retained Page (create_page)",
        ),
        // ===== end workflows (#549) =====
        // ===== form plans (#548) =====
        (
            "form_plan",
            "Fill a live form's typed fields, read back each field's ACTUAL value \
             + validity, and return a verified plan bound to the current document \
             generation WITHOUT submitting. Builds on fill_many with typed fields \
             (text/checkbox/radio/select/file; files via #525) and per-field \
             readback; the fill is the native input device, not script-dispatched \
             replay. Requires a retained Page (create_page). Commit the approval \
             separately with form_commit.",
        ),
        (
            "form_commit",
            "Submit the form bound by a form_plan exactly once, enforcing the \
             plan's Page target + document generation: a stale generation (the \
             Page navigated after the plan) or a second commit of the same plan \
             rejects. On submit it verifies the plan's declared url/text/selector \
             postconditions → receipt. Requires the same retained Page.",
        ),
        // ===== end form plans (#548) =====
        // ===== mcp collection (#550) =====
        (
            "collect",
            "Resumable collection over a paginated or virtualized list on a \
             retained Page: read items matching item_selector, dedup by a \
             caller-selected key (text | html | a named attribute), then advance \
             one step at a time by native scroll (#535 trusted wheel) or by \
             clicking an explicit pagination control, until an items/steps/time \
             limit, a stalled list (no_progress) or an exhausted control stops \
             it. Returns {items:[{key,text}], count, stop_reason \
             (max_items|max_steps|max_time|no_progress|exhausted), steps, \
             total_collected, cursor}. cursor is an opaque continuation scoped to \
             the live Page, returned only when a limit stopped the run; pass it \
             back to resume without re-emitting collected items (a cursor from \
             another page is refused). Requires create_page retained mode; there \
             is no static tier",
        ),
        // ===== end mcp collection (#550) =====
        // ===== ad_refresh_watch (#579) =====
        (
            "ad_refresh_watch",
            "Detect ad-slot refresh/reload over time by sampling the live frame \
             tree (#577) and diffing each frame id across samples. A same-origin \
             reload bumps the frame's document_generation (its url usually stays); \
             a cross-origin creative swap changes the frame's url, while the \
             generation is NOT observable across the origin boundary. The diff \
             checks the generation bump first (reported as a reload, even when the \
             url also moved) and falls back to a url change (url_change); frames \
             that only appear or disappear are not refreshes. Returns {events:\
             [{frame, kind (reload|url_change), old_generation, new_generation, \
             old_url, new_url, sample, elapsed_ms}], refresh_count, samples, \
             frames_tracked, stop_reason (max_samples|max_time)}. Bounded by \
             max_samples and a max_ms wall-clock budget. Requires create_page \
             retained mode; there is no static tier (the no-JS path holds no live \
             frame tree)",
        ),
        // ===== end ad_refresh_watch (#579) =====
    ];
    let mut list: Vec<Value> = specs
        .iter()
        .map(|(name, desc)| {
            json!({
                "name": name,
                "description": desc,
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": true }
            })
        })
        .collect();
    retained_tools::schemas(&mut list);
    artifact_tools::schemas(&mut list);
    dialog_tools::schemas(&mut list);
    wait_tools::schemas(&mut list);
    element_inspect::schemas(&mut list);
    performance_tools::schemas(&mut list);
    network_tools::schemas(&mut list);
    init_scripts::schemas(&mut list);
    target_address::schemas(&mut list);
    target_tools::schemas(&mut list);
    opening_control::schemas(&mut list);
    clipboard_tools::schemas(&mut list);
    crawl_tools::schemas(&mut list);
    input_tools::schemas(&mut list);
    visual_diff::schemas(&mut list);
    capture_tools::schemas(&mut list);
    annotated_screenshot::schemas(&mut list);
    locator_tools::schemas(&mut list);
    storage_tools::schemas(&mut list);
    storage_inspect::schemas(&mut list); // ===== storage_inspect frame addressing (#578) =====
    snapshot_shape::schemas(&mut list);
    a11y_audit::schemas(&mut list);
    list_scripts::schemas(&mut list); // ===== list_scripts nested frames (#581) =====
    sidecar_tools::schemas(&mut list);
    list.push(json!({"name":"detect_strategy","description":"Probe this session with a native fetch and bounded real JS render. Browser mint requires explicit allowBrowser opt-in and an already provisioned sidecar.","inputSchema":{"type":"object","properties":{"url":{"type":"string"},"allowBrowser":{"type":"boolean","default":false},"probe":{"type":"boolean","default":true},"deadlineMs":{"type":"integer","minimum":1,"maximum":120000}}}}));
    list.push(json!({"name":"strategy_verdict","description":"Return the last cached per-host detect_strategy verdict for a URL (defaults to the current page). Read-only: no navigation, no probing, no network traffic.","inputSchema":{"type":"object","properties":{"url":{"type":"string"}}}}));
    network_config::schemas(&mut list);
    list.push(timezone_tools::schema());
    list.push(layer_stack_tools::schema());
    json!({ "tools": list })
}

// --- tool dispatch ----------------------------------------------------------

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// Chrome's per-dimension bound (`Emulation.setDeviceMetricsOverride` rejects
/// larger widths/heights with the message `check_dimensions` reuses).
const MAX_DIMENSION: u64 = 10_000_000;

/// The largest surface `screenshot` rasterizes: 16384 x 16384 px (1 GiB RGBA).
/// Larger requests used to allocate unboundedly and stall the stdio server.
const MAX_SCREENSHOT_PIXELS: u64 = 16384 * 16384;

/// Reject a `width`/`height` argument above Chrome's 10,000,000 px bound.
fn check_dimensions(tool: &str, args: &Value) -> Result<(), String> {
    let over = |k| {
        args.get(k)
            .and_then(Value::as_u64)
            .is_some_and(|n| n > MAX_DIMENSION)
    };
    if over("width") || over("height") {
        return Err(format!(
            "{tool}: width and height values must be positive, not greater than {MAX_DIMENSION}"
        ));
    }
    Ok(())
}

/// A positive integer argument as `u32` (`0` and non-numbers yield `None`).
fn arg_u32(args: &Value, key: &str) -> Option<u32> {
    args.get(key)
        .and_then(Value::as_u64)
        .filter(|&n| n > 0)
        .map(|n| n.min(u32::MAX as u64) as u32)
}

/// Handle the small synchronous session-state setters (user agent / mode /
/// consent flags / fingerprint / history mirrors / in-memory snapshots). Returns
/// `None` when `name` is not one of them.
fn call_sync_session_tool(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    let out = match name {
        "set_user_agent" => {
            let user_agent = arg_str(args, "value").unwrap_or("").to_string();
            if let Err(error) = turbo_surf_render::RenderIdentity::new(
                Some(&user_agent),
                (!session.fingerprint.is_empty()).then_some(session.fingerprint.as_str()),
            ) {
                return Some(Err(error));
            }
            session.ua = Some(user_agent);
            session.sidecar.clear_headers();
            json!({ "ok": true })
        }
        "set_mode" => {
            return Some(render_policy::set_mode(session, args));
        }
        "set_bypass_consent" => {
            // Toggle consent-wall cookie seeding (google/youtube interstitial).
            // Default is on; pass `{ "enabled": false }` to fetch the raw response.
            let on = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            session.bypass_consent = Some(on);
            json!({ "bypassConsent": on })
        }
        "set_consent_socs" => {
            // Param-driven SOCS override. Omitted/null → built-in default; a string
            // (incl. "") is used verbatim ("" = seed no SOCS, raw consent-gated page).
            session.consent_socs = arg_str(args, "socs").map(str::to_string);
            json!({ "consentSocs": session.consent_socs })
        }
        "stealth_status" => session.stealth_status(),
        "set_fingerprint" => {
            return Some(
                session
                    .set_fingerprint(args.get("overrides").unwrap_or(args))
                    .inspect(|_| session.sidecar.clear_headers()),
            );
        }
        "latest_dom" => json!(session.dom_history.last()),
        "dom_history" => json!(session.dom_history),
        "requests" => json!(session.requests),
        // ===== network_inventory (#565) =====
        "network_inventory" => network_inventory::inventory(session, args),
        "list_targets" => json!({ "targets": session.list_targets() }),
        "close_target" => match arg_str(args, "id") {
            None => return Some(Err("close_target: missing 'id'".into())),
            Some(id) => match session.close_target(id) {
                Ok(removed) => json!({ "closed": removed }),
                Err(message) => return Some(Err(message)),
            },
        },
        "events_read" => {
            // Reject a non-integer `after` explicitly instead of quietly
            // falling back to 0 (which would replay the whole buffer and
            // make an agent loop forever on stale events).
            let after = match args.get("after") {
                None | Some(Value::Null) => None,
                Some(value) => match value.as_u64() {
                    Some(n) => Some(n),
                    None => {
                        return Some(Err(
                            "events_read: 'after' must be a non-negative integer".into()
                        ))
                    }
                },
            };
            let (events, next_cursor) = session.events_read(after);
            json!({ "events": events, "nextCursor": next_cursor })
        }
        "events_clear" => {
            session.events_clear();
            json!({ "ok": true })
        }
        "artifact_create" => match artifact_create_from_args(session, args) {
            Ok(value) => value,
            Err(message) => return Some(Err(message)),
        },
        "artifact_list" => json!({ "artifacts": session.artifact_list() }),
        "artifact_read" => match arg_str(args, "id") {
            None => return Some(Err("artifact_read: missing 'id'".into())),
            Some(id) => match session.artifact_read(id) {
                Ok(a) => json!({
                    "id": a.id,
                    "name": a.name,
                    "mime": a.mime,
                    "size": a.bytes.len(),
                    "bytesBase64": BASE64.encode(&a.bytes),
                    "createdAtSecs": a.created_at_secs,
                }),
                Err(message) => return Some(Err(message)),
            },
        },
        "artifact_delete" => match arg_str(args, "id") {
            None => return Some(Err("artifact_delete: missing 'id'".into())),
            Some(id) => match session.artifact_delete(id) {
                Ok(removed) => json!({
                    "deleted": {
                        "id": removed.id,
                        "name": removed.name,
                        "mime": removed.mime,
                        "size": removed.bytes.len(),
                    }
                }),
                Err(message) => return Some(Err(message)),
            },
        },
        _ => return None,
    };
    Some(Ok(out))
}

async fn refresh_checkpoint(session: &mut Session, name: &str, args: &Value) -> Result<(), String> {
    if name == "session_checkpoint" {
        let selected = args
            .get("name")
            .and_then(Value::as_str)
            .ok_or("missing name")?;
        session
            .named_sessions
            .get_mut(selected)
            .ok_or("unknown session")?
            .refresh_live_state()
            .await?;
    }
    Ok(())
}

/// Run a tool by name, returning its result value (the caller wraps it in the
/// MCP `content` envelope).
pub fn call_tool<'a>(
    session: &'a mut Session,
    name: &'a str,
    args: &'a Value,
) -> std::pin::Pin<Box<impl std::future::Future<Output = Result<Value, String>> + 'a>> {
    // Keep every tool's future state out of callers that also enter V8 directly.
    Box::pin(async move {
        network_config::validate_tool(name, args)?;
        if !matches!(name, "session_create" | "session_restore") {
            network_config::apply(selected_tool_session(session, args)?, args)?;
        }
        if name == "network_policy" {
            return Ok(network_config::status(selected_tool_session(
                session, args,
            )?));
        }
        if name == "set_timezone" {
            return timezone_tools::call(selected_tool_session(session, args)?, args).await;
        }
        if name == "stealth_status" {
            let session = selected_tool_session(session, args)?;
            session.refresh_timezone_status().await?;
            return Ok(session.stealth_status());
        }
        let access = match args.get("session_name") {
            Some(selected) => session
                .named_sessions
                .get(selected.as_str().ok_or("session_name must be a string")?)
                .ok_or("unknown session")?
                .client_hints
                .network_conditions()
                .access(),
            None => session.client_hints.network_conditions().access(),
        };
        let operation = Box::pin(call_tool_inner(session, name, args));
        turbo_surf_core::network_policy::scope(access, operation).await
    })
}

async fn call_tool_inner(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    refresh_checkpoint(session, name, args).await?;
    if let Some(result) = call_session_control(session, name, args).await {
        return result;
    }
    let session = selected_tool_session(session, args)?;
    if let Some(result) = call_strategy_tools(session, name, args).await {
        return result;
    }
    session.reap_favicon().await;
    session.prepare_file_state(name).await?;
    let normalized = target_address::normalize(session, name, args)?;
    let args = &normalized;
    if let Some(result) = snapshot_tools::call(session, name, args).await {
        return result;
    }
    let resolved;
    let args = if args.get("ref").is_some() {
        resolved = resolve_tool_reference(session, args).await?;
        &resolved
    } else {
        args
    };
    if let Some(result) = storage_dispatch::before_live(session, name, args).await {
        return result;
    }
    if let Some(result) = call_live_features(session, name, args).await {
        return result;
    }
    if let Some(result) = retained_tools::call(session, name, args).await {
        return result;
    }
    if let Some(res) = call_sync_session_tool(session, name, args) {
        return res;
    }
    boxed_tool_call(session, name, args).await
}

fn call_session_control<'a>(
    session: &'a mut Session,
    name: &'a str,
    args: &'a Value,
) -> futures_util::future::LocalBoxFuture<'a, Option<Result<Value, String>>> {
    Box::pin(async move {
        if let Some(result) = named_sessions::command(session, name, args) {
            return Some(result);
        }
        if dialog_tools::handles(name) {
            return Some(session.dialog_access().call(name, args));
        }
        if opening_control::handles(name) {
            return Some(session.opening_access().call(name, args).await);
        }
        None
    })
}

// Box this dispatch so native JS starts on a shallow poll stack.
fn call_strategy_tools<'a>(
    session: &'a mut Session,
    name: &'a str,
    args: &'a Value,
) -> futures_util::future::LocalBoxFuture<'a, Option<Result<Value, String>>> {
    Box::pin(async move {
        match name {
            "set_mode" if args["mode"] == "auto" => Some(auto_mode::set(session, args).await),
            "detect_strategy" | "mint_cookie" => {
                if ["target", "frame", "ref", "document_generation"]
                    .iter()
                    .any(|key| args.get(key).is_some())
                {
                    return Some(Err(
                        "Crawl strategy and mint tools are session-wide; omit document addresses"
                            .into(),
                    ));
                }
                Some(if name == "detect_strategy" {
                    strategy_tools::detect(session, args).await
                } else {
                    sidecar_tools::mint(session, args).await
                })
            }
            "inspect_browser_sidecar" => Some(sidecar_tools::inspect(session, args)),
            "strategy_verdict" => Some(strategy_tools::verdict(session, args)),
            "provision_browser_sidecar" => Some(Err(
                "provision_browser_sidecar requires an MCP task-augmented tools/call".into(),
            )),
            _ => None,
        }
    })
}

#[cfg(test)]
#[path = "strategy_dispatch_tests.rs"]
mod strategy_dispatch_tests;

fn selected_tool_session<'a>(
    session: &'a mut Session,
    args: &Value,
) -> Result<&'a mut Session, String> {
    match args.get("session_name") {
        Some(selected) => session
            .named_sessions
            .get_mut(selected.as_str().ok_or("session_name must be a string")?)
            .ok_or_else(|| "unknown session".into()),
        None => Ok(session),
    }
}

async fn resolve_tool_reference(session: &mut Session, args: &Value) -> Result<Value, String> {
    match locator_tools::resolve_args(session, args).await? {
        Some(resolved) => Ok(resolved),
        None => snapshot_tools::resolve_args(session, args).await,
    }
}

async fn call_live_features(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        name if target_address::handles(name) => {
            Some(target_address::run(session, name, args).await)
        }
        name if target_tools::handles(name) => Some(target_tools::run(session, name, args).await),
        name if clipboard_tools::handles(name) => Some(clipboard_tools::run(session, args).await),
        name if input_tools::handles(name) => Some(input_tools::run(session, name, args).await),
        name if init_scripts::handles(name) => Some(init_scripts::run(session, name, args).await),
        name if event_tools::handles(name) => Some(event_tools::run(session, name, args).await),
        name if network_tools::handles(name) => Some(network_tools::run(session, name, args).await),
        name if visual_diff::handles(name) => Some(visual_diff::run(session, name, args).await),
        name if annotated_screenshot::handles(name, args) => {
            Some(annotated_screenshot::run(session, args).await)
        }
        "get_by" => Some(locator_tools::run(session, args).await),
        name if performance_tools::handles(name) => {
            Some(performance_tools::run(session, args).await)
        }
        name if capture_tools::handles(name) => Some(capture_tools::run(session, name, args).await),
        name if element_inspect::handles(name) => {
            Some(element_inspect::run(session, name, args).await)
        }
        name if wait_tools::handles(name) => Some(wait_tools::run(session, name, args).await),
        name if a11y_audit::handles(name) => Some(a11y_audit::run(session, args).await),
        _ => None,
    }
}

// Construct large dispatch state before polling it, so the construction frame
// does not occupy the same stack as a nested V8 runtime initialization.
fn boxed_tool_call<'a>(
    session: &'a mut Session,
    name: &'a str,
    args: &'a Value,
) -> std::pin::Pin<Box<impl std::future::Future<Output = Result<Value, String>> + 'a>> {
    Box::pin(call_async_tool(session, name, args))
}

async fn call_async_tool(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let sel = || arg_str(args, "selector").ok_or_else(|| format!("{name}: missing 'selector'"));
    let val = || arg_str(args, "value").unwrap_or("").to_string();
    let script = || arg_str(args, "script").ok_or_else(|| format!("{name}: missing 'script'"));
    match name {
        // --- navigation ---
        "goto" => {
            session
                .goto(arg_str(args, "url").ok_or("goto: missing 'url'")?)
                .await
        }
        "fetch_markdown" => tool_fetch_markdown(session, args).await,
        "fetch_markdown_batch" => tool_fetch_markdown_batch(args).await,
        "web_search" => tool_search(session, args).await,
        "web_search_set_engine" => tool_search_set_engine(session, args),
        "web_search_strategies" => Ok(tool_search_strategies(session)),
        "web_search_load_strategy" => tool_search_load_strategy(session, args),
        "web_search_reset_strategy" => tool_search_reset_strategy(session, args),
        "web_search_setup_browser" => tool_setup_browser(args).await,
        "reload" => session.reload().await,
        "go_back" => session.go_back().await,
        "go_forward" => session.go_forward().await,
        // --- interaction ---
        "click" | "click_selector" => session.click(sel()?).await,
        "submit" => session.submit(arg_str(args, "selector")).await,
        "fill" | "fill_selector" => {
            let (s, v) = (sel()?.to_string(), val());
            session.mutate(&s, |t, h| view::fill_value(t, h, &v))
        }
        "fill_many" => tool_fill_many(session, args),
        "check" => {
            let s = sel()?.to_string();
            session.mutate(&s, |t, h| view::set_checked(t, h, true))
        }
        "uncheck" => {
            let s = sel()?.to_string();
            session.mutate(&s, |t, h| view::set_checked(t, h, false))
        }
        "select_option" => {
            let (s, v) = (sel()?.to_string(), val());
            session.mutate(&s, |t, h| {
                view::select_option(t, h, &v);
            })
        }
        // --- render / JS tier ---
        "eval_js" | "evaluate" => session.eval_js(script()?),
        "inject_js" => session.inject_js(script()?).await,
        "render" => match arg_str(args, "script") {
            Some(s) => session.inject_js(s).await,
            None => session
                .render_current()
                .await
                .map(|()| json!({ "ok": true })),
        },
        "probe" => session.probe().await,
        "analyze_akamai" => {
            session
                .analyze_akamai(args.get("retry").and_then(|v| v.as_bool()).unwrap_or(false))
                .await
        }
        "solve_recaptcha" => {
            let url = arg_str(args, "url").ok_or("solve_recaptcha: missing 'url'")?;
            session
                .solve_recaptcha(
                    url,
                    arg_str(args, "sitekey").map(str::to_string),
                    arg_str(args, "action").map(str::to_string),
                )
                .await
        }
        "probe_mint" => {
            let url = arg_str(args, "url").ok_or("probe_mint: missing 'url'")?;
            probe_mint(url).await
        }
        "human_interact" => session.human_interact(args).await,
        "screenshot" => session.screenshot(args).await,
        "set_viewport" => session.set_viewport(args),
        "set_emulation" => session.set_emulation(args),
        "set_proxy" => session.set_proxy(args),
        "run_playwright" => tool_run_playwright(session, args).await,
        // --- session / network / bulk ---
        _ => call_network_or_read_tool(session, name, args).await,
    }
}

/// Session/network and bulk tools, plus the DOM-read fallback. Split out of
/// [`call_tool`] to keep each dispatch under the complexity gate.
async fn call_network_or_read_tool(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "set_extra_headers" => tool_set_headers(session, args),
        "get_cookies" => {
            serde_json::from_str(&session.jar.storage_state()).map_err(|e| e.to_string())
        }
        // ===== storage_inspect (#566) =====
        "storage_inspect" => storage_inspect::inspect(session, args).await,
        "set_cookie" => tool_set_cookie(session, args),
        "fetch_raw" => session
            .fetch_body(arg_str(args, "url").ok_or("fetch_raw: missing 'url'")?)
            .await
            .map(Value::String),
        "fetch_json" => {
            let body = session
                .fetch_body(arg_str(args, "url").ok_or("fetch_json: missing 'url'")?)
                .await?;
            serde_json::from_str(&body).map_err(|e| format!("invalid JSON: {e}"))
        }
        "robots_check" => tool_robots_check(session, args).await,
        "crawl" if session.mode == "auto" => auto_crawl::crawl(session, args).await,
        "batch" if session.mode == "auto" => auto_crawl::batch(session, args).await,
        "crawl" => tool_crawl(args).await,
        "batch" => tool_batch(args).await,
        _ => call_read_tool(session, name, args),
    }
}

fn call_read_tool(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let tree = session.tree()?;
    let root = tree.root();
    let base = session.url.clone();
    match name {
        "markdown" => Ok(json!(view::markdown(tree, root, &base))),
        "text" => Ok(json!(view::text(tree, root))),
        "html" => Ok(json!(serialize_inner(tree, root))),
        "links" => Ok(json!(view::links(tree, &base))),
        "interactive_elements" => Ok(json!(view::interactive_elements(tree, &base, true))),
        // ===== scan_affordances (#560) =====
        "scan_affordances" => scan_affordances::static_scan(tree, &base, args),
        "element_handlers" => scan_affordances::static_handlers(tree, args),
        // ===== end scan_affordances (#560) =====
        // ===== set_of_mark_screenshot (#561) =====
        "set_of_mark_screenshot" => set_of_mark::static_unsupported(),
        // ===== end set_of_mark_screenshot (#561) =====
        "accessibility_tree" => Ok(json!(view::accessibility_tree(tree))),
        "aria_snapshot" => Ok(json!(aria_snapshot_body(tree))),
        "hydration_state" => Ok(json!(view::extract_hydration_state(tree))),
        "detect" => Ok(json!(view::detect_js_required(tree, None, None))),
        "detect_js" => Ok(json!(view::detect_js_required(tree, None, None))),
        "query" => tool_query(tree, root, args),
        "get_by" => tool_get_by(tree, args),
        "find_text" => tool_find_text(tree, args),
        "extract" => tool_extract(tree, &base, args),
        // ===== extraction contract (#553) =====
        "extract_contract" => {
            let schema = args
                .get("schema")
                .ok_or("extract_contract: missing 'schema'")?;
            extract_contract::run(
                tree,
                &parse_schema(schema),
                &base,
                session.snapshot_document_generation,
                args,
            )
        }
        // ===== end extraction contract (#553) =====
        "extract_links" => Ok(json!(view::links(tree, &base))),
        "snapshot" => Ok(tool_snapshot(tree, &base)),
        "get_attribute" => tool_get_attribute(tree, args),
        "text_content" => Ok(json!(first(tree, args)?.map(|h| tree.text_content(h)))),
        "inner_html" => Ok(json!(first(tree, args)?.map(|h| serialize_inner(tree, h)))),
        "input_value" => Ok(json!(
            first(tree, args)?.map(|h| view::input_value_of(tree, h))
        )),
        "count" => Ok(json!(count_matches(tree, args)?)),
        "aria_role" => Ok(json!(first(tree, args)?.map(|h| view::role_of(tree, h)))),
        "accessible_name" => Ok(json!(
            first(tree, args)?.map(|h| view::accessible_name(tree, h))
        )),
        "accessible_description" => Ok(json!(
            first(tree, args)?.map(|h| view::accessible_description(tree, h))
        )),
        "is_visible" => Ok(json!(bool_accessor(tree, args, view::is_visible)?)),
        "is_checked" => Ok(json!(bool_accessor(tree, args, view::is_checked)?)),
        "is_enabled" => Ok(json!(bool_accessor(tree, args, view::is_enabled)?)),
        "is_editable" => Ok(json!(bool_accessor(tree, args, view::is_editable)?)),
        "is_empty" => Ok(json!(bool_accessor(tree, args, view::is_empty)?)),
        // no focus state on a static parsed DOM — honest constant.
        "is_focused" => Ok(json!(false)),
        // ===== list_scripts (#562) =====
        "list_scripts" => list_scripts::tool_list_scripts(
            tree,
            &base,
            session.rendered_script_inventory.as_ref(),
            args,
        ),
        _ => Err(format!("unknown tool: {name}")),
    }
}

// Apply a `(tree, handle) -> bool` view accessor to the first selector match
// (false when nothing matches).
fn bool_accessor(tree: &Tree, args: &Value, f: fn(&Tree, Handle) -> bool) -> Result<bool, String> {
    Ok(first(tree, args)?.is_some_and(|h| f(tree, h)))
}

fn count_matches(tree: &Tree, args: &Value) -> Result<usize, String> {
    let sel = arg_str(args, "selector").ok_or("count: missing 'selector'")?;
    Ok(tree.query_selector_all(sel).iter().count())
}

fn tool_find_text(tree: &Tree, args: &Value) -> Result<Value, String> {
    let text = arg_str(args, "text").ok_or("find_text: missing 'text'")?;
    let out: Vec<Value> = view::by_text(tree, text, TextMode::Substring)
        .iter()
        .map(|&h| json!({ "node": h.raw(), "text": view::text(tree, h) }))
        .collect();
    Ok(json!(out))
}

// A combined page snapshot (url + title + interactive elements + links) — the
// one-call orienting view an agent reaches for first.
fn tool_snapshot(tree: &Tree, base: &str) -> Value {
    json!({
        "url": base,
        "title": title_of(tree),
        "interactive_elements": view::interactive_elements(tree, base, true),
        "links": view::links(tree, base),
    })
}

// First selector match handle (or None), for accessor tools.
fn first(tree: &Tree, args: &Value) -> Result<Option<Handle>, String> {
    let sel = arg_str(args, "selector").ok_or("missing 'selector'")?;
    Ok(tree.query_selector(sel))
}

fn tool_get_attribute(tree: &Tree, args: &Value) -> Result<Value, String> {
    let name = arg_str(args, "name").ok_or("get_attribute: missing 'name'")?;
    let v = first(tree, args)?.and_then(|h| tree.get_attribute(h, name));
    Ok(json!(v))
}

fn aria_snapshot_body(tree: &Tree) -> String {
    match tree.query_selector("body") {
        Some(b) => view::aria_snapshot(tree, b),
        None => unreachable!("the HTML parser always creates <body>"),
    }
}

fn tool_query(tree: &Tree, root: Handle, args: &Value) -> Result<Value, String> {
    let selector = arg_str(args, "selector").ok_or("query: missing 'selector'")?;
    let ty = match arg_str(args, "type") {
        Some("css") => QueryType::Css,
        Some("xpath") => QueryType::Xpath,
        _ => QueryType::Auto,
    };
    Ok(json!(view::query(tree, root, selector, ty)))
}

fn tool_get_by(tree: &Tree, args: &Value) -> Result<Value, String> {
    let name = arg_str(args, "name").map(|n| (n, TextMode::Substring));
    let hits = if let Some(role) = arg_str(args, "role") {
        view::by_role(tree, role, name)
    } else if let Some(text) = arg_str(args, "text") {
        view::by_text(tree, text, TextMode::Substring)
    } else if let Some(label) = arg_str(args, "label") {
        view::by_label(tree, label, TextMode::Substring)
    } else {
        return Err("get_by: need one of role/text/label".to_string());
    };
    let out: Vec<Value> = hits
        .iter()
        .map(|&h| json!({ "node": h.raw(), "text": view::text(tree, h) }))
        .collect();
    Ok(json!(out))
}

// Parse a JSON schema object into the view Field map (selector/attr/type/list/fields).
fn parse_schema(v: &Value) -> BTreeMap<String, Field> {
    v.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, spec)| (k.clone(), parse_field(spec)))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_field(spec: &Value) -> Field {
    Field {
        selector: arg_str(spec, "selector").map(str::to_string),
        attr: arg_str(spec, "attr").map(str::to_string),
        ftype: match arg_str(spec, "type") {
            Some("number") => FieldType::Number,
            Some("boolean") => FieldType::Boolean,
            _ => FieldType::String,
        },
        list: spec.get("list").and_then(Value::as_bool).unwrap_or(false),
        fields: spec.get("fields").map(parse_schema),
    }
}

fn tool_extract(tree: &Tree, base: &str, args: &Value) -> Result<Value, String> {
    let schema = args.get("schema").ok_or("extract: missing 'schema'")?;
    Ok(view::extract_schema(tree, &parse_schema(schema), base))
}

fn tool_fill_many(session: &mut Session, args: &Value) -> Result<Value, String> {
    let map = args
        .get("values")
        .and_then(Value::as_object)
        .ok_or("fill_many: missing 'values' object")?;
    let pairs: Vec<(String, String)> = map
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
        .collect();
    for (s, v) in &pairs {
        session.mutate(s, |t, h| view::fill_value(t, h, v))?;
    }
    Ok(json!({ "filled": pairs.len() }))
}

fn tool_set_headers(session: &mut Session, args: &Value) -> Result<Value, String> {
    let map = args
        .get("headers")
        .and_then(Value::as_object)
        .ok_or("set_extra_headers: missing 'headers' object")?;
    let mut headers = session.headers.clone();
    for (k, v) in map {
        if let Some(s) = v.as_str() {
            headers.insert(k.clone(), s.to_string());
        }
    }
    session
        .browsing_storage
        .context_emulation_handle()
        .set_extra_http_headers(headers.clone())?;
    session.headers = headers;
    session.sidecar.clear_headers();
    Ok(json!({ "ok": true }))
}

fn tool_set_cookie(session: &mut Session, args: &Value) -> Result<Value, String> {
    set_jar_cookie(&mut session.jar, args)
}

fn set_jar_cookie(jar: &mut CookieJar, args: &Value) -> Result<Value, String> {
    let name = arg_str(args, "name").ok_or("set_cookie: missing 'name'")?;
    let value = arg_str(args, "value").unwrap_or("");
    let domain = arg_str(args, "domain").unwrap_or("");
    let path = arg_str(args, "path").unwrap_or("/");
    let expires = args.get("expires").and_then(Value::as_f64);
    jar.add(name, value, domain, path, expires);
    Ok(json!({ "ok": true }))
}

// Net-backed robots fetcher (the trait ships only test stubs in core).
struct NetFetcher;
#[async_trait::async_trait]
impl RobotsFetcher for NetFetcher {
    async fn fetch_text(&self, url: &str) -> Result<(u16, String), ()> {
        let opts = FetchOptions {
            allow_non_html: true,
            ..Default::default()
        };
        fetch_html(url, opts)
            .await
            .map(|r| (r.status, r.html))
            .map_err(|_| ())
    }
}

async fn tool_robots_check(session: &Session, args: &Value) -> Result<Value, String> {
    let url = arg_str(args, "url").unwrap_or(&session.url);
    if url.is_empty() {
        return Err("robots_check: missing 'url'".to_string());
    }
    let ua = session.ua.as_deref().unwrap_or("turbo-surf");
    let mut cache = RobotsCache::new(NetFetcher);
    let allowed = cache.allowed(url, ua, 0).await;
    Ok(json!({ "url": url, "allowed": allowed }))
}

async fn tool_crawl(args: &Value) -> Result<Value, String> {
    let item_selector = arg_str(args, "itemSelector").map(str::to_string);
    let options = crawl_tools::options(args)?;
    let nav = TurboNavigator::default()
        .with_item_selector(item_selector)
        .with_user_agent(Some(options.user_agent.clone()));
    let recs = run_crawl(options, std::sync::Arc::new(nav)).await;
    let out: Vec<Value> = recs
        .iter()
        .map(|r| json!({ "url": r.url, "status": r.status, "title": r.title, "items": r.items, "error": r.error }))
        .collect();
    Ok(json!(out))
}

async fn tool_batch(args: &Value) -> Result<Value, String> {
    crawl_tools::reject_batch_policy(args)?;
    let urls: Vec<String> = args
        .get("urls")
        .and_then(Value::as_array)
        .ok_or("batch: missing 'urls' array")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let concurrency = args.get("concurrency").and_then(Value::as_u64).unwrap_or(4) as usize;
    let results = batch_urls(&TurboNavigator::default(), urls, concurrency).await;
    let out: Vec<Value> = results
        .iter()
        .map(|(url, r)| match r {
            Ok(nav) => json!({ "url": url, "status": nav.status, "title": nav.title }),
            Err(e) => json!({ "url": url, "error": e }),
        })
        .collect();
    Ok(json!(out))
}

// --- JSON-RPC envelope ------------------------------------------------------

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

// JSON-RPC 2.0 error codes (spec section 5.1).
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

fn err(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The response to a stdin line that is not JSON: `-32700` with `id: null`.
pub fn parse_error() -> Value {
    err(Value::Null, PARSE_ERROR, "Parse error")
}

fn initialize_result(profile: tool_profile::Profile) -> Value {
    json!({
        "protocolVersion": "2024-11-05",
        "capabilities": { "tools": {}, "resources": {} },
        "serverInfo": { "name": "turbo-surf", "version": VERSION },
        "instructions": tool_profile::instructions(profile)
    })
}

/// Whether `tools/list` advertises `name`.
/// Decode a `artifact_create` call's base64 payload + metadata and hand it to
/// `Session::artifact_create`. Explicit per-arg errors replace silent defaults.
fn artifact_create_from_args(session: &mut Session, args: &Value) -> Result<Value, String> {
    let bytes_b64 = arg_str(args, "bytesBase64").ok_or("artifact_create: missing 'bytesBase64'")?;
    let bytes = file_payloads::decode_base64(bytes_b64, MAX_ARTIFACT_BYTES)?;
    let name = arg_str(args, "name").unwrap_or("artifact");
    let mime = arg_str(args, "mime").unwrap_or("");
    let descriptor = session.artifact_create(bytes, name, mime)?;
    Ok(json!({
        "id": descriptor.id,
        "name": descriptor.name,
        "mime": descriptor.mime,
        "size": descriptor.size,
        "createdAtSecs": descriptor.created_at_secs,
    }))
}

fn is_listed_tool(name: &str) -> bool {
    tools()["tools"]
        .as_array()
        .is_some_and(|list| list.iter().any(|t| t["name"] == name))
}

/// `tools/call`: bad params and unknown tools are `Err` (JSON-RPC `-32602`);
/// a tool that runs and fails is an MCP result with `isError: true`, so the
/// model sees the message (MCP 2024-11-05, Tools > Error Handling).
async fn tools_call(session: &mut Session, params: &Value) -> Result<Value, String> {
    let name = arg_str(params, "name").ok_or("tools/call: missing 'name'")?;
    let args = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => return Err("tools/call: 'arguments' must be an object".into()),
    };
    if !is_listed_tool(name) {
        return Err(format!("unknown tool: {name}"));
    }
    output_policy::process_policy()?;
    if let Some(task) = params.get("task") {
        if name != "provision_browser_sidecar" || !session.task_protocol {
            return Err(
                "Task support requires negotiated MCP 2025-11-25 and provision_browser_sidecar"
                    .into(),
            );
        }
        if !task.is_object() {
            return Err("task must be an object".into());
        }
        let ttl = match task.get("ttl") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .ok_or("Task ttl must be an unsigned integer or null")?,
            ),
        };
        network_config::validate_tool(name, &args)?;
        let selected = selected_tool_session(session, &args)?;
        network_config::apply(selected, &args)?;
        return sidecar_tools::provision(selected, &args, ttl);
    }
    output_sources::begin(session, &args);
    let result = call_tool(session, name, &args).await;
    let origin = output_sources::finish(session, name, &args);
    output_policy::tool_result(result, origin)
}

async fn tools_call_response(session: &mut Session, id: Value, params: &Value) -> Value {
    if params.get("name").and_then(Value::as_str) == Some("provision_browser_sidecar")
        && params.get("task").is_none()
    {
        return err(
            id,
            METHOD_NOT_FOUND,
            "provision_browser_sidecar requires task augmentation",
        );
    }
    if params.get("task").is_some_and(Value::is_object)
        && (params["name"] != "provision_browser_sidecar" || !session.task_protocol)
    {
        return err(
            id,
            METHOD_NOT_FOUND,
            "Task augmentation is unavailable for this tool or protocol",
        );
    }
    match tools_call(session, params).await {
        Ok(result) => ok(id, result),
        Err(error) => err(id, INVALID_PARAMS, &error),
    }
}

#[cfg(test)]
#[path = "required_task_protocol_tests.rs"]
mod required_task_protocol_tests;

/// Validate process-wide output settings before accepting server requests.
pub fn validate_output_policy() -> Result<(), String> {
    output_policy::process_policy().map(|_| ())
}

/// Handle one JSON-RPC message, returning the response object (or `None` for a
/// notification, which has no `id`). A message that is not a request object
/// (no string `method`) is `-32600`.
pub async fn handle(session: &mut Session, req: &Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(err(Value::Null, INVALID_REQUEST, "Invalid Request"));
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return id.map(|id| err(id, INVALID_REQUEST, "Invalid Request"));
    };
    // Notifications (no id) get no response.
    let id = id?;
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    if let Some(response) = session.task_access().rpc(req).await {
        return Some(response);
    }
    Some(match method {
        "initialize" => {
            // Optional per-client profile override (#552), layered over the
            // launch-time `TURBO_SURF_MCP_PROFILE` default.
            if let Some(selector) = params
                .pointer("/capabilities/experimental/toolProfile")
                .and_then(Value::as_str)
            {
                session.profile = tool_profile::Profile::parse(Some(selector));
            }
            session.task_protocol = params["protocolVersion"] == "2025-11-25";
            let mut result = initialize_result(session.profile);
            if session.task_protocol {
                result["protocolVersion"] = json!("2025-11-25");
                result["capabilities"]["tasks"] =
                    json!({"list":{},"cancel":{},"requests":{"tools":{"call":{}}}});
            }
            ok(id, result)
        }
        "ping" => ok(id, json!({})),
        "tools/list" => ok(id, tool_profile::apply(tools(), session.profile)),
        "tools/call" => tools_call_response(session, id, &params).await,
        "resources/list" => ok(id, tool_profile::resources_list()),
        "resources/read" => match tool_profile::read(&params) {
            Ok(r) => ok(id, r),
            Err(e) => err(id, INVALID_PARAMS, &e),
        },
        other => err(id, METHOD_NOT_FOUND, &format!("Method not found: {other}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "<html><head><title>T</title></head><body>\
        <main><h1>Hi</h1><p>para</p></main>\
        <a href='/x'>L</a><button>Go</button>\
        <div id='app'></div><script src='/a.js'></script>\
        <script id='__NEXT_DATA__' type='application/json'>{\"p\":1}</script>\
        </body></html>";

    fn loaded() -> Session {
        let mut s = Session::new();
        s.load("https://x.test/", PAGE);
        s
    }

    async fn call(s: &mut Session, name: &str, args: Value) -> Value {
        call_tool(s, name, &args).await.unwrap()
    }

    #[tokio::test]
    async fn unsupported_screenshot_format_preserves_session_and_artifacts() {
        let mut session = Session::new();
        session.load("https://capture.invalid/", "<p>ready</p>");
        let before = session.artifact_list();
        let args = json!({"format":"gif","width":2,"height":3,"deviceScale":2,"external_css":false,"images":false,"fonts":false});
        assert_eq!(
            session.screenshot(&args).await.unwrap_err(),
            "screenshot: unknown format 'gif' (png|svg)"
        );
        assert_eq!(session.url, "https://capture.invalid/");
        assert_eq!(session.artifact_list(), before);
        let image=session.screenshot(&json!({"format":"png","width":2,"height":3,"deviceScale":2,"external_css":false,"images":false,"fonts":false})).await.unwrap();
        assert_eq!(
            (image["width"].as_u64(), image["height"].as_u64()),
            (Some(4), Some(6))
        );
    }

    // ===== storage_inspect (#566) =====
    // A localhost page that plants a cookie (response header), local/session
    // storage and an IndexedDB database (two records in `items`, one empty
    // store) so a rendered `storage_inspect` has all four surfaces to report.
    async fn spawn_storage_server() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await.unwrap_or(0);
                    let body = "<html><body><script>\
                        localStorage.setItem('ls_key', 'ls_value');\
                        sessionStorage.setItem('ss_key', 'ss_value');\
                        const open = indexedDB.open('inspect_db', 1);\
                        open.onupgradeneeded = (event) => {\
                            const db = event.target.result;\
                            const items = db.createObjectStore('items', { keyPath: 'id' });\
                            items.add({ id: 1, name: 'alpha' });\
                            items.add({ id: 2, name: 'beta' });\
                            db.createObjectStore('empty', { keyPath: 'id' });\
                        };\
                        </script></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: sid=synthetic-1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        port
    }

    #[tokio::test(flavor = "current_thread")]
    async fn storage_inspect_reports_cookies_and_js_storage_after_render() {
        let port = spawn_storage_server().await;
        let mut s = Session::new();
        s.mode = "js".into();
        s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        let out = call(&mut s, "storage_inspect", json!({})).await;
        // Cookie comes from the response header, through the jar.
        let cookies = out["cookies"].as_array().expect("cookies array");
        assert!(
            cookies
                .iter()
                .any(|c| c["name"] == "sid" && c["value"] == "synthetic-1"),
            "cookie reported: {out}"
        );
        assert_eq!(out["localStorage"]["ls_key"], "ls_value", "{out}");
        assert_eq!(out["sessionStorage"]["ss_key"], "ss_value", "{out}");
        let dbs = out["indexedDB_summary"].as_array().expect("idb array");
        assert_eq!(dbs.len(), 1, "one database: {out}");
        assert_eq!(dbs[0]["name"], "inspect_db");
        let counts: std::collections::BTreeMap<&str, &Value> = dbs[0]["objectStores"]
            .as_array()
            .unwrap()
            .iter()
            .map(|store| (store["name"].as_str().unwrap(), &store["recordCount"]))
            .collect();
        assert_eq!(counts["items"], 2, "items record count: {out}");
        assert_eq!(counts["empty"], 0, "empty store record count: {out}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn storage_inspect_is_honest_on_the_no_js_tier() {
        let port = spawn_storage_server().await;
        let mut s = Session::new();
        // Default (no-js) tier: cookies still flow, JS storage is null (not run).
        s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        let out = call(&mut s, "storage_inspect", json!({})).await;
        let cookies = out["cookies"].as_array().expect("cookies array");
        assert!(
            cookies.iter().any(|c| c["name"] == "sid"),
            "cookie reported: {out}"
        );
        assert_eq!(out["localStorage"], Value::Null, "{out}");
        assert_eq!(out["sessionStorage"], Value::Null, "{out}");
        assert_eq!(out["indexedDB_summary"], Value::Null, "{out}");
    }

    // storage_inspect frame addressing (#578): on a retained Page the JS stores
    // are read live, and `frame` runs WEB_STORAGE_READER in the addressed child
    // document's realm (#564's resolver) instead of the top realm. A same-origin
    // child shares its origin's storage area with the parent (correct web
    // behaviour); a frame on an opaque origin (sandboxed) can't reach storage, so
    // the reader reports null honestly; an unaddressable frame rejects exactly as
    // every other frame-addressed read does.
    const FRAME_STORAGE_APP: &str = "<main><h1>Parent</h1>\
<script>localStorage.setItem('top_ls','parent');sessionStorage.setItem('top_ss','parent');</script></main>\
<iframe srcdoc=\"<main><h2>Same origin</h2>\
<script>localStorage.setItem('child_ls','child');sessionStorage.setItem('child_ss','child');</script></main>\"></iframe>\
<iframe sandbox srcdoc=\"<main><h2>Opaque</h2>\
<script>try{localStorage.setItem('blocked','1')}catch(e){}</script></main>\"></iframe>";

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn storage_inspect_reads_the_addressed_frame_realm() {
        let mut s = Session::new();
        let opened = call_tool(
            &mut s,
            "create_page",
            &json!({"url":"https://host.test/","html":FRAME_STORAGE_APP}),
        )
        .await
        .unwrap();
        let frames = opened["targets"][0]["frames"].as_array().unwrap();
        let child = frames[1]["id"].as_str().unwrap().to_owned();
        let opaque = frames[2]["id"].as_str().unwrap().to_owned();

        // No `frame`: the selected page's top realm, read live on the retained Page.
        let top = call_tool(&mut s, "storage_inspect", &json!({}))
            .await
            .unwrap();
        assert_eq!(top["localStorage"]["top_ls"], "parent", "top realm: {top}");
        assert_eq!(
            top["sessionStorage"]["top_ss"], "parent",
            "top realm: {top}"
        );
        assert!(top["cookies"].is_array(), "cookies still reported: {top}");
        // indexedDB_summary is the static-render surface; the live read nulls it.
        assert_eq!(top["indexedDB_summary"], Value::Null, "{top}");

        // `frame`: the same-origin child's realm. It shares the parent's origin
        // storage area, so the child's own write is visible through the frame read.
        let in_child = call_tool(&mut s, "storage_inspect", &json!({"frame":child}))
            .await
            .unwrap();
        assert_eq!(
            in_child["localStorage"]["child_ls"], "child",
            "child: {in_child}"
        );
        assert_eq!(
            in_child["sessionStorage"]["child_ss"], "child",
            "child: {in_child}"
        );

        // An opaque-origin (sandboxed) frame can't reach Web Storage: the reader
        // reports null honestly rather than fabricating or leaking the top realm's.
        let in_opaque = call_tool(&mut s, "storage_inspect", &json!({"frame":opaque}))
            .await
            .unwrap();
        assert_eq!(
            in_opaque["localStorage"],
            Value::Null,
            "opaque: {in_opaque}"
        );
        assert_eq!(
            in_opaque["sessionStorage"],
            Value::Null,
            "opaque: {in_opaque}"
        );

        // An unaddressable frame (detached, unknown, or a cross-origin document the
        // engine holds no handle for) rejects exactly as other frame reads do.
        let rejected =
            call_tool(&mut s, "storage_inspect", &json!({"frame":"frame-missing"})).await;
        assert_eq!(rejected.unwrap_err(), "Unknown or detached frame ID");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn storage_inspect_frame_in_static_mode_is_rejected_before_dispatch() {
        // Off a retained Page a `frame` arg never reaches the storage read: the
        // retained router refuses target addressing without create_page.
        let mut s = loaded();
        let err = call_tool(&mut s, "storage_inspect", &json!({"frame":"frame-1"}))
            .await
            .unwrap_err();
        assert!(err.contains("retained mode"), "{err}");
    }

    #[test]
    fn storage_inspect_tool_is_registered_with_a_schema() {
        let tools = tools();
        let tool = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "storage_inspect")
            .expect("storage_inspect is advertised in tools()");
        // #578: the optional retained-Page addressing args are advertised.
        let props = &tool["inputSchema"]["properties"];
        assert_eq!(props["frame"]["type"], "string", "frame arg: {tool}");
        assert_eq!(props["target"]["type"], "string", "target arg: {tool}");
        assert_eq!(
            props["document_generation"]["type"], "integer",
            "document_generation arg: {tool}"
        );
    }

    // list_scripts (#562): the no-JS tier returns exact static metadata and null
    // execution evidence; a retained render inventory merges as exact evidence.
    #[tokio::test(flavor = "current_thread")]
    async fn list_scripts_no_js_tier_then_merges_render_inventory() {
        let mut s = loaded();
        let out = call(&mut s, "list_scripts", json!({})).await;
        assert_eq!(out["tier"], "no-js");
        assert_eq!(out["count"], 2);
        assert_eq!(out["scripts"][0]["src"], "https://x.test/a.js");
        assert_eq!(out["scripts"][0]["execution"], Value::Null);
        assert_eq!(out["scripts"][1]["type"], "data");
        // A retained inventory (as a trace render would capture) is merged exactly.
        s.rendered_script_inventory = Some(json!({
            "scripts": [{"url": "https://x.test/a.js", "loaded": true, "errored": false,
                         "executed": Value::Null, "sourceHash": "h", "sourceBytes": 3}]
        }));
        let merged = call(&mut s, "list_scripts", json!({})).await;
        assert_eq!(merged["tier"], "render");
        assert_eq!(merged["scripts"][0]["execution"]["evidence"], "exact");
        assert_eq!(merged["scripts"][0]["execution"]["loaded"], true);
        assert_eq!(
            merged["scripts"][1]["execution"]["evidence"],
            "not-observed"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn render_preserves_authentic_navigation_response_metadata() {
        let mut session = Session::default();
        session.load_response("https://policy.test/not-found", r#"<head></head><body><script>
        document.body.setAttribute('data-referrer',document.referrer);
        document.addEventListener('securitypolicyviolation',event=>document.body.setAttribute('data-report',event.statusCode+' '+event.referrer));
        const style=document.createElement('style');style.textContent='.denied{}';document.head.append(style);
        </script></body>"#,vec![("Content-Security-Policy".into(),"style-src 'none'".into())],turbo_surf_render::DocumentResponseMetadata {status:404,referrer:"https://source.test/start?authored".into()});
        session.render_current().await.unwrap();
        let tree = session.tree().unwrap();
        let body = tree.query_selector("body").unwrap();
        assert_eq!(
            tree.get_attribute(body, "data-referrer"),
            Some("https://source.test/start?authored")
        );
        assert_eq!(
            tree.get_attribute(body, "data-report"),
            Some("404 https://source.test/start?authored")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn render_preserves_response_policy_and_session_storage_across_navigation() {
        let mut session = Session::default();
        let headers = vec![(
            "Content-Security-Policy".into(),
            "script-src 'nonce-good'".into(),
        )];
        session.load_response("https://policy.test/first", "<body><script>document.body.setAttribute('data-denied','ran')</script><script nonce=good>localStorage.setItem('navigation','retained');document.body.setAttribute('data-allowed','ran')</script></body>", headers.clone(), turbo_surf_render::DocumentResponseMetadata::default());
        session.render_current().await.unwrap();
        let first = serialize_doc(session.tree().unwrap());
        assert!(first.contains("data-allowed=\"ran\""), "{first}");
        assert!(!first.contains("data-denied=\"ran\""), "{first}");
        session.load_response("https://policy.test/second", "<body><script nonce=good>document.body.setAttribute('data-storage',localStorage.getItem('navigation'))</script></body>", headers, turbo_surf_render::DocumentResponseMetadata::default());
        session.render_current().await.unwrap();
        let second = serialize_doc(session.tree().unwrap());
        assert!(second.contains("data-storage=\"retained\""), "{second}");
        session.load("https://policy.test/third", "<body><script>document.body.setAttribute('data-no-stale-policy','ran')</script></body>");
        session.render_current().await.unwrap();
        let third = serialize_doc(session.tree().unwrap());
        assert!(third.contains("data-no-stale-policy=\"ran\""), "{third}");
    }

    // The generic human_interact tool plays a step sequence on the current page to completion
    // (the driver sets data-hi-done once __hi.sequence resolves), and rehydrates the session.
    #[tokio::test]
    async fn human_interact_plays_a_step_sequence() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<body><input id='q' type='text'><button id='btn'>Search</button></body>",
        );
        let args = json!({
            "steps": [
                { "move": { "selector": "#q" } }, { "click": "#q" }, { "focus": "#q" },
                { "type": "weather" }, { "move": { "selector": "#btn" } }, { "click": "#btn" }
            ],
            "startDelay": 10, "startJitter": 10
        });
        let res = call_tool(&mut s, "human_interact", &args).await.unwrap();
        assert_eq!(res["completed"], true, "sequence ran to completion: {res}");
        assert_eq!(res["steps"], 6);
        let dom = serialize_doc(s.tree().unwrap());
        assert!(
            dom.contains("data-hi-done"),
            "done flag written to the page: {dom}"
        );
    }

    // The google-serp routine is a saved step-list; {query} is substituted from params.
    #[test]
    fn google_serp_routine_substitutes_query() {
        let args = json!({ "routine": "google-serp", "params": { "query": "rust lang" } });
        let (steps, opts) = super::resolve_interaction_steps(&args).unwrap();
        let arr = steps.as_array().unwrap();
        assert!(
            arr.iter()
                .any(|s| s.get("type").and_then(|t| t.as_str()) == Some("rust lang")),
            "query substituted into the type step: {steps}"
        );
        assert!(
            arr.iter().any(|s| s
                .get("click")
                .and_then(|c| c.as_str())
                .map(|c| c.contains("name=q"))
                .unwrap_or(false)),
            "clicks the search box: {steps}"
        );
        assert!(
            opts.get("startDelay").is_some(),
            "routine carries startDelay: {opts}"
        );
        assert_eq!(opts["timeout_ms"], 30_000);
        assert_eq!(
            super::human_input::timeout_ms(&args, &opts).unwrap(),
            30_000
        );
        let override_args =
            json!({"routine":"google-serp","params":{"query":"rust"},"timeout_ms":40});
        let (_, override_opts) = super::resolve_interaction_steps(&override_args).unwrap();
        assert_eq!(override_opts["timeout_ms"], 30_000);
        assert_eq!(
            super::human_input::timeout_ms(&override_args, &override_opts).unwrap(),
            40
        );
    }

    // Edge cases in interaction step resolution: unknown routine, missing steps, and a non-array
    // `steps` all error clearly rather than panicking or silently running nothing.
    #[test]
    fn resolve_interaction_steps_rejects_bad_input() {
        assert!(
            super::resolve_interaction_steps(&json!({ "routine": "no-such-routine" })).is_err(),
            "unknown routine → Err"
        );
        assert!(
            super::resolve_interaction_steps(&json!({})).is_err(),
            "neither steps nor routine → Err"
        );
        assert!(
            super::resolve_interaction_steps(&json!({ "steps": "not-an-array" })).is_err(),
            "non-array steps → Err"
        );
        // Inline steps pass through.
        let (steps, _opts) =
            super::resolve_interaction_steps(&json!({ "steps": [{ "click": true }] })).unwrap();
        assert_eq!(steps.as_array().map(|a| a.len()), Some(1));
        // A routine placeholder with no matching param must error, not type a literal "{query}".
        let miss = super::resolve_interaction_steps(&json!({ "routine": "google-serp" }));
        assert!(
            miss.is_err(),
            "omitted routine param → Err, not a literal {{query}}"
        );
        assert!(
            miss.unwrap_err().contains("{query}"),
            "error names the unresolved placeholder"
        );
    }

    #[tokio::test]
    async fn human_completion_awaits_real_async_form_and_propagates_rejection() {
        let port = spawn_form_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut session = Session::new();
        session.goto(&base).await.unwrap();
        let html = serialize_doc(session.tree().unwrap());
        let program = "document.body.setAttribute('data-hi-done','forged');new Promise(resolve=>setTimeout(()=>{document.querySelector('input[name=q]').value='deferred';document.querySelector('form').requestSubmit();resolve();},30))";
        let rendered = session
            .render_script_with_completion(&html, &base, program, true)
            .await
            .unwrap();
        assert_eq!(session.last_render_navigation_count, 1);
        assert!(session.url.contains("q=deferred"));
        assert!(rendered.contains("Results for deferred"));
        let source = session.url.clone();
        let failure = session.render_script_with_completion(&rendered, &source,
            "new Promise((_,reject)=>setTimeout(()=>reject(new Error('human completion failed')),10))", true).await.unwrap_err();
        assert!(failure.contains("human completion failed"), "{failure}");
    }

    #[tokio::test]
    async fn coverage_indeterminate_probe_survives_an_authored_selector_error() {
        let mut page = turbo_surf_render::PageSession::open(
            "<input id=control type=checkbox>",
            "https://example.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        page.eval("document.querySelector('#control').indeterminate=true;void 0")
            .await
            .unwrap();
        assert_eq!(
            Session::snapshot_indeterminate_inputs(&mut page).await,
            vec![0]
        );
        page.eval(
            "document.querySelectorAll=()=>{throw new Error('authored selector failure')};void 0",
        )
        .await
        .unwrap();
        assert!(Session::snapshot_indeterminate_inputs(&mut page)
            .await
            .is_empty());
        page.eval("delete document.querySelectorAll;void 0")
            .await
            .unwrap();
        assert_eq!(
            Session::snapshot_indeterminate_inputs(&mut page).await,
            vec![0]
        );
        page.close();
    }

    #[tokio::test]
    async fn coverage_human_interaction_ignores_a_forged_navigation_hint() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/source", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let wire = requests.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let wire = wire.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                        let mut bytes = [0; 1024];
                        let count = socket.read(&mut bytes).await.unwrap();
                        if count == 0 {
                            return;
                        }
                        request.extend_from_slice(&bytes[..count]);
                    }
                    wire.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&request).into_owned());
                    let body = "<body id=forged>not an admitted navigation</body>";
                    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        let mut session = Session::new();
        session.load(
            &base,
            r#"<body id=source><script>
            const nativeSet = Element.prototype.setAttribute;
            document.body.setAttribute = function(name, value) {
                return nativeSet.call(this, name, name === 'data-hi-location'
                    ? new URL('/forged', location.href).href : value);
            };
            document.cookie='script=kept; Path=/';
        </script></body>"#,
        );
        session.jar.add("seed", "kept", "127.0.0.1", "/", None);
        let result = session
            .human_interact(&json!({
                "steps": [{"wait": 0}], "startDelay": 0, "startJitter": 0
            }))
            .await
            .unwrap();
        assert_eq!(
            result["navigated"], false,
            "a mutable DOM hint is not navigation admission: {result}"
        );
        assert_eq!(session.last_render_navigation_count, 0);
        assert_eq!(session.url, base);
        assert!(session.requests.is_empty());
        assert!(session.back.is_empty());
        assert_eq!(session.dom_history.len(), 1);
        assert!(session.tree().unwrap().query_selector("#source").is_some());
        let cookies = session.jar.cookie_header(&base, 0.0);
        assert!(
            cookies.contains("seed=kept") && cookies.contains("script=kept"),
            "{cookies}"
        );
        assert!(
            requests.lock().unwrap().is_empty(),
            "unadmitted destination was fetched"
        );
        server.abort();
    }

    // human_interact FOLLOWS the navigation a form-submit interaction triggers: filling the
    // search box + clicking submit loads the native form response and retains its actual
    // navigation URL (jar/cookies carried), so the result page is what ends up loaded —
    // the typed query rides along on the URL. This is the fill-then-submit → SERP loop.
    #[tokio::test]
    async fn human_interact_follows_form_navigation() {
        let port = spawn_form_nav_server().await;
        let mut s = Session::new();
        s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        let res = call_tool(
            &mut s,
            "human_interact",
            &json!({
                "steps": [
                    { "move": { "selector": "input[name=q]" } },
                    { "click": "input[name=q]" },
                    { "focus": "input[name=q]" },
                    { "type": "weather" },
                    { "move": { "selector": "button[type=submit]" } },
                    { "click": "button[type=submit]" }
                ],
                "startDelay": 10, "startJitter": 10
            }),
        )
        .await
        .unwrap();
        assert_eq!(res["navigated"], true, "followed the form submit: {res}");
        let to = res["navigated_to"].as_str().unwrap_or("");
        assert!(to.contains("/results"), "landed on the results path: {res}");
        assert!(
            to.contains("q=weather"),
            "typed query rode along on the GET: {res}"
        );
        let dom = serialize_doc(s.tree().unwrap());
        assert!(
            dom.contains("Results for weather"),
            "loaded the results page for the typed query: {dom}"
        );
    }

    #[tokio::test]
    async fn render_follows_root_location_before_collecting_its_document() {
        let port = spawn_form_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut session = Session::new();
        session.goto(&base).await.unwrap();
        let source = serialize_doc(session.tree().unwrap());
        let html = session
            .render_script(&source, &base, "location.replace('/results?q=queued');")
            .await
            .unwrap();
        assert!(html.contains("Results for queued"), "{html}");
        assert!(
            session.url.ends_with("/results?q=queued"),
            "{}",
            session.url
        );
        assert_eq!(session.last_render_navigation_count, 1);
    }

    #[tokio::test]
    async fn root_navigation_surfaces_its_actual_http_failure() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rejected = format!("http://{}/rejected", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            assert!(socket.read(&mut bytes).await.unwrap() > 0);
        });
        let port = spawn_form_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut session = Session::new();
        session.goto(&base).await.unwrap();
        let source = serialize_doc(session.tree().unwrap());
        let result = session
            .render_script(
                &source,
                &base,
                &format!(
                    "location.replace({});",
                    serde_json::to_string(&rejected).unwrap()
                ),
            )
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap();
        assert!(result
            .unwrap_err()
            .contains("Native target navigation failed"));
    }

    async fn start_actual_peer_request(
        page: &mut turbo_surf_render::PageSession,
        seen: &mut tokio::sync::oneshot::Receiver<()>,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    requested = &mut *seen => { requested.unwrap(); break; }
                    step = page.poll_owned_work() => { step.unwrap(); }
                }
            }
        })
        .await
        .expect("peer fixture must start actual native HTTP before root work");
    }

    async fn root_finishes_with_actual_peer_work(reject: bool) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_url = format!("http://{}/peer", listener.local_addr().unwrap());
        let (requested, mut seen) = tokio::sync::oneshot::channel();
        let (release, failure) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            assert!(socket.read(&mut bytes).await.unwrap() > 0);
            let _ = requested.send(());
            if reject {
                let _ = failure.await;
                return;
            }
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\na")
                .await;
            std::future::pending::<()>().await;
        });
        let port = spawn_form_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut page = turbo_surf_render::PageSession::open("<body>root", &base, "", "", 60_000)
            .await
            .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        page.eval_expression(&format!(
            "window.open({},'peer');void 0",
            serde_json::to_string(&peer_url).unwrap()
        ))
        .await
        .unwrap();
        let peer = page
            .auxiliary_event_log()
            .pages()
            .into_iter()
            .find(|info| info.source_page.as_deref() == Some(&root.to_string()))
            .unwrap()
            .target;
        start_actual_peer_request(&mut page, &mut seen).await;
        assert_eq!(
            page.network_event_log().target_network_state(&peer)["pendingNavigation"],
            true
        );
        page.eval_expression("location.replace('/results?q=root');void 0")
            .await
            .unwrap();
        if reject {
            let _ = release.send(());
            tokio::time::timeout(std::time::Duration::from_secs(1), &mut server)
                .await
                .expect("rejected peer must close before root progress")
                .unwrap();
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = super::root_navigation::finish(&mut page, deadline).await;
        let html = page.serialize_target(root).unwrap();
        let peer_pending =
            page.network_event_log().target_network_state(&peer)["pendingNavigation"].clone();
        server.abort();
        result.unwrap();
        assert!(html.contains("Results for root"), "{html}");
        assert!(page.navigation_snapshot().1.ends_with("/results?q=root"));
        if !reject {
            assert_eq!(peer_pending, true);
        }
    }

    #[tokio::test]
    async fn root_navigation_does_not_wait_for_actual_held_peer_body() {
        root_finishes_with_actual_peer_work(false).await;
    }

    #[tokio::test]
    async fn root_navigation_does_not_inherit_actual_peer_request_failure() {
        root_finishes_with_actual_peer_work(true).await;
    }

    #[tokio::test]
    async fn root_navigation_finishes_its_form_without_admitting_a_peer_form() {
        let (base, requests, server) = spawn_post_lifecycle_server().await;
        let mut page = turbo_surf_render::PageSession::open(
            "<body><form method=post><input name=q value=root></form>",
            &base,
            "",
            "",
            60_000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        page.eval_expression("window.open('about:blank','peer');void 0")
            .await
            .unwrap();
        let peer = page
            .auxiliary_event_log()
            .pages()
            .into_iter()
            .find(|info| info.source_page.as_deref() == Some(&root.to_string()))
            .unwrap()
            .target;
        let peer_id = peer.parse::<u64>().unwrap();
        page.eval_target_expression(peer_id, &format!(
            "document.body.innerHTML='<form method=post action=\"{}\"><input name=q value=peer></form>';document.querySelector('form').submit();void 0", base), false, false).await.unwrap();
        page.eval_target_expression(
            root,
            "document.querySelector('form').submit();void 0",
            false,
            false,
        )
        .await
        .unwrap();
        let log = page.network_event_log();
        assert_eq!(
            log.target_network_state(&root.to_string())["pendingNavigation"],
            true
        );
        assert_eq!(log.target_network_state(&peer)["pendingNavigation"], true);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = super::root_navigation::finish(&mut page, deadline).await;
        let html = page.serialize_target(root).unwrap();
        let pending = log.target_network_state(&peer)["pendingNavigation"].clone();
        server.abort();
        result.unwrap();
        assert!(html.contains("id=\"posted\""), "{html}");
        assert_eq!(
            *requests.lock().unwrap(),
            vec![("POST".to_owned(), "q=root".to_owned())]
        );
        assert_eq!(pending, true);
    }

    #[tokio::test]
    async fn root_navigation_keeps_a_peer_history_task_queued_until_its_own_turn() {
        let port = spawn_form_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut page = turbo_surf_render::PageSession::open("<body>root", &base, "", "", 60_000)
            .await
            .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        page.eval_expression("window.open('about:blank','peer');void 0")
            .await
            .unwrap();
        let peer = page
            .auxiliary_event_log()
            .pages()
            .into_iter()
            .find(|info| info.source_page.as_deref() == Some(&root.to_string()))
            .unwrap()
            .target;
        let peer = peer.parse::<u64>().unwrap();
        page.navigate_target(peer, &format!("{base}peer"), "push")
            .await
            .unwrap();
        page.eval_target_expression(peer,
            "history.pushState(null,'','/peer-a');history.pushState(null,'','/peer-b');history.back();void 0",
            false, false).await.unwrap();
        let peer_url = |page: &mut turbo_surf_render::PageSession| {
            serde_json::from_str::<String>(
                &page
                    .read_target_engine(peer, "return location.href")
                    .unwrap(),
            )
            .unwrap()
        };
        assert!(peer_url(&mut page).ends_with("/peer-b"));
        page.eval_target_expression(
            root,
            "location.replace('/results?q=root');void 0",
            false,
            false,
        )
        .await
        .unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        super::root_navigation::finish(&mut page, deadline)
            .await
            .unwrap();
        assert!(page
            .serialize_target(root)
            .unwrap()
            .contains("Results for root"));
        assert!(peer_url(&mut page).ends_with("/peer-b"));
        let progressed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !peer_url(&mut page).ends_with("/peer-a") {
                if let Ok(result) = tokio::time::timeout(
                    std::time::Duration::from_millis(25),
                    page.poll_owned_work(),
                )
                .await
                {
                    result.unwrap();
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            progressed.is_ok(),
            "the peer history task must remain executable in a later generic turn; actual {}",
            peer_url(&mut page)
        );
    }

    type PostRequests = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

    async fn spawn_post_lifecycle_server() -> (String, PostRequests, tokio::task::JoinHandle<()>) {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let wire = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let wire = wire.clone();
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (header_end, length) = loop {
                        let count = socket.read(&mut chunk).await.unwrap();
                        assert_ne!(count, 0, "request headers must finish");
                        bytes.extend_from_slice(&chunk[..count]);
                        if let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&bytes[..end]);
                            let length = headers
                                .lines()
                                .filter_map(|line| line.split_once(':'))
                                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                                .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
                            break (end + 4, length);
                        }
                    };
                    while bytes.len() < header_end + length {
                        let count = socket.read(&mut chunk).await.unwrap();
                        assert_ne!(count, 0, "request body must finish");
                        bytes.extend_from_slice(&chunk[..count]);
                    }
                    let headers = String::from_utf8_lossy(&bytes[..header_end]);
                    let method = headers.split_whitespace().next().unwrap().to_string();
                    let body = String::from_utf8_lossy(&bytes[header_end..header_end + length])
                        .into_owned();
                    if headers.split_whitespace().nth(1) != Some("/favicon.ico") {
                        wire.lock().unwrap().push((method.clone(), body));
                    }
                    let (status, extra, html) = if method == "POST" {
                        ("201 Created", "Content-Security-Policy: script-src 'none'\r\nReferrer-Policy: no-referrer\r\nSet-Cookie: receipt=post; Path=/; HttpOnly\r\n", "<html><body id=posted>Posted<script>document.body.setAttribute('data-executed','yes')</script></body></html>")
                    } else {
                        ("200 OK", "", "<html><body><form action=/ method=post><input name=q><button type=submit>Go</button></form></body></html>")
                    };
                    let response = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        (base, requests, server)
    }

    #[tokio::test]
    async fn human_interact_keeps_same_url_post_response_without_replaying_navigation() {
        let (base, requests, server) = spawn_post_lifecycle_server().await;
        let mut session = Session::new();
        session.goto(&base).await.unwrap();
        session.forward.push("http://unused.test/".into());
        let result = call_tool(&mut session, "human_interact", &json!({
            "steps":[{"focus":"input[name=q]"},{"type":"weather"},{"click":"button[type=submit]"}],
            "startDelay":0,"startJitter":0
        })).await.unwrap();
        assert_eq!(result["navigated"], true, "{result}");
        assert_eq!(result["navigated_to"], base);
        assert_eq!(session.url, base);
        assert_eq!(session.response_metadata.status, 201);
        assert_eq!(session.response_metadata.referrer, base);
        assert!(session.response_headers.iter().any(|(name, value)| name
            .eq_ignore_ascii_case("content-security-policy")
            && value == "script-src 'none'"));
        assert!(session
            .jar
            .cookie_header(&base, 0.0)
            .contains("receipt=post"));
        assert_eq!(session.back, vec![base.clone()]);
        assert_eq!(session.forward, Vec::<String>::new());
        let posted = session.tree().unwrap().query_selector("#posted").unwrap();
        assert_eq!(
            session
                .tree()
                .unwrap()
                .get_attribute(posted, "data-executed"),
            None
        );
        session.render_current().await.unwrap();
        let posted = session.tree().unwrap().query_selector("#posted").unwrap();
        assert_eq!(
            session
                .tree()
                .unwrap()
                .get_attribute(posted, "data-executed"),
            None,
            "destination CSP must survive another render"
        );
        assert_eq!(
            *requests.lock().unwrap(),
            vec![
                ("GET".into(), String::new()),
                ("POST".into(), "q=weather".into())
            ],
            "native POST must never be replayed as a GET or submitted twice"
        );
        assert_eq!(session.requests, vec![base.clone(), base.clone()]);
        session.load(&base, "<body><form method=post action=/><input name=q value=auto></form><script>document.querySelector('form').requestSubmit()</script>");
        assert_eq!(
            session.last_render_navigation_count, 0,
            "ordinary loads clear the previous render outcome"
        );
        session.render_current().await.unwrap();
        assert_eq!(session.last_render_navigation_count, 1);
        assert_eq!(
            session.back,
            vec![base.clone(), base.clone()],
            "two distinct same-URL POST commits add exactly two history entries"
        );
        assert_eq!(session.requests, vec![base.clone(), base.clone(), base]);
        assert_eq!(
            *requests.lock().unwrap(),
            vec![
                ("GET".into(), String::new()),
                ("POST".into(), "q=weather".into()),
                ("POST".into(), "q=auto".into())
            ]
        );
        server.abort();
    }

    #[tokio::test]
    async fn render_program_error_preserves_an_already_committed_form_response() {
        let (base, requests, server) = spawn_post_lifecycle_server().await;
        let mut session = Session::new();
        session.load(
            &base,
            "<body><form action=/ method=post><input name=q value=throw></form></body>",
        );
        let html = serialize_doc(session.tree().unwrap());
        let error = session
            .render_script(
                &html,
                &base,
                "document.querySelector('form').submit();throw Error('after-submit')",
            )
            .await
            .unwrap_err();
        assert!(
            error.contains("after-submit"),
            "preserve the original guest exception: {error}"
        );
        assert_eq!(session.last_render_navigation_count, 1);
        assert_eq!(session.url, base);
        assert_eq!(session.response_metadata.status, 201);
        assert_eq!(session.response_metadata.referrer, base);
        assert!(session.response_headers.iter().any(|(name, value)| name
            .eq_ignore_ascii_case("content-security-policy")
            && value == "script-src 'none'"));
        assert!(session
            .jar
            .cookie_header(&base, 0.0)
            .contains("receipt=post"));
        assert!(session.tree().unwrap().query_selector("#posted").is_some());
        assert_eq!(session.back, vec![base.clone()]);
        assert_eq!(session.requests, vec![base]);
        assert_eq!(session.dom_history.len(), 1);
        session.render_current().await.unwrap();
        let posted = session.tree().unwrap().query_selector("#posted").unwrap();
        assert_eq!(
            session
                .tree()
                .unwrap()
                .get_attribute(posted, "data-executed"),
            None
        );
        assert_eq!(
            *requests.lock().unwrap(),
            vec![("POST".into(), "q=throw".into())],
            "the failed program must not restore or resubmit its retired source form"
        );
        server.abort();
    }

    #[tokio::test]
    async fn human_interact_does_not_bypass_form_submission_admission() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let wire = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let wire = wire.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !request.windows(4).any(|value| value == b"\r\n\r\n") {
                        let count = socket.read(&mut chunk).await.unwrap();
                        assert_ne!(count, 0);
                        request.extend_from_slice(&chunk[..count]);
                    }
                    let request = String::from_utf8_lossy(&request);
                    let line = request.lines().next().unwrap();
                    let path = line.split_whitespace().nth(1).unwrap();
                    let method = line.split_whitespace().next().unwrap();
                    if path != "/favicon.ico" {
                        wire.lock().unwrap().push(format!("{method} {path}"));
                    }
                    let (extra, attributes, control) = match path {
                        "/canceled" => (
                            "",
                            "onsubmit=\"event.preventDefault()\"",
                            "<input name=q value=weather>",
                        ),
                        "/invalid" => ("", "", "<input name=q required>"),
                        "/javascript" => (
                            "",
                            "onsubmit=\"event.preventDefault();location.href='/client-target'\"",
                            "<input name=q value=weather>",
                        ),
                        "/policy" => (
                            "Content-Security-Policy: form-action 'none'\r\n",
                            "",
                            "<input name=q value=weather>",
                        ),
                        _ => ("", "", "<input name=q value=unexpected>"),
                    };
                    let html = format!("<title>{path}</title><body><form action=/action method=post {attributes}>{control}<button type=submit>Go</button></form></body>");
                    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        for path in ["/canceled", "/invalid", "/policy"] {
            let base = format!("{origin}{path}");
            let mut session = Session::new();
            session.goto(&base).await.unwrap();
            let result = call_tool(
                &mut session,
                "human_interact",
                &json!({
                    "steps":[{"click":"button[type=submit]"}],"startDelay":0,"startJitter":0
                }),
            )
            .await
            .unwrap();
            assert_eq!(result["navigated"], false, "{path}: {result}");
            assert_eq!(session.last_render_navigation_count, 0, "{path}");
            assert_eq!(session.url, base);
            assert_eq!(session.requests, vec![base]);
            assert_eq!(session.back, Vec::<String>::new());
        }
        assert_eq!(
            *requests.lock().unwrap(),
            vec!["GET /canceled", "GET /invalid", "GET /policy"],
            "canceled, invalid and policy-blocked submissions must issue no action request"
        );
        let mut session = Session::new();
        let source = format!("{origin}/javascript");
        session.goto(&source).await.unwrap();
        let result = call_tool(
            &mut session,
            "human_interact",
            &json!({
                "steps":[{"click":"button[type=submit]"}],"startDelay":0,"startJitter":0
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            result["navigated"], true,
            "explicit JavaScript location navigation remains supported: {result}"
        );
        assert_eq!(session.url, format!("{origin}/client-target"));
        assert_eq!(
            session.last_render_navigation_count, 1,
            "the explicit Location must commit once natively without submitting the canceled form"
        );
        assert_eq!(
            session.requests,
            vec![source.clone(), format!("{origin}/client-target")],
            "the installed native Location response is recorded exactly once"
        );
        assert_eq!(session.back, vec![source]);
        assert_eq!(session.response_metadata.status, 200);
        assert_eq!(title_of(session.tree.as_ref().unwrap()), "/client-target");
        assert_eq!(
            *requests.lock().unwrap(),
            vec![
                "GET /canceled",
                "GET /invalid",
                "GET /policy",
                "GET /javascript",
                "GET /client-target"
            ]
        );
        server.abort();
    }

    // The synthesizer fires the FULL, realistic key-event sequence: per typed char
    // keydown→keypress→beforeinput→input→keyup, and a `press` step for a named key (Enter) with
    // the real identifiers (key/code/keyCode). BotGuard-class collectors read keyCode/code, so a
    // {key}-only event is a tell. Uses a form-less input so no navigation is triggered.
    #[tokio::test]
    async fn human_interact_fires_full_key_sequence() {
        let mut s = Session::new();
        // Listeners accumulate a compact log into a body attribute so it survives serialization.
        s.load(
            "https://x.test/",
            "<body><input id='q'>\
             <script>\
             var push=function(v){document.body.setAttribute('data-k',(document.body.getAttribute('data-k')||'')+'|'+v);};\
             document.addEventListener('keydown',function(e){push('d:'+e.key+':'+e.keyCode+':'+e.code);});\
             document.addEventListener('keypress',function(e){push('p:'+e.key);});\
             document.addEventListener('beforeinput',function(e){push('bi:'+e.data);});\
             document.addEventListener('input',function(e){push('i:'+e.data);});\
             document.addEventListener('keyup',function(e){push('u:'+e.key);});\
             </script></body>",
        );
        let res = call_tool(
            &mut s,
            "human_interact",
            &json!({
                "steps": [
                    { "click": "#q" }, { "focus": "#q" },
                    { "type": "hi" }, { "press": "Enter" }
                ],
                "startDelay": 10, "startJitter": 10
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            res["navigated"], false,
            "form-less input triggers no navigation: {res}"
        );
        let dom = serialize_doc(s.tree().unwrap());
        let log = dom
            .split("data-k=\"")
            .nth(1)
            .unwrap_or("")
            .split('"')
            .next()
            .unwrap_or("");
        // Per-char full sequence for the first typed char 'h'.
        for frag in ["d:h:72:KeyH", "p:h", "bi:h", "i:h", "u:h"] {
            assert!(log.contains(frag), "expected key frag {frag:?} in: {log}");
        }
        // Enter press with the real named-key identifiers.
        assert!(
            log.contains("d:Enter:13:Enter"),
            "Enter keydown (keyCode 13, code Enter): {log}"
        );
        assert!(log.contains("u:Enter"), "Enter keyup: {log}");
    }

    // human_interact with an unknown routine surfaces the error through the tool dispatch.
    #[tokio::test]
    async fn human_interact_unknown_routine_errors() {
        let mut s = Session::new();
        s.load("https://x.test/", "<body></body>");
        let res = call_tool(&mut s, "human_interact", &json!({ "routine": "nope" })).await;
        assert!(
            res.is_err(),
            "unknown routine must error through the tool: {res:?}"
        );
    }

    // Canvas fingerprint fidelity: with the raster hook installed (Session::new), the render
    // isolate's toDataURL must return a REAL, sizeable PNG (the vendored stub was ~94 bytes —
    // an impossible size for rendered content, a canvas-fingerprint tell).
    #[tokio::test]
    async fn canvas_todataurl_is_a_real_png() {
        let _s = Session::new(); // installs set_raster_fn (+ set_measure_fn)
        let draw = "var c=document.createElement('canvas');c.width=200;c.height=60;\
            var x=c.getContext('2d');x.fillStyle='#f60';x.fillRect(0,0,120,30);\
            x.fillStyle='#069';x.font='14px Arial';x.fillText('turbo-surf',5,20);\
            document.body.setAttribute('data-u', c.toDataURL())";
        // render_html returns the serialized DOM (run_with_dom returns the trailing value).
        let out = turbo_surf_render::render_html("<body></body>", draw).unwrap();
        let i = out.find("data-u=\"").expect("data-u present") + 8;
        let j = out[i..].find('"').unwrap() + i;
        let url = &out[i..j];
        assert!(
            url.starts_with("data:image/png;base64,"),
            "expected a PNG data URL: {}",
            &url[..url.len().min(40)]
        );
        let b64 = &url["data:image/png;base64,".len()..];
        assert!(
            b64.len() > 1000,
            "a real rasterized PNG should be sizeable (was the ~94-byte stub); got {} base64 chars",
            b64.len()
        );
    }

    // getImageData must read back the ACTUAL rendered pixels (via the raw-RGBA rasterizer), not
    // the vendored synthetic bytes — `fillRect(red); getImageData` returning non-red is a
    // broken/fake-canvas tell. Raw pixels (no PNG encoder) match a real browser for solids/shapes.
    #[tokio::test]
    async fn canvas_getimagedata_reads_rendered_pixels() {
        let _s = Session::new(); // installs set_raster_rgba_fn
        let draw = "var c=document.createElement('canvas');c.width=16;c.height=16;\
            var x=c.getContext('2d');x.fillStyle='#ff0000';x.fillRect(0,0,16,16);\
            var d=x.getImageData(8,8,1,1).data;\
            document.body.setAttribute('data-px', d[0]+','+d[1]+','+d[2]+','+d[3]);";
        let out = turbo_surf_render::render_html("<body></body>", draw).unwrap();
        assert!(
            out.contains(r#"data-px="255,0,0,255""#),
            "getImageData must return the filled red pixel (raw), not synthetic bytes: {out}"
        );
    }

    // Canvas 2D surface fidelity: the context class-tags as CanvasRenderingContext2D (was
    // "[object DOMImplementation]"), exposes getContextAttributes, and measureText measures the
    // real system face (the binding's TextMetrics over the registered fonts, turbo-surf#133).
    #[tokio::test]
    async fn canvas2d_surface_matches_browser() {
        let _s = Session::new(); // installs set_measure_fn
        let draw = "var x=document.createElement('canvas').getContext('2d');\
            x.font='16px Arial';\
            var w=x.measureText('Hello World').width;\
            var a=x.getContextAttributes();\
            document.body.setAttribute('data-c', JSON.stringify({\
              tag: Object.prototype.toString.call(x),\
              w: w, alpha: a.alpha, cs: a.colorSpace, wrf: a.willReadFrequently\
            }));";
        let out = turbo_surf_render::render_html("<body></body>", draw).unwrap();
        let s = out
            .split("data-c=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let v: Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
        assert_eq!(
            v["tag"], "[object CanvasRenderingContext2D]",
            "ctx class tag: {v}"
        );
        assert_eq!(v["alpha"], true, "getContextAttributes.alpha: {v}");
        assert_eq!(v["cs"], "srgb", "getContextAttributes.colorSpace: {v}");
        assert_eq!(
            v["wrf"], false,
            "getContextAttributes.willReadFrequently: {v}"
        );
        // Real system-font width (not the ~66 synthetic approximation). The exact value is
        // font-substitution dependent — ~82 for macOS Arial, ~87.5 where Arial maps to Liberation
        // Sans / DejaVu (Linux CI) — so assert a real metric clearly above the synthetic stub rather
        // than pinning one platform's number.
        let w = v["w"].as_f64().unwrap();
        assert!(
            w > 75.0 && w < 100.0,
            "measureText width from the real measurer (real font, not the ~66 synthetic): {v}"
        );
    }

    // toDataURL with a non-PNG MIME (the webp/jpeg support probe) must NOT be answered with a
    // raster PNG relabelled — it delegates to the vendored path so the data-URL prefix matches
    // the requested type. Returning image/png for a toDataURL('image/webp') is a tell.
    #[tokio::test]
    async fn canvas_todataurl_honours_non_png_mime() {
        let _s = Session::new(); // raster hook installed
        let draw = "var c=document.createElement('canvas');c.width=40;c.height=20;\
            var x=c.getContext('2d');x.fillStyle='#111';x.fillRect(0,0,40,20);\
            document.body.setAttribute('data-png', c.toDataURL('image/png').slice(0,22));\
            document.body.setAttribute('data-webp', c.toDataURL('image/webp').slice(0,23));";
        let out = turbo_surf_render::render_html("<body></body>", draw).unwrap();
        assert!(
            out.contains(r#"data-png="data:image/png;base64,""#),
            "png request → png raster URL: {out}"
        );
        // The vendored fallback labels the URL with the requested MIME; it must not be png.
        assert!(
            !out.contains(r#"data-webp="data:image/png"#),
            "webp request must not be answered with a png data URL: {out}"
        );
    }

    // getContext returns the same context object per (canvas, kind); calling it twice must not
    // re-wrap our getParameter/readPixels overrides (the second wrap would double-record draws /
    // recurse). Adapter identity must remain intact after a repeat getContext.
    #[tokio::test]
    async fn getcontext_is_idempotent_on_repeat_calls() {
        let _s = Session::new();
        let script = "var c=document.createElement('canvas');\
            var a=c.getContext('webgl'); var b=c.getContext('webgl');\
            var same=(a===b);\
            var dbg=a.getExtension('WEBGL_debug_renderer_info');\
            var rend=a.getParameter(dbg.UNMASKED_RENDERER_WEBGL);\
            document.body.setAttribute('data-same', String(same));\
            document.body.setAttribute('data-rend', rend);";
        let out = turbo_surf_render::render_html("<body></body>", script).unwrap();
        assert!(
            out.contains(r#"data-same="true""#),
            "repeat getContext returns the same object: {out}"
        );
        // Default (no gpu-metal) builds present a Chrome-on-macOS ANGLE/Metal
        // UNMASKED_RENDERER so a WebGL fingerprinter does not read a literal
        // "turbo-surf" tell; gpu-metal builds report the real adapter.
        const FALLBACK_RENDERER: &str =
            "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)";
        #[cfg(feature = "gpu-metal")]
        let expected = raster::webgl_metadata()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v["renderer"].as_str().map(str::to_string))
            .unwrap_or_else(|| FALLBACK_RENDERER.into());
        #[cfg(not(feature = "gpu-metal"))]
        let expected = FALLBACK_RENDERER.to_string();
        assert!(
            out.contains(expected.as_str()),
            "adapter renderer intact after repeat getContext: {out}"
        );
    }

    // Real-GPU WebGL bridge end to end (only under `gpu-metal`): Session::new injects the
    // wgpu-backed executor, a page's WebGL fingerprint draw runs on the real Apple GPU, and
    // readPixels returns genuine, content-dependent pixels (a gradient here — non-zero + varied).
    #[cfg(feature = "gpu-metal")]
    #[tokio::test]
    async fn webgl_readpixels_real_gpu_renders_gradient() {
        let _s = Session::new(); // injects set_webgl_fn(raster::webgl_readback)
        let script = "\
            var c=document.createElement('canvas'); c.width=8; c.height=8;\
            var gl=c.getContext('webgl');\
            var vs=gl.createShader(0x8B31); gl.shaderSource(vs,'attribute vec2 p;varying vec2 v;void main(){v=p;gl_Position=vec4(p,0.0,1.0);}'); gl.compileShader(vs);\
            var fs=gl.createShader(0x8B30); gl.shaderSource(fs,'precision mediump float;varying vec2 v;void main(){gl_FragColor=vec4(v.x*0.5+0.5,v.y*0.5+0.5,0.5,1.0);}'); gl.compileShader(fs);\
            var pr=gl.createProgram(); gl.attachShader(pr,vs); gl.attachShader(pr,fs); gl.linkProgram(pr); gl.useProgram(pr);\
            var b=gl.createBuffer(); gl.bindBuffer(0x8892,b); gl.bufferData(0x8892,new Float32Array([-1,-1, 3,-1, -1,3]),0x88E4);\
            var loc=gl.getAttribLocation(pr,'p'); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc,2,0x1406,false,0,0);\
            gl.viewport(0,0,8,8); gl.clearColor(0,0,0,1); gl.clear(0x4000); gl.drawArrays(0x0004,0,3);\
            var px=new Uint8Array(8*8*4); gl.readPixels(0,0,8,8,0x1908,0x1401,px);\
            var allZero=true, varied=false; for(var i=0;i<px.length;i++){ if(px[i]!==0)allZero=false; if(px[i]!==px[i%4])varied=true; }\
            document.body.setAttribute('data-gl',(allZero?'zero':'nonzero')+'|'+(varied?'varied':'uniform'));";
        let out = turbo_surf_render::render_html("<body></body>", script).unwrap();
        assert!(
            out.contains(r#"data-gl="nonzero|varied""#),
            "real GPU must render a content-dependent gradient (not blank/uniform): {out}"
        );
    }

    // The `solve_recaptcha` MCP tool, end to end and offline: a localhost fixture stands
    // in for google (page + api.js main VM + bframe doc + bframe VM), the tool drives the
    // in-isolate flow and returns the client token. A v2 image-grid checkbox fixture is
    // refused with the documented error — the honest boundary surfaced through the tool.
    #[tokio::test]
    async fn solve_recaptcha_tool_mints_token_and_refuses_v2_image() {
        let ok_port = spawn_recaptcha_fixture(true).await;
        let mut s = Session::new();
        let res = call(
            &mut s,
            "solve_recaptcha",
            json!({ "url": format!("http://127.0.0.1:{ok_port}/") }),
        )
        .await;
        assert_eq!(
            res["token"], "bframe-token-SITEKEY-XYZ",
            "the tool must return the in-isolate client token: {res}"
        );

        // v2 image checkbox → error through the tool (call_tool returns Err).
        let v2_port = spawn_recaptcha_fixture(false).await;
        let err = call_tool(
            &mut s,
            "solve_recaptcha",
            &json!({ "url": format!("http://127.0.0.1:{v2_port}/") }),
        )
        .await;
        assert!(
            err.is_err(),
            "a v2 image-grid challenge must be refused, got {err:?}"
        );
    }

    // reCAPTCHA fixture server; `v3` true → a solvable score flow (page + api.js VM +
    // bframe), false → a plain v2 checkbox widget (the unsolvable image case).
    async fn spawn_recaptcha_fixture(v3: bool) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .split('?')
                    .next()
                    .unwrap_or("/")
                    .to_string();
                let (ctype, body): (&str, &str) = if !v3 {
                    (
                        "text/html",
                        r#"<!DOCTYPE html><html><head><script src="/recaptcha/api.js"></script></head>
                        <body><form><div class="g-recaptcha" data-sitekey="SITEKEY-CB"></div></form></body></html>"#,
                    )
                } else if path.contains("frame-vm.js") {
                    (
                        "application/javascript",
                        "addEventListener('message',function(e){var m=e.data||{};if(m.type==='challenge'){e.source.postMessage({type:'token',token:'bframe-token-'+m.c},'*');}});\
                         addEventListener('load',function(){parent.postMessage({type:'bframe-ready'},'*');});",
                    )
                } else if path.contains("api.js") {
                    (
                        "application/javascript",
                        "(function(){window.grecaptcha={ready:function(cb){cb();},render:function(){return 0;},\
                         execute:function(sk,o){return new Promise(function(res){var f=document.createElement('iframe');\
                         window.addEventListener('message',function(e){var m=e.data||{};\
                         if(m.type==='bframe-ready'&&e.source===f.contentWindow){f.contentWindow.postMessage({type:'challenge',c:sk},'*');}\
                         else if(m.type==='token'&&e.source===f.contentWindow){res(m.token);}});\
                         f.src=location.origin+'/recaptcha/api2/bframe?k='+sk;document.body.appendChild(f);});}};})();",
                    )
                } else if path.contains("bframe") {
                    (
                        "text/html",
                        r#"<!DOCTYPE html><html><head><script src="/recaptcha/api2/frame-vm.js"></script></head><body></body></html>"#,
                    )
                } else {
                    (
                        "text/html",
                        r#"<!DOCTYPE html><html><head><script src="/recaptcha/api.js?render=SITEKEY-XYZ"></script></head>
                        <body><div class="g-recaptcha" data-sitekey="SITEKEY-XYZ" data-size="invisible"></div></body></html>"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        port
    }

    // The browser-sidecar contract (env-independent core): a stub `node -e` command
    // stands in for the real chromium sidecar — it drains stdin and prints a JSON
    // {html} line. Verifies we drive the sidecar and read its html back. (The JS has
    // no spaces so it survives the command's whitespace split into program + args.)
    #[tokio::test]
    async fn browser_serp_reads_sidecar_html() {
        let html = browser_fetch_serp_cmd(
            "https://e/",
            "node -e process.stdin.resume();process.stdout.write(JSON.stringify({html:'<h3>ok</h3>'}))",
            None,
        )
        .await;
        assert_eq!(html.unwrap(), "<h3>ok</h3>");
    }

    #[tokio::test]
    async fn browser_serp_surfaces_captcha_block() {
        let err = browser_fetch_serp_cmd(
            "https://e/",
            "node -e process.stdin.resume();process.stdout.write(JSON.stringify({blocked:true,finalUrl:'https://g/sorry'}))",
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("captcha"), "block surfaced: {err}");
    }

    #[tokio::test]
    async fn browser_serp_forwards_headless_flag() {
        // Stub echoes back the `headless` it received on stdin. Command must be
        // whitespace-free per the split_whitespace contract (single `-e` token).
        let cmd = "node -e d='';process.stdin.on('data',c=>d+=c);process.stdin.on('end',()=>{h=JSON.parse(d).headless;process.stdout.write(JSON.stringify({html:'<h3>headless='+h+'</h3>'}))})";
        let on = browser_fetch_serp_cmd("https://e/", cmd, Some(true))
            .await
            .unwrap();
        assert!(on.contains("headless=true"), "headless not forwarded: {on}");
        // None omits the key (sidecar applies its own headed default).
        let off = browser_fetch_serp_cmd("https://e/", cmd, None)
            .await
            .unwrap();
        assert!(
            off.contains("headless=undefined"),
            "headless should be absent when None: {off}"
        );
    }

    // --- native-google ENID reuse (offline: localhost /search + a stub mint) -----

    #[test]
    fn enablejs_shell_detected_by_missing_rso_h3() {
        // The real SERP carries #rso + <h3>; the enablejs bootstrap has neither.
        assert!(is_enablejs_shell(
            "<html><body>Please enable JavaScript</body></html>"
        ));
        assert!(!is_enablejs_shell(
            "<html><body><div id=\"rso\"><h3>hit</h3></div></body></html>"
        ));
        assert!(!is_enablejs_shell("<h3>only a title</h3>"));
    }

    // A localhost stand-in for google `/search`: returns the real SERP only when the
    // request carries `__Secure-ENID=TRUSTED`, else a JS shell. This is a test
    // policy fixture, not evidence of Google's current gate. Returns the bound port.
    async fn spawn_enid_search_server() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 4096];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    let trusted = req.lines().any(|l| {
                        l.to_ascii_lowercase().starts_with("cookie:")
                            && l.contains("__Secure-ENID=TRUSTED")
                    });
                    let body = if trusted {
                        "<html><body><div id=\"rso\"><h3>Real Result</h3></div></body></html>"
                    } else {
                        "<html><body>enablejs: please enable javascript</body></html>"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        port
    }

    // Fixture for the human_interact navigation-follow: `/` serves a search form
    // (GET action=/results, field name=q); `/results?q=…` serves a results page that
    // echoes the query. Lets a test prove fill-a-form-then-submit actually LOADS the
    // target page (and that the typed value rides along on the GET).
    async fn spawn_form_nav_server() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 4096];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let path = line.split_whitespace().nth(1).unwrap_or("/");
                    let body = if path.starts_with("/results") {
                        let q = path
                            .split_once("q=")
                            .map(|(_, r)| r.split(['&', ' ']).next().unwrap_or(""))
                            .unwrap_or("");
                        format!("<html><body><div id=\"serp\"><h3>Results for {q}</h3></div></body></html>")
                    } else {
                        "<html><body><form action=\"/results\" method=\"get\">\
                         <input name=\"q\" type=\"text\">\
                         <button id=\"btn\" type=\"submit\">Go</button></form></body></html>"
                            .to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        port
    }

    // A whitespace-free path to a bash mint stub that (a) bumps a counter file so a
    // test can assert the mint count and (b) prints a cookie set with a TRUSTED ENID.
    // Returns `(mint_cmd, counter_path)`.
    fn write_mint_stub(tag: &str) -> (String, std::path::PathBuf) {
        use std::io::Write as _;
        let base = std::env::temp_dir();
        let counter = base.join(format!("enid-mint-count-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_file(&counter);
        let script = base.join(format!("enid-mint-{}-{}.sh", std::process::id(), tag));
        let src = format!(
            "cat >/dev/null\nprintf x >> '{}'\nprintf '{{\"cookies\":[{{\"name\":\"__Secure-ENID\",\"value\":\"TRUSTED\",\"domain\":\"127.0.0.1\",\"path\":\"/\"}}]}}'\n",
            counter.display()
        );
        let mut f = std::fs::File::create(&script).unwrap();
        f.write_all(src.as_bytes()).unwrap();
        (format!("bash {}", script.display()), counter)
    }

    fn mint_count(counter: &std::path::Path) -> usize {
        std::fs::read(counter).map(|b| b.len()).unwrap_or(0)
    }

    fn tmp_enid_cache(tag: &str) -> EnidCache {
        let p = std::env::temp_dir().join(format!(
            "enid-flow-cache-{}-{}.json",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_file(&p);
        EnidCache::new(p)
    }

    pub(super) async fn enid_server_for_trace() -> u16 {
        spawn_enid_search_server().await
    }

    pub(super) fn stale_mint_cmd() -> String {
        write_script(
            "trace-stale",
            "cat >/dev/null\nprintf '{\"cookies\":[{\"name\":\"__Secure-ENID\",\"value\":\"STALE\",\"domain\":\"127.0.0.1\",\"path\":\"/\"}]}'\n",
        )
    }

    fn write_script(tag: &str, body: &str) -> String {
        let script =
            std::env::temp_dir().join(format!("surf-stub-{}-{tag}.sh", std::process::id()));
        std::fs::write(&script, body).unwrap();
        format!("bash {}", script.display())
    }

    #[tokio::test]
    async fn enid_flow_errors_when_a_fresh_mint_still_gets_the_shell() {
        let port = spawn_enid_search_server().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let untrusted = write_script(
            "untrusted",
            "cat >/dev/null\nprintf '{\"cookies\":[{\"name\":\"__Secure-ENID\",\"value\":\"STALE\",\"domain\":\"127.0.0.1\",\"path\":\"/\"}]}'\n",
        );
        // A cache path whose directory does not exist: the write fails, the flow goes on.
        let cache = EnidCache::new("/dev/null/no-such-dir-surf/enid.json");
        let err = google_enid_flow(&url, &cache, &untrusted, None, false, &BTreeMap::new())
            .await
            .unwrap_err();
        assert!(
            err.starts_with(
                "google served the enablejs shell even after a fresh __Secure-ENID mint"
            ),
            "{err}"
        );
        let failing = write_script("failmint", "cat >/dev/null\nprintf 'no display'\nexit 4\n");
        let err = google_enid_flow(
            &url,
            &tmp_enid_cache("failmint"),
            &failing,
            None,
            false,
            &BTreeMap::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, "mint sidecar failed (exit status: 4): no display");
        assert!(cache.path_str().ends_with("no-such-dir-surf/enid.json"));
    }

    // Serializes the tests that set the sidecar env vars.
    static SIDECAR_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn browser_and_enid_strategies_read_their_sidecar_from_the_environment() {
        let _env = SIDECAR_ENV.lock().await;
        let port = spawn_enid_search_server().await;
        let mut s = Session::new();
        for (engine, mode) in [("viabrowser", "browser"), ("viaenid", "enid")] {
            call(
                &mut s,
                "web_search_load_strategy",
                json!({ "strategy": { "engine": engine, "mode": mode, "format": "structural",
                    "query_url": format!("http://127.0.0.1:{port}/search?q={{query}}") } }),
            )
            .await;
        }
        let search = |engine: &'static str| json!({ "query": "x", "engine": engine });
        std::env::remove_var("TURBO_SURF_BROWSER_FETCH_CMD");
        let err = call_tool(&mut s, "web_search", &search("viabrowser"))
            .await
            .unwrap_err();
        assert!(
            err.starts_with(
                "web_search browser mode needs the TURBO_SURF_BROWSER_FETCH_CMD env var"
            ),
            "{err}"
        );
        let err = call_tool(&mut s, "web_search", &search("viaenid"))
            .await
            .unwrap_err();
        assert!(
            err.starts_with("google web_search needs the TURBO_SURF_BROWSER_FETCH_CMD env var"),
            "{err}"
        );

        // Browser mode: the sidecar's html is parsed.
        std::env::set_var(
            "TURBO_SURF_BROWSER_FETCH_CMD",
            "node -e process.stdin.resume();process.stdout.write(JSON.stringify({html:'<a\\u0020href=https://r.test/><h3>R</h3></a>'}))",
        );
        assert_eq!(
            call_tool(&mut s, "web_search", &search("viabrowser"))
                .await
                .unwrap(),
            json!([{ "title": "R", "url": "https://r.test/" }])
        );
        // ENID mode: mint via the sidecar, cache under TURBO_SURF_ENID_CACHE, then under
        // TURBO_SURF_SIDECAR_DIR/.enid-cache.json when the explicit path is empty.
        let (mint, _) = write_mint_stub("envflow");
        std::env::set_var("TURBO_SURF_BROWSER_FETCH_CMD", &mint);
        let dir = std::env::temp_dir().join(format!("surf-sidecar-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let explicit = dir.join("explicit.json");
        std::env::set_var("TURBO_SURF_ENID_CACHE", &explicit);
        assert_eq!(
            call_tool(&mut s, "web_search", &search("viaenid"))
                .await
                .unwrap(),
            json!([])
        );
        assert!(explicit.exists());
        std::env::set_var("TURBO_SURF_ENID_CACHE", "");
        std::env::set_var("TURBO_SURF_SIDECAR_DIR", &dir);
        assert_eq!(
            call_tool(&mut s, "web_search", &search("viaenid"))
                .await
                .unwrap(),
            json!([])
        );
        assert!(dir.join(".enid-cache.json").exists());
        for k in [
            "TURBO_SURF_BROWSER_FETCH_CMD",
            "TURBO_SURF_ENID_CACHE",
            "TURBO_SURF_SIDECAR_DIR",
        ] {
            std::env::remove_var(k);
        }
        assert_eq!(sidecar_dir(), "scripts/browser-sidecar");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn enid_flow_cache_miss_mints_then_native_fetch_gets_serp() {
        let port = spawn_enid_search_server().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let (cmd, counter) = write_mint_stub("miss");
        let cache = tmp_enid_cache("miss"); // no file → cache miss

        let html = google_enid_flow(&url, &cache, &cmd, None, false, &BTreeMap::new())
            .await
            .unwrap();
        assert!(html.contains("id=\"rso\""), "want SERP, got: {html}");
        assert_eq!(
            mint_count(&counter),
            1,
            "cache miss should mint exactly once"
        );
        // The mint was persisted → a follow-up is a cache hit.
        assert!(cache.get_valid(enid::now_secs()).is_some());
    }

    #[tokio::test]
    async fn enid_flow_cache_hit_skips_mint() {
        let port = spawn_enid_search_server().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let (cmd, counter) = write_mint_stub("hit");
        let cache = tmp_enid_cache("hit");
        // Pre-seed a live, trusted token → no mint should happen.
        cache
            .set(&[EnidCookie {
                name: enid::ENID_NAME.into(),
                value: "TRUSTED".into(),
                domain: "127.0.0.1".into(),
                path: "/".into(),
                expires: Some(enid::now_secs() + 86_400.0),
            }])
            .unwrap();

        let html = google_enid_flow(&url, &cache, &cmd, None, false, &BTreeMap::new())
            .await
            .unwrap();
        assert!(html.contains("id=\"rso\""), "want SERP, got: {html}");
        assert_eq!(mint_count(&counter), 0, "cached token → no mint");
    }

    #[tokio::test]
    async fn enid_flow_stale_token_triggers_one_remint_and_retry() {
        let port = spawn_enid_search_server().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let (cmd, counter) = write_mint_stub("stale");
        let cache = tmp_enid_cache("stale");
        // A cached token the cache considers live but the server rejects (untrusted)
        // → first native fetch returns the enablejs shell.
        cache
            .set(&[EnidCookie {
                name: enid::ENID_NAME.into(),
                value: "STALE".into(),
                domain: "127.0.0.1".into(),
                path: "/".into(),
                expires: Some(enid::now_secs() + 86_400.0),
            }])
            .unwrap();

        let html = google_enid_flow(&url, &cache, &cmd, None, false, &BTreeMap::new())
            .await
            .unwrap();
        assert!(
            html.contains("id=\"rso\""),
            "want SERP after re-mint, got: {html}"
        );
        assert_eq!(
            mint_count(&counter),
            1,
            "enablejs shell should trigger EXACTLY one re-mint"
        );
    }

    #[tokio::test]
    async fn enid_flow_remint_flag_forces_fresh_mint_over_cache() {
        let port = spawn_enid_search_server().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let (cmd, counter) = write_mint_stub("force");
        let cache = tmp_enid_cache("force");
        cache
            .set(&[EnidCookie {
                name: enid::ENID_NAME.into(),
                value: "TRUSTED".into(),
                domain: "127.0.0.1".into(),
                path: "/".into(),
                expires: Some(enid::now_secs() + 86_400.0),
            }])
            .unwrap();

        // remint:true → mint despite a valid cache.
        let html = google_enid_flow(&url, &cache, &cmd, None, true, &BTreeMap::new())
            .await
            .unwrap();
        assert!(html.contains("id=\"rso\""), "want SERP, got: {html}");
        assert_eq!(mint_count(&counter), 1, "remint flag forces a mint");
    }

    #[tokio::test]
    async fn read_tools_over_loaded_page() {
        let mut s = loaded();
        assert!(call(&mut s, "markdown", json!({}))
            .await
            .as_str()
            .unwrap()
            .contains("# Hi"));
        assert!(call(&mut s, "text", json!({}))
            .await
            .as_str()
            .unwrap()
            .contains("para"));
        assert!(call(&mut s, "html", json!({}))
            .await
            .as_str()
            .unwrap()
            .contains("<h1>"));
        assert_eq!(
            call(&mut s, "links", json!({})).await,
            json!(["https://x.test/x"])
        );
        assert_eq!(
            call(&mut s, "interactive_elements", json!({}))
                .await
                .as_array()
                .unwrap()
                .len(),
            2
        );
        // body has several roled children → a generic wrapper containing them
        let ax = call(&mut s, "accessibility_tree", json!({})).await;
        assert_eq!(ax["role"], "generic");
        assert!(ax.to_string().contains("\"main\""));
    }

    #[tokio::test]
    async fn structured_and_locator_tools() {
        let mut s = loaded();
        // query (CSS)
        let q = call(&mut s, "query", json!({ "selector": "h1" })).await;
        assert_eq!(q[0]["text"], "Hi");
        // get_by role
        let g = call(&mut s, "get_by", json!({ "role": "button" })).await;
        assert_eq!(g[0]["text"], "Go");
        // extract schema
        let e = call(
            &mut s,
            "extract",
            json!({ "schema": { "heading": { "selector": "h1" } } }),
        )
        .await;
        assert_eq!(e["heading"], "Hi");
        // hydration + detect
        assert_eq!(
            call(&mut s, "hydration_state", json!({})).await["next"],
            json!({"p": 1})
        );
        assert_eq!(call(&mut s, "detect", json!({})).await["js_required"], true);
    }

    // ===== extraction contract (#553) =====
    #[tokio::test]
    async fn extract_contract_dispatch() {
        let mut s = loaded();
        // happy path: the h1 is extracted and validated against the contract.
        let ok = call(
            &mut s,
            "extract_contract",
            json!({
                "schema": { "heading": { "selector": "h1" } },
                "contract": { "properties": { "heading": { "type": "string" } },
                              "required": ["heading"] }
            }),
        )
        .await;
        assert_eq!(ok["status"], "complete");
        assert_eq!(ok["data"]["heading"], "Hi");
        assert_eq!(ok["evidence"][0]["selector"], "h1");
        assert_eq!(ok["evidence"][0]["source_url"], "https://x.test/");
        // the read path threads the session's document revision through.
        assert!(ok["document_revision"].is_u64());
        // missing 'schema' is a caller error (dispatch error branch).
        assert!(call_tool(&mut s, "extract_contract", &json!({}))
            .await
            .is_err());
    }
    // ===== end extraction contract (#553) =====

    #[tokio::test]
    async fn jsonrpc_envelope() {
        let mut s = loaded();
        // initialize
        let init = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "turbo-surf");
        // tools/list
        let list = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .await
        .unwrap();
        assert!(list["result"]["tools"].as_array().unwrap().len() >= 13);
        // tools/call → content envelope
        let call = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"text","arguments":{}}}),
        )
        .await
        .unwrap();
        assert!(call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Hi"));
        // a non-string tool result is JSON-serialized into the text block
        let links = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"links","arguments":{}}}),
        )
        .await
        .unwrap();
        assert!(links["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with('['));
        // notification (no id) → no response
        assert!(handle(&mut s, &json!({"jsonrpc":"2.0","method":"x"}))
            .await
            .is_none());
    }

    #[tokio::test]
    async fn set_fingerprint_overrides_render_navigator() {
        let mut s = Session::new();
        let r = call(
            &mut s,
            "set_fingerprint",
            json!({ "overrides": { "platform": "Win32", "hardwareConcurrency": 16 } }),
        )
        .await;
        assert_eq!(r["ok"], true);
        // Persisted on the session + reflected by stealth_status. (The JS
        // application of the override is covered in the render crate; eval_js here
        // would hit the per-thread cached isolate and race.)
        let st = call(&mut s, "stealth_status", json!({})).await;
        assert_eq!(st["renderFingerprintOverrides"]["platform"], "Win32");
        assert_eq!(st["renderFingerprintOverrides"]["hardwareConcurrency"], 16);
        // Reset the process-global for other tests.
        turbo_surf_render::set_fingerprint("{}");
    }

    #[test]
    fn artifact_ids_reject_cross_session_reads_and_empty_files_round_trip() {
        let mut first = Session::new();
        let mut second = Session::new();
        let first_id = first.artifact_create(vec![0, 255], "a.bin", "").unwrap().id;
        let second_id = second.artifact_create(vec![1], "b.bin", "").unwrap().id;
        assert_ne!(first_id, second_id);
        assert!(second.artifact_read(&first_id).is_err());
        assert!(first.artifact_read(&second_id).is_err());
        let empty = first
            .artifact_create(vec![], "empty.txt", "text/plain")
            .unwrap();
        assert_eq!(empty.size, 0);
        assert_eq!(
            first.artifact_read(&empty.id).unwrap().bytes,
            Vec::<u8>::new()
        );
        first.artifact_delete(&empty.id).unwrap();
        assert!(first.artifact_read(&empty.id).is_err());
    }

    #[tokio::test]
    async fn artifact_store_round_trips_bytes_sanitizes_names_and_enforces_caps() {
        // #525 minimum: register, list, read, delete; empty + oversize + path
        // traversal + unknown-ID paths are explicit errors; aggregate cap holds.
        let mut s = Session::new();
        assert_eq!(
            call(&mut s, "artifact_list", json!({})).await["artifacts"],
            json!([])
        );
        // Arbitrary binary bytes including nulls and high bits — proof that
        // the store is 8-bit clean, not hidden text.
        let payload: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
        let created = call(
            &mut s,
            "artifact_create",
            json!({
                "bytesBase64": BASE64.encode(&payload),
                "name": "../../etc/passwd",
                "mime": "application/octet-stream",
            }),
        )
        .await;
        assert_eq!(
            created["name"], "passwd",
            "path-traversal names must sanitize"
        );
        assert_eq!(created["size"], 1024);
        let id = created["id"].as_str().unwrap().to_owned();
        // Round-trip bytes.
        let read = call(&mut s, "artifact_read", json!({ "id": &id })).await;
        let decoded = BASE64
            .decode(read["bytesBase64"].as_str().unwrap().as_bytes())
            .unwrap();
        assert_eq!(decoded, payload);
        // Metadata matches via list.
        let listed = call(&mut s, "artifact_list", json!({})).await;
        assert_eq!(listed["artifacts"].as_array().unwrap().len(), 1);
        // An empty file is valid and can be removed normally.
        let empty = call_tool(
            &mut s,
            "artifact_create",
            &json!({ "bytesBase64": "", "name": "x" }),
        )
        .await
        .unwrap();
        assert_eq!(empty["size"], 0);
        s.artifact_delete(empty["id"].as_str().unwrap()).unwrap();
        // Oversized payload is rejected without being stored.
        let huge = vec![0u8; MAX_ARTIFACT_BYTES + 1];
        let over = call_tool(
            &mut s,
            "artifact_create",
            &json!({ "bytesBase64": BASE64.encode(&huge), "name": "big" }),
        )
        .await
        .unwrap_err();
        assert!(over.contains("per-artifact cap"), "{over}");
        // Delete releases the slot; unknown-ID delete is an explicit error.
        let deleted = call(&mut s, "artifact_delete", json!({ "id": &id })).await;
        assert_eq!(deleted["deleted"]["id"], id);
        assert_eq!(
            call(&mut s, "artifact_list", json!({})).await["artifacts"],
            json!([])
        );
        let missing = call_tool(&mut s, "artifact_delete", &json!({ "id": "artifact-999" }))
            .await
            .unwrap_err();
        assert!(missing.contains("unknown artifact"), "{missing}");
        // A fresh create mints a new ID (never recycles across the deleted slot).
        let later = call(
            &mut s,
            "artifact_create",
            json!({ "bytesBase64": BASE64.encode(b"hi") }),
        )
        .await;
        assert_ne!(later["id"].as_str().unwrap(), id);
        // Default MIME lands when none was supplied.
        assert_eq!(later["mime"], "application/octet-stream");
        // Embedded control bytes (NUL, newline, DEL) are stripped from names
        // so a downstream save-by-name cannot be NUL-truncated (#525 nit).
        let controlled = call(
            &mut s,
            "artifact_create",
            json!({
                "bytesBase64": BASE64.encode(b"a"),
                "name": "evil\0\n\r\x7fshort.exe",
            }),
        )
        .await;
        assert_eq!(controlled["name"], "evilshort.exe");
        // A name that sanitizes to empty (all dots + whitespace, no base) falls
        // back to the "artifact" placeholder.
        let placeholder = call(
            &mut s,
            "artifact_create",
            json!({ "bytesBase64": BASE64.encode(b"p"), "name": "..." }),
        )
        .await;
        assert_eq!(placeholder["name"], "artifact");
        // Missing / invalid base64 and unknown-id reads surface as explicit
        // tool errors rather than silent empties.
        let missing_b64 = call_tool(&mut s, "artifact_create", &json!({}))
            .await
            .unwrap_err();
        assert!(
            missing_b64.contains("missing 'bytesBase64'"),
            "{missing_b64}"
        );
        let bad_b64 = call_tool(
            &mut s,
            "artifact_create",
            &json!({ "bytesBase64": "!!!not base64!!!" }),
        )
        .await
        .unwrap_err();
        assert!(bad_b64.contains("invalid base64"), "{bad_b64}");
        let missing_read_id = call_tool(&mut s, "artifact_read", &json!({}))
            .await
            .unwrap_err();
        assert!(
            missing_read_id.contains("missing 'id'"),
            "{missing_read_id}"
        );
        let unknown_read = call_tool(&mut s, "artifact_read", &json!({ "id": "artifact-999" }))
            .await
            .unwrap_err();
        assert!(unknown_read.contains("unknown artifact"), "{unknown_read}");
        let missing_delete_id = call_tool(&mut s, "artifact_delete", &json!({}))
            .await
            .unwrap_err();
        assert!(
            missing_delete_id.contains("missing 'id'"),
            "{missing_delete_id}"
        );
        // Aggregate cap: a fresh session fills to exactly the cap and one
        // more byte is rejected.
        let mut t = Session::new();
        let fits = (MAX_ARTIFACT_TOTAL_BYTES / MAX_ARTIFACT_BYTES as u64) as usize;
        let near_cap = vec![0u8; MAX_ARTIFACT_BYTES];
        for _ in 0..fits {
            let descriptor = call_tool(
                &mut t,
                "artifact_create",
                &json!({ "bytesBase64": BASE64.encode(&near_cap) }),
            )
            .await
            .unwrap();
            assert_eq!(descriptor["size"], MAX_ARTIFACT_BYTES);
        }
        let overflow = call_tool(
            &mut t,
            "artifact_create",
            &json!({ "bytesBase64": BASE64.encode(b"x") }),
        )
        .await
        .unwrap_err();
        assert!(overflow.contains("aggregate cap"), "{overflow}");
    }

    #[tokio::test]
    async fn capture_network_events_pumps_console_pageerror_and_redacts_cookies() {
        // #524 full scope: `capture_network_events` drains a render's network
        // log into the session event log, redacts cookie/auth headers, and
        // drops body bytes before storage.
        let mut s = Session::new();
        s.load("https://x.test/", PAGE);
        let snapshot = serde_json::json!([
            {"event": "console", "level": "log", "args": [{"value": "ready"}]},
            {"event": "pageerror", "name": "Error", "message": "boom", "context": {"frame": 0}},
            {
                "event": "request",
                "url": "https://x.test/api",
                "requestHeaders": {
                    "cookie": "session=abc123",
                    "authorization": "Bearer secret",
                    "accept": "application/json",
                },
                "requestBody": "login=greg&password=hunter2",
            },
            {
                "event": "response",
                "url": "https://x.test/api",
                "status": 200,
                "responseHeaders": {
                    "set-cookie": "token=xyz",
                    "content-type": "application/json",
                },
                "body": "{\"ok\":true}",
                "bodyBytes": 11,
            },
            {"event": "responsebody", "id": 7, "body": "ignored"},
        ])
        .to_string();
        s.capture_network_events(&snapshot);
        let events = call(&mut s, "events_read", json!({})).await["events"]
            .as_array()
            .unwrap()
            .clone();
        // console + pageerror + request + response, responsebody filtered out.
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["console", "pageerror", "request", "response"]);
        // Redaction: cookie / authorization / set-cookie never carry raw values.
        let req = &events[2]["body"]["requestHeaders"];
        assert_eq!(req["cookie"], "<redacted>");
        assert_eq!(req["authorization"], "<redacted>");
        assert_eq!(req["accept"], "application/json");
        assert_eq!(
            events[3]["body"]["responseHeaders"]["set-cookie"],
            "<redacted>"
        );
        // Body bytes dropped — a dropped-flag replaces them so the reader can
        // tell the body existed but is not leaked.
        assert!(events[2]["body"].get("requestBody").is_none());
        assert_eq!(events[2]["body"]["requestBodyDropped"], true);
        assert!(events[3]["body"].get("body").is_none());
        assert_eq!(events[3]["body"]["bodyDropped"], true);
        // Target annotation points at the root (the capture is session-wide).
        let root_id = s.root_target.as_deref().unwrap().to_owned();
        for event in &events {
            assert_eq!(event["target"], root_id);
        }
        // Non-array JSON short-circuits without touching the event log.
        let before = s.events_read(None).0.len();
        s.capture_network_events("not-json");
        s.capture_network_events("{\"shape\":\"object\"}");
        s.capture_network_events(r#"[{"url":"https://x.test/missing-event"},{"event":42}]"#);
        assert_eq!(s.events_read(None).0.len(), before);
        // Pushing more than MAX_EVENTS entries evicts oldest-first.
        s.events_clear();
        let mut entries = Vec::with_capacity(MAX_EVENTS + 5);
        for i in 0..MAX_EVENTS + 5 {
            entries.push(serde_json::json!({
                "event": "console",
                "sequence": i,
            }));
        }
        let big_snapshot = serde_json::Value::Array(entries).to_string();
        s.capture_network_events(&big_snapshot);
        // The log is capped at MAX_EVENTS and the earliest sequences are gone.
        assert_eq!(s.events_read(None).0.len(), MAX_EVENTS);
        let sequences: Vec<u64> = s
            .events_read(None)
            .0
            .iter()
            .map(|event| event.body.as_ref().unwrap()["sequence"].as_u64().unwrap())
            .collect();
        assert_eq!(*sequences.first().unwrap(), 5);
        assert_eq!(*sequences.last().unwrap(), (MAX_EVENTS + 4) as u64);
    }

    // ===== network_inventory (#565) =====
    #[tokio::test]
    async fn network_inventory_rolls_up_captured_requests_and_tags_provenance() {
        // End to end through call_tool over the SAME capture path events_read
        // uses: one render snapshot carrying a document, a script, an xhr, an
        // img, a redirect hop and a separately-emitted request/response pair,
        // then the structured rollup with its filters.
        let mut s = Session::new();
        s.load("https://x.test/", PAGE);
        let snapshot = serde_json::json!([
            {"event": "console", "level": "log", "args": []},
            {"event": "response", "url": "https://x.test/app.js", "method": "GET",
             "status": 200, "ok": true, "statusText": "OK",
             "headers": {"content-length": "2048", "content-type": "text/javascript"},
             "context": {"resourceType": "script"}, "body": "code", "bodyBytes": 4},
            {"event": "response", "url": "https://x.test/api", "method": "POST",
             "status": 201, "ok": true, "provenance": "intercepted",
             "headers": {"content-length": "11"},
             "context": {"resourceType": "xhr"}, "body": "{}"},
            {"event": "response", "url": "https://x.test/pixel.png", "method": "GET",
             "status": 200, "ok": true, "headers": {},
             "context": {"resourceType": "image"}},
            {"event": "response", "url": "https://x.test/old", "method": "GET",
             "status": 302, "ok": false, "redirectFrom": 3,
             "context": {"resourceType": "document"}},
            // A request event whose response (same id) is present: deduped.
            {"event": "request", "id": 9, "url": "https://x.test/app.js"},
            {"event": "response", "id": 9, "url": "https://x.test/app.js",
             "status": 200, "ok": true, "context": {"resourceType": "fetch"}},
            // A request with no matching response: surfaced as pending.
            {"event": "request", "url": "https://x.test/never"},
        ])
        .to_string();
        s.capture_network_events(&snapshot);

        let out = call(&mut s, "network_inventory", json!({})).await;
        // console filtered out; app.js request deduped against its response;
        // the never-answered request survives as pending.
        assert_eq!(out["count"], 6, "{out}");
        assert_eq!(out["overflow"], false);
        assert_eq!(out["relatedTool"], "events_read");
        assert_eq!(out["fields"]["url"], "exact");
        let rows = out["requests"].as_array().unwrap();
        let script = &rows[0];
        assert_eq!(script["url"], "https://x.test/app.js");
        assert_eq!(script["type"], "script");
        assert_eq!(script["status"], 200);
        assert_eq!(
            script["size"],
            json!({"bytes": 2048, "source": "content-length"})
        );
        assert_eq!(script["bodyPresent"], true);
        let xhr = &rows[1];
        assert_eq!(xhr["type"], "xhr");
        assert_eq!(xhr["method"], "POST");
        assert_eq!(xhr["provenance"], "intercepted");
        assert_eq!(rows[2]["type"], "img");
        assert_eq!(
            rows[2]["size"],
            json!({"bytes": Value::Null, "source": "unavailable"})
        );
        assert_eq!(rows[3]["type"], "document");
        assert_eq!(rows[3]["redirectFrom"], 3);
        let pending = rows
            .iter()
            .find(|r| r["url"] == "https://x.test/never")
            .unwrap();
        assert_eq!(pending["phase"], "pending");
        assert_eq!(pending["status"], Value::Null);
        // The deduped fetch response for app.js is still in the list (by id 9),
        // but the separate `request` for it is gone — no double count.
        assert_eq!(
            rows.iter()
                .filter(|r| r["url"] == "https://x.test/app.js")
                .count(),
            2
        );

        // type filter narrows to one coarse class.
        let scripts = call(&mut s, "network_inventory", json!({ "type": "img" })).await;
        assert_eq!(scripts["count"], 1);
        assert_eq!(scripts["requests"][0]["type"], "img");
        // Inventory never disagrees with the raw events_read network rows.
        let events = call(&mut s, "events_read", json!({})).await;
        let response_rows = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "response")
            .count();
        assert_eq!(response_rows, 5);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn network_inventory_reflects_a_live_render_subresource_fetch() {
        // A localhost origin serving a document plus script / image / fetch /
        // xhr subresources; a secure-tier render fetches them and the capture
        // lands in the inventory with honest coarse types.
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let wire = paths.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let wire = wire.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        let mut bytes = [0; 1024];
                        let n = match socket.read(&mut bytes).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        request.extend_from_slice(&bytes[..n]);
                    }
                    let line = String::from_utf8_lossy(&request);
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    wire.lock().unwrap().push(path.clone());
                    let (ctype, body): (&str, &[u8]) = match path.as_str() {
                        "/app.js" => ("text/javascript", b"void 0;"),
                        "/pixel.png" => ("image/png", b"\x89PNG\r\n"),
                        "/data" => ("application/json", b"{\"ok\":true}"),
                        _ => ("text/html", b"<!doctype html>"),
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        let base = format!("http://{addr}/");
        let html = "<html><head><script src=\"/app.js\"></script></head>\
            <body><img src=\"/pixel.png\">\
            <script>fetch('/data');</script></body></html>";
        let mut s = Session::new();
        s.load_response(
            &base,
            html,
            Vec::new(),
            turbo_surf_render::DocumentResponseMetadata::default(),
        );
        s.mode = "secure".into();
        s.render_current().await.unwrap();
        server.abort();

        let out = call(&mut s, "network_inventory", json!({})).await;
        let rows = out["requests"].as_array().unwrap();
        // The document itself was supplied (not fetched), so every record is a
        // render-fetched subresource. The script is fetched + executed first.
        assert!(out["count"].as_u64().unwrap() >= 1, "{out}");
        let types: std::collections::BTreeSet<&str> =
            rows.iter().map(|r| r["type"].as_str().unwrap()).collect();
        assert!(
            types.contains("script"),
            "expected a script subresource: {out}"
        );
        for row in rows {
            assert!(row["url"].as_str().unwrap().starts_with("http://"));
            assert_eq!(row["phase"], "complete");
            // Honest per-field provenance always rides along.
            assert!(out["fields"]["size"]
                .as_str()
                .unwrap()
                .starts_with("best-effort"));
        }
        // The inventory agrees with the raw response stream events_read exposes.
        let events = call(&mut s, "events_read", json!({})).await;
        let responses = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "response")
            .count();
        assert_eq!(responses, rows.len());
    }

    // #582 + #583 + #584 end to end: a localhost origin whose document embeds a
    // CROSS-ORIGIN iframe (a second origin, by port) which itself requests a
    // subresource and fires a sendBeacon. The inventory must attribute the main
    // document's own subresource to the main frame (""), the creative's
    // subresource + beacon to the child frame ("0") THROUGH the cross-origin
    // boundary, fold real ResourceTiming onto the declarative rows, mark the
    // beacon, and honor the frame filter.
    #[tokio::test(flavor = "current_thread")]
    async fn network_inventory_attributes_cross_origin_frame_timing_and_beacon() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // A tiny router: serves the given (path -> (content-type, body)) map and
        // records the paths it saw. Replies 200 and closes.
        async fn serve(
            routes: Vec<(&'static str, &'static str, &'static [u8])>,
        ) -> (u16, Arc<Mutex<Vec<String>>>) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let seen_srv = seen.clone();
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let routes = routes.clone();
                    let seen_srv = seen_srv.clone();
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            let mut bytes = [0u8; 1024];
                            let n = match socket.read(&mut bytes).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => n,
                            };
                            request.extend_from_slice(&bytes[..n]);
                        }
                        let line = String::from_utf8_lossy(&request);
                        let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                        seen_srv.lock().unwrap().push(path.clone());
                        let (ctype, body): (&str, &[u8]) = routes
                            .iter()
                            .find(|(route, _, _)| *route == path)
                            .map(|(_, ctype, body)| (*ctype, *body))
                            .unwrap_or(("text/html", b"<!doctype html>"));
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                        let _ = socket.flush().await;
                    });
                }
            });
            (port, seen)
        }

        // The cross-origin child (a different port = a different origin): the iframe
        // document loads a creative script that fires a tracking beacon and a
        // keepalive fetch from inside the frame.
        let (child_port, _child_seen) = serve(vec![
            (
                "/frame",
                "text/html",
                b"<html><body><script src=\"/creative.js\"></script></body></html>",
            ),
            (
                "/creative.js",
                "text/javascript",
                b"navigator.sendBeacon('/track','hit=1');fetch('/keep',{method:'POST',keepalive:true});",
            ),
            ("/track", "text/plain", b"ok"),
            ("/keep", "text/plain", b"ok"),
        ])
        .await;
        let child_base = format!("http://127.0.0.1:{child_port}/");
        // The main origin: its own image subresource plus the cross-origin iframe.
        let (main_port, _main_seen) =
            serve(vec![("/banner.png", "image/png", b"\x89PNG\r\n\x1a\n")]).await;
        let main_base = format!("http://127.0.0.1:{main_port}/");
        let html = format!(
            "<html><body><img src=\"{main_base}banner.png\">\
             <iframe src=\"{child_base}frame\"></iframe></body></html>"
        );

        let mut s = Session::new();
        s.load_response(
            &main_base,
            &html,
            Vec::new(),
            turbo_surf_render::DocumentResponseMetadata::default(),
        );
        s.mode = "secure".into();
        s.render_current().await.unwrap();

        let out = call(&mut s, "network_inventory", json!({})).await;
        let rows = out["requests"].as_array().unwrap();
        // The main document's own image is attributed to the main frame ("").
        let banner = rows
            .iter()
            .find(|r| r["url"].as_str().unwrap().ends_with("/banner.png"));
        if let Some(banner) = banner {
            assert_eq!(banner["frame"], "", "main-frame image: {banner}");
            // A declarative img carries real folded ResourceTiming.
            assert!(
                banner["timing"]["initiatorType"].as_str().is_some(),
                "img timing folded: {banner}"
            );
        }
        // The cross-origin creative's requests are attributed to the child frame
        // ("0") THROUGH the SafeFrame boundary, and the beacon is marked.
        let beacon = rows
            .iter()
            .find(|r| r["url"].as_str().unwrap().ends_with("/track"));
        assert!(beacon.is_some(), "the in-frame beacon was captured: {out}");
        let beacon = beacon.unwrap();
        assert_eq!(
            beacon["frame"], "0",
            "beacon attributed to child frame: {beacon}"
        );
        assert_eq!(beacon["beacon"], true, "beacon marker: {beacon}");
        assert_eq!(beacon["kind"], "beacon", "{beacon}");
        let keep = rows
            .iter()
            .find(|r| r["url"].as_str().unwrap().ends_with("/keep"))
            .expect("keepalive fetch captured");
        assert_eq!(
            keep["frame"], "0",
            "keepalive attributed to child frame: {keep}"
        );
        assert_eq!(keep["keepalive"], true, "{keep}");
        assert_eq!(keep["beacon"], false, "{keep}");
        // The `frame` filter arg is a reserved frame-addressing key (like `target`):
        // the dispatch gate (retained_tools) only admits it in create_page retained
        // mode, so the filter itself is exercised directly in `build()` by the
        // `build_applies_frame_filter_and_folds_timing` unit test. Here we assert the
        // raw attribution the filter keys off instead, computed over the same build.
        let child_rows: Vec<&Value> = rows.iter().filter(|r| r["frame"] == "0").collect();
        assert!(!child_rows.is_empty(), "child-frame rows present: {out}");
        assert!(
            child_rows
                .iter()
                .any(|r| r["url"].as_str().unwrap().ends_with("/track")),
            "the beacon is a child-frame request: {out}"
        );
    }

    #[tokio::test]
    async fn events_read_captures_target_close_with_a_monotonic_cursor_and_clear() {
        // #524 minimum: target.closed lands in the event log, the cursor is
        // monotonic, and events_clear drops entries without resetting cursors
        // an earlier observer may still pass as `after`.
        let mut s = Session::new();
        let initial = call(&mut s, "events_read", json!({})).await;
        assert_eq!(initial["events"], json!([]));
        assert_eq!(initial["nextCursor"], 0);
        s.load("https://x.test/", PAGE);
        let id = call(&mut s, "list_targets", json!({})).await["targets"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        call(&mut s, "close_target", json!({ "id": id })).await;
        let first = call(&mut s, "events_read", json!({})).await;
        let events = first["events"].as_array().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], "target.closed");
        assert_eq!(events[0]["target"], id);
        assert_eq!(events[0]["body"]["url"], "https://x.test/");
        let cursor = first["nextCursor"].as_u64().unwrap();
        assert!(cursor >= 1);
        // A read with `after: cursor` returns no events.
        let next = call(&mut s, "events_read", json!({ "after": cursor })).await;
        assert_eq!(next["events"], json!([]));
        assert_eq!(next["nextCursor"], cursor);
        // Open + close a second target; the new event arrives and the cursor advances.
        s.load("https://x.test/another", PAGE);
        let next_id = call(&mut s, "list_targets", json!({})).await["targets"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        call(&mut s, "close_target", json!({ "id": next_id })).await;
        let after = call(&mut s, "events_read", json!({ "after": cursor })).await;
        let after_events = after["events"].as_array().unwrap();
        assert_eq!(after_events.len(), 1);
        assert_eq!(after_events[0]["target"], next_id);
        assert!(after_events[0]["cursor"].as_u64().unwrap() > cursor);
        // Clearing drops entries but keeps the cursor moving forward.
        call(&mut s, "events_clear", json!({})).await;
        let cleared = call(&mut s, "events_read", json!({})).await;
        assert_eq!(cleared["events"], json!([]));
        assert!(cleared["nextCursor"].as_u64().unwrap() >= after["nextCursor"].as_u64().unwrap());
        // A non-integer `after` is an explicit error, not a silent replay
        // of the whole buffer (#524 nit from review round 2).
        let bad_string = call_tool(&mut s, "events_read", &json!({ "after": "7" }))
            .await
            .unwrap_err();
        assert!(bad_string.contains("non-negative integer"), "{bad_string}");
        let bad_negative = call_tool(&mut s, "events_read", &json!({ "after": -1 }))
            .await
            .unwrap_err();
        assert!(
            bad_negative.contains("non-negative integer"),
            "{bad_negative}"
        );
    }

    #[tokio::test]
    async fn retained_target_lists_the_root_and_close_clears_the_live_tree() {
        // #523 minimum: first load mints an opaque root ID; list_targets returns
        // it; close_target drops both the registry entry and the live tree. A
        // second goto afterward mints a fresh ID (never recycles).
        let mut s = Session::new();
        assert_eq!(
            call(&mut s, "list_targets", json!({})).await["targets"],
            json!([])
        );
        s.load("https://x.test/", PAGE);
        let targets = call(&mut s, "list_targets", json!({})).await;
        let listed = targets["targets"].as_array().unwrap();
        assert_eq!(listed.len(), 1);
        let first_id = listed[0]["id"].as_str().unwrap().to_owned();
        assert!(first_id.starts_with("page-"));
        assert_eq!(listed[0]["url"], "https://x.test/");
        assert_eq!(listed[0]["opener"], Value::Null);
        // Same ID survives a navigation.
        s.load("https://x.test/next", PAGE);
        let after = call(&mut s, "list_targets", json!({})).await;
        assert_eq!(after["targets"][0]["id"], first_id);
        assert_eq!(after["targets"][0]["url"], "https://x.test/next");
        // Simulate per-lifetime trails that belong to the dropped target.
        s.requests.push("https://x.test/beacon".into());
        s.dom_history.push("<p>rendered</p>".into());
        s.back.push("https://x.test/earlier".into());
        // Closing the root drops the registry, the live tree, AND every
        // per-lifetime trail (requests, dom_history, back/forward history,
        // response metadata, indeterminate indices) so a fresh goto starts
        // clean (#523 nit from review round 2).
        let closed = call(&mut s, "close_target", json!({ "id": first_id })).await;
        assert_eq!(closed["closed"]["id"], first_id);
        assert_eq!(
            call(&mut s, "list_targets", json!({})).await["targets"],
            json!([])
        );
        assert!(s.tree().is_err());
        assert!(s.requests.is_empty(), "requests should reset on root close");
        assert!(
            s.dom_history.is_empty(),
            "dom_history should reset on root close"
        );
        assert!(s.back.is_empty(), "back history should reset on root close");
        // The next load mints a fresh ID that never collides with the closed one.
        s.load("https://x.test/again", PAGE);
        let next = call(&mut s, "list_targets", json!({})).await["targets"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(next, first_id);
        // Unknown IDs are explicit errors, not silent no-ops.
        let error = call_tool(&mut s, "close_target", &json!({ "id": "page-999" }))
            .await
            .unwrap_err();
        assert!(error.contains("unknown target"), "{error}");
        // Missing 'id' surfaces a dedicated error rather than a silent close.
        let missing = call_tool(&mut s, "close_target", &json!({}))
            .await
            .unwrap_err();
        assert!(missing.contains("missing 'id'"), "{missing}");
    }

    #[tokio::test]
    async fn goto_fetches_and_loads_over_localhost() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                // Drain the whole request before replying: a real Chrome header
                // set is ~600 B, so a 512-B buffer left bytes unread and the
                // close-after-write RST-truncated the response on the client.
                let mut b = [0u8; 2048];
                let _ = sock.read(&mut b).await;
                let body = "<html><head><title>Live</title></head><body><p>hello</p></body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let mut s = Session::new();
        let r = call_tool(
            &mut s,
            "goto",
            &json!({ "url": format!("http://127.0.0.1:{port}/") }),
        )
        .await
        .unwrap();
        assert_eq!(r["status"], 200);
        assert_eq!(r["title"], "Live");
        // session now serves read tools
        assert!(call(&mut s, "text", json!({}))
            .await
            .as_str()
            .unwrap()
            .contains("hello"));
    }

    #[tokio::test]
    async fn fetch_markdown_one_shot_over_localhost() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut b = [0u8; 2048];
                let _ = sock.read(&mut b).await;
                let body = "<html><head><title>Doc</title></head><body>\
                    <main><h1>Hi</h1><p>para</p></main>\
                    <a href='/x'>L</a></body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let url = format!("http://127.0.0.1:{port}/");
        // Bare call: fetch + markdown in one, no `links` field.
        let mut s = Session::new();
        let r = call(&mut s, "fetch_markdown", json!({ "url": url })).await;
        assert_eq!(r["url"], url);
        assert_eq!(r["status"], 200);
        assert_eq!(r["title"], "Doc");
        assert!(r["markdown"].as_str().unwrap().contains("# Hi"));
        assert!(r.get("links").is_none());
        // links:true adds the absolute-links array.
        let r = call(
            &mut s,
            "fetch_markdown",
            json!({ "url": url, "links": true }),
        )
        .await;
        assert_eq!(r["links"], json!([format!("{url}x")]));
    }

    #[tokio::test]
    async fn fetch_markdown_batch_over_localhost() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 2048];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    // Serve a distinct titled page per path so we can assert the
                    // result array is order-preserving across concurrent fetches.
                    let title = if req.contains("/two") { "Two" } else { "One" };
                    let body = format!(
                        "<html><head><title>{title}</title></head><body>\
                         <main><h1>{title}</h1><p>para</p></main>\
                         <a href='/x'>L</a></body></html>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        let one = format!("http://127.0.0.1:{port}/one");
        let two = format!("http://127.0.0.1:{port}/two");
        // Port 1 refuses the connection → the per-URL fetch errors out.
        let dead = "http://127.0.0.1:1/gone".to_string();
        let out = call(
            &mut Session::new(),
            "fetch_markdown_batch",
            json!({ "urls": [one, two, dead], "links": true }),
        )
        .await;
        let arr = out.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        // Order-preserving: one, two, then the failed entry — regardless of which
        // concurrent fetch finished first.
        assert_eq!(arr[0]["url"], one);
        assert_eq!(arr[0]["status"], 200);
        assert_eq!(arr[0]["title"], "One");
        assert!(arr[0]["markdown"].as_str().unwrap().contains("# One"));
        // `/x` resolves against the host root, not the `/one` path.
        assert_eq!(
            arr[0]["links"],
            json!([format!("http://127.0.0.1:{port}/x")])
        );
        assert_eq!(arr[1]["url"], two);
        assert_eq!(arr[1]["title"], "Two");
        assert!(arr[1]["markdown"].as_str().unwrap().contains("# Two"));
        // A per-URL failure is captured, not fatal: `{url,error}`, no markdown.
        assert_eq!(arr[2]["url"], dead);
        assert!(arr[2].get("error").is_some());
        assert!(arr[2].get("markdown").is_none());
    }

    // E2E of the whole challenge pipeline (detect → solve → inject cookie →
    // replay) over localhost, no real browser/network: a server that walls the
    // first hit and serves the page once a "cleared" cookie is present, plus a
    // fake sidecar (BrowserSolver shelling to `printf`) that returns that cookie.
    #[tokio::test]
    async fn e2e_solver_clears_wall_and_replays() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 4096];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    let cleared = req.lines().any(|l| {
                        l.to_ascii_lowercase().starts_with("cookie:") && l.contains("cleared=1")
                    });
                    let resp = if cleared {
                        let body = "<html><head><title>Real</title></head><body>ok</body></html>";
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    } else {
                        // Challenge wall: a body marker the detector keys on.
                        let body =
                            "<html><body>/cdn-cgi/challenge-platform/ checking…</body></html>";
                        format!("HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nSet-Cookie: datadome=chal; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        // Fake hardened-headless sidecar: "solves" by returning the gating cookie.
        let solver = Box::new(turbo_surf_core::challenge::BrowserSolver::new(
            "cat >/dev/null; printf '{\"cookies\":{\"cleared\":\"1\"}}'".into(),
        ));
        let mut s = Session::with_solver(solver);
        let out = s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        // Walled 403 → detected → solved → re-fetched → real page.
        assert_eq!(out["status"], 200, "expected solved page, got {out}");
        assert_eq!(out["title"], "Real");
    }

    // E2E with the REAL in-house AkamaiSolver (not a stub): an Akamai-walled
    // localhost site — 403 + `_abck` seed until a sensor POST clears it — driven
    // through the whole MCP session pipeline (detect → AkamaiSolver.solve → inject
    // `_abck` → replay → real page).
    #[tokio::test]
    async fn e2e_akamai_solver_clears_wall() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = vec![0u8; 8192];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    let resp = if req.starts_with("POST") {
                        // Sensor accepted → issue a cleared _abck.
                        let body = "{}";
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: _abck=CLEARED~0~ok; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    } else if req.contains("_abck=CLEARED") {
                        let body = "<html><head><title>Real</title></head><body>ok</body></html>";
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    } else {
                        // Wall: seed _abck so the detector fires Akamai.
                        let body = "<html><body>bot wall</body></html>";
                        format!("HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nSet-Cookie: _abck=0~seed~-1~-1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        let mut s = Session::with_solver(Box::new(turbo_surf_core::akamai::AkamaiSolver::new()));
        let out = s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        assert_eq!(out["status"], 200, "akamai not cleared: {out}");
        assert_eq!(out["title"], "Real");
    }

    // E2E with the REAL in-house CloudflareSolver: a managed-challenge localhost
    // site — interstitial until the challenge POST issues `cf_clearance`.
    #[tokio::test]
    async fn e2e_cloudflare_solver_clears_wall() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        const INTERSTITIAL: &str = "<html><head><script>window._cf_chl_opt={cvId:'3',cRay:'8af0deadbeef'};</script></head><body>/cdn-cgi/challenge-platform/ checking…</body></html>";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut b = vec![0u8; 8192];
                    let n = sock.read(&mut b).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&b[..n]);
                    let resp = if req.starts_with("POST") {
                        let body = "{}";
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: cf_clearance=CF~cleared~1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    } else if req.contains("cf_clearance=CF") {
                        let body = "<html><head><title>Real</title></head><body>ok</body></html>";
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    } else {
                        format!("HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{INTERSTITIAL}", INTERSTITIAL.len())
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        let mut s = Session::with_solver(Box::new(
            turbo_surf_core::cloudflare::CloudflareSolver::new(),
        ));
        let out = s.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
        assert_eq!(out["status"], 200, "cloudflare not cleared: {out}");
        assert_eq!(out["title"], "Real");
    }

    #[tokio::test]
    async fn aria_query_getby_branches() {
        let mut s = loaded();
        assert!(call(&mut s, "aria_snapshot", json!({}))
            .await
            .as_str()
            .unwrap()
            .contains("- "));
        // explicit query types
        assert_eq!(
            call(&mut s, "query", json!({"selector":"h1","type":"css"})).await[0]["text"],
            "Hi"
        );
        assert_eq!(
            call(&mut s, "query", json!({"selector":"//h1","type":"xpath"})).await[0]["text"],
            "Hi"
        );
        // get_by text + label (label absent → empty list, exercises the branch)
        assert!(!call(&mut s, "get_by", json!({"text":"para"}))
            .await
            .as_array()
            .unwrap()
            .is_empty());
        assert!(call(&mut s, "get_by", json!({"label":"none"}))
            .await
            .as_array()
            .unwrap()
            .is_empty());
        // missing-arg errors
        assert!(call_tool(&mut s, "query", &json!({})).await.is_err());
        assert!(call_tool(&mut s, "get_by", &json!({})).await.is_err());
        assert!(call_tool(&mut s, "extract", &json!({})).await.is_err());
    }

    #[tokio::test]
    async fn action_tools_mutate_and_read() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<input id='t'><input id='c' type='checkbox'><a id='x' href='/p'>l</a><div id='d' style='display:none'>x</div>",
        );
        // fill + check mutate the session tree
        call(
            &mut s,
            "fill",
            json!({ "selector": "#t", "value": "typed" }),
        )
        .await;
        call(&mut s, "check", json!({ "selector": "#c" })).await;
        // accessor reads reflect the mutations
        assert_eq!(
            call(
                &mut s,
                "get_attribute",
                json!({ "selector": "#t", "name": "value" })
            )
            .await,
            "typed"
        );
        assert_eq!(
            call(&mut s, "is_visible", json!({ "selector": "#d" })).await,
            false
        );
        assert_eq!(
            call(&mut s, "is_visible", json!({ "selector": "#x" })).await,
            true
        );
    }

    #[tokio::test]
    async fn click_link_and_history() {
        // link click → navigate; go_back returns to the origin.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                // Drain the whole request before replying: a real Chrome header
                // set is ~600 B, so a 512-B buffer left bytes unread and the
                // close-after-write RST-truncated the response on the client.
                let mut b = [0u8; 2048];
                let _ = sock.read(&mut b).await;
                let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>Dest</title>";
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let mut s = Session::new();
        s.load(
            &format!("http://127.0.0.1:{port}/"),
            &format!("<a href='http://127.0.0.1:{port}/next'>go</a>"),
        );
        let clicked = call_tool(&mut s, "click", &json!({ "selector": "a" }))
            .await
            .unwrap();
        assert_eq!(clicked["title"], "Dest");
        // go_back to the origin
        let back = call_tool(&mut s, "go_back", &json!({})).await.unwrap();
        assert!(back["url"].as_str().unwrap().ends_with("/"));
    }

    #[tokio::test]
    async fn accessor_and_aggregate_tools() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<main><h1 id='t'>Hi</h1><input id='i' value='v'><input type='checkbox' id='c' checked>\
             <p class='q'>one</p><p class='q'>two</p><a href='/a'>L</a></main>",
        );
        // count
        assert_eq!(call(&mut s, "count", json!({ "selector": ".q" })).await, 2);
        // text_content / input_value / aria_role / accessible_name
        assert_eq!(
            call(&mut s, "text_content", json!({ "selector": "#t" })).await,
            "Hi"
        );
        assert_eq!(
            call(&mut s, "input_value", json!({ "selector": "#i" })).await,
            "v"
        );
        assert_eq!(
            call(&mut s, "aria_role", json!({ "selector": "a" })).await,
            "link"
        );
        // is_checked
        assert_eq!(
            call(&mut s, "is_checked", json!({ "selector": "#c" })).await,
            true
        );
        assert_eq!(
            call(&mut s, "is_focused", json!({ "selector": "#t" })).await,
            false
        );
        // find_text → matches; extract_links alias
        assert!(!call(&mut s, "find_text", json!({ "text": "one" }))
            .await
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            call(&mut s, "extract_links", json!({})).await,
            json!(["https://x.test/a"])
        );
        // snapshot aggregate
        let snap = call(&mut s, "snapshot", json!({})).await;
        assert_eq!(snap["url"], "https://x.test/");
        assert!(snap["links"]
            .as_array()
            .unwrap()
            .contains(&json!("https://x.test/a")));
        // detect_js alias
        assert!(call(&mut s, "detect_js", json!({}))
            .await
            .get("js_required")
            .is_some());
    }

    #[tokio::test]
    async fn fill_many_mode_cookies_requests() {
        let mut s = Session::new();
        s.load("https://x.test/", "<input id='a'><input id='b'>");
        call(
            &mut s,
            "fill_many",
            json!({ "values": { "#a": "1", "#b": "2" } }),
        )
        .await;
        assert_eq!(
            call(&mut s, "input_value", json!({ "selector": "#a" })).await,
            "1"
        );
        assert_eq!(
            call(&mut s, "input_value", json!({ "selector": "#b" })).await,
            "2"
        );
        // mode toggle
        assert_eq!(
            call(&mut s, "set_mode", json!({ "mode": "fast" })).await["mode"],
            "fast"
        );
        // cookie set → get_cookies reflects it
        call(
            &mut s,
            "set_cookie",
            json!({ "name": "k", "value": "v", "domain": "x.test" }),
        )
        .await;
        assert!(call(&mut s, "get_cookies", json!({}))
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "k"));
        // user-agent + extra headers don't error
        call(&mut s, "set_user_agent", json!({ "value": "Bot/9" })).await;
        call(
            &mut s,
            "set_extra_headers",
            json!({ "headers": { "X-Test": "1" } }),
        )
        .await;
    }

    #[tokio::test]
    async fn eval_js_over_loaded_dom() {
        let mut s = loaded();
        let r = call(
            &mut s,
            "eval_js",
            json!({ "script": "document.querySelector('h1').textContent" }),
        )
        .await;
        assert_eq!(r, "Hi");
        // evaluate is an alias
        assert_eq!(
            call(
                &mut s,
                "evaluate",
                json!({ "script": "String(document.querySelectorAll('a').length)" })
            )
            .await,
            "1"
        );
    }

    #[tokio::test]
    async fn errors_surface() {
        let mut s = loaded();
        // unknown method
        let e = handle(&mut s, &json!({"jsonrpc":"2.0","id":1,"method":"bogus"}))
            .await
            .unwrap();
        assert_eq!(
            e["error"],
            json!({"code": -32601, "message": "Method not found: bogus"})
        );
        // a failing tool is an MCP result with isError, not a JSON-RPC error
        let e = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"goto","arguments":{}}}),
        )
        .await
        .unwrap();
        assert_eq!(e["result"]["isError"], true, "{e}");
        assert!(e.get("error").is_none(), "{e}");
        // unknown tool
        assert!(call_tool(&mut s, "nope", &json!({})).await.is_err());
        // read tool with no page loaded
        let mut empty = Session::new();
        assert!(call_tool(&mut empty, "text", &json!({})).await.is_err());
        // goto missing url
        assert!(call_tool(&mut s, "goto", &json!({})).await.is_err());
    }

    // Screenshot size limits: a dimension over Chrome's 10,000,000 px
    // `Emulation.setDeviceMetricsOverride` bound is rejected with Chrome's
    // message, and a surface over 16384 x 16384 px is refused before any
    // allocation (an unbounded request made the stdio server allocate 14 GB
    // and stop answering).
    #[tokio::test(flavor = "current_thread")]
    async fn screenshot_and_viewport_reject_oversized_surfaces() {
        let mut s = loaded();
        let shot = |w: u64, h: u64| json!({"width": w, "height": h, "format": "svg", "external_css": false, "images": false});
        assert_eq!(
            call_tool(&mut s, "screenshot", &shot(10_000_001, 10))
                .await
                .unwrap_err(),
            "screenshot: width and height values must be positive, not greater than 10000000"
        );
        assert_eq!(
            call_tool(&mut s, "screenshot", &shot(16_385, 16_384))
                .await
                .unwrap_err(),
            "screenshot: 16385x16384 exceeds the 268435456-pixel limit (16384x16384)"
        );
        assert!(call_tool(&mut s, "screenshot", &shot(16_384, 16_384))
            .await
            .is_ok());
        assert_eq!(
            call_tool(&mut s, "set_viewport", &json!({"width": 10_000_001}))
                .await
                .unwrap_err(),
            "set_viewport: width and height values must be positive, not greater than 10000000"
        );
        assert_eq!(s.viewport.width, Session::new().viewport.width);
        call_tool(
            &mut s,
            "set_viewport",
            &json!({"width": 20_000, "height": 20_000}),
        )
        .await
        .unwrap();
        assert_eq!(
            call_tool(
                &mut s,
                "screenshot",
                &json!({"format": "svg", "external_css": false, "images": false})
            )
            .await
            .unwrap_err(),
            "screenshot: 20000x20000 exceeds the 268435456-pixel limit (16384x16384)"
        );
    }

    // --- web search (SERP parser) -------------------------------------------
    // Saved SERP snippets mimicking each engine's real structure (2-3 organic
    // results). The parser is a PURE fn so these need no network.

    // DDG html endpoint: `.web-result` containers, `a.result__a` title/link whose
    // href is the `//duckduckgo.com/l/?uddg=<enc>` redirect wrapper, and
    // `.result__snippet`. Second result is a bare (already-direct) href.
    const DDG_HTML: &str = r#"<html><body>
      <div class="result results_links web-result">
        <h2 class="result__title">
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fone&amp;rut=abc">First Result</a>
        </h2>
        <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fone">Snippet one text.</a>
      </div>
      <div class="result results_links web-result">
        <h2 class="result__title">
          <a class="result__a" href="https://direct.example.org/two">Second Result</a>
        </h2>
        <a class="result__snippet">Snippet two text.</a>
      </div>
    </body></html>"#;

    const BING_HTML: &str = r#"<html><body>
      <ol id="b_results">
        <li class="b_algo"><h2><a href="https://example.com/b1">Bing One</a></h2>
          <div class="b_caption"><p>Bing snippet one.</p></div></li>
        <li class="b_algo"><h2><a href="https://example.com/b2">Bing Two</a></h2>
          <div class="b_caption"><p>Bing snippet two.</p></div></li>
      </ol>
    </body></html>"#;

    const GOOGLE_HTML: &str = r#"<html><body>
      <div class="g"><div class="yuRUbf"><a href="https://example.com/g1"><h3>Google One</h3></a></div>
        <div class="VwiC3b">Google snippet one.</div></div>
      <div class="g"><div class="yuRUbf"><a href="https://example.com/g2"><h3>Google Two</h3></a></div>
        <div class="VwiC3b">Google snippet two.</div></div>
    </body></html>"#;

    const SEARXNG_JSON: &str = r#"{"query":"rust","results":[
      {"title":"Sx One","url":"https://example.com/s1","content":"Sx snippet one."},
      {"title":"Sx Two","url":"https://example.com/s2","content":"Sx snippet two."},
      {"title":"No URL","url":"","content":"dropped"}
    ]}"#;

    // Parse a strategy from a JSON literal — the same path `web_search_load_strategy`
    // and the bundled defaults take, so tests exercise the real interpreter.
    fn strat(json: &str) -> Strategy {
        serde_json::from_str(json).expect("test strategy should parse")
    }

    // The bundled built-in strategies, by engine id.
    fn built_in() -> HashMap<String, Strategy> {
        strategies_from_json_array(BUNDLED_STRATEGIES_JSON)
    }

    #[test]
    fn search_parses_duckduckgo_and_decodes_uddg() {
        let r = parse_serp(built_in().get("duckduckgo").unwrap(), DDG_HTML, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "First Result");
        // The `uddg` redirect wrapper is decoded to the real absolute URL.
        assert_eq!(r[0].url, "https://example.com/one");
        assert_eq!(r[0].snippet.as_deref(), Some("Snippet one text."));
        // A bare (non-wrapped) href is used as-is.
        assert_eq!(r[1].url, "https://direct.example.org/two");
    }

    #[test]
    fn search_parses_bing() {
        let r = parse_serp(built_in().get("bing").unwrap(), BING_HTML, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Bing One");
        assert_eq!(r[0].url, "https://example.com/b1");
        assert_eq!(r[1].snippet.as_deref(), Some("Bing snippet two."));
    }

    #[test]
    fn search_parses_google_structural() {
        // Google uses the classname-free structural parser (its result classes are
        // obfuscated + rotate): an <a href="http…"> containing an <h3> is a result.
        let r = parse_serp(built_in().get("google").unwrap(), GOOGLE_HTML, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Google One");
        assert_eq!(r[0].url, "https://example.com/g1");
        assert_eq!(r[1].url, "https://example.com/g2");
        // structural extraction carries no snippet.
        assert!(r[0].snippet.is_none());
    }

    #[test]
    fn structural_skips_internal_hosts_and_dedups() {
        // Only off-site anchors that WRAP an <h3> count; google-internal nav (google.com
        // /gstatic), an <h3>-less link, and a duplicate URL are all filtered.
        let html = r#"<html><body>
          <a href="https://www.google.com/search?q=x"><h3>internal nav</h3></a>
          <a href="https://maps.gstatic.com/a"><h3>asset</h3></a>
          <a href="https://ex.com/1"><h3>Real One</h3></a>
          <a href="https://ex.com/nav">no h3 here</a>
          <a href="https://ex.com/1"><h3>Dup URL</h3></a>
          <a href="https://ex.com/2"><h3>Real Two</h3></a>
        </body></html>"#;
        let google = strat(
            r#"{"engine":"google","query_url":"https://g/?q={query}","format":"structural","internal_hosts":["google.com","gstatic.com",".google."]}"#,
        );
        let r = parse_serp(&google, html, 10);
        assert_eq!(r.len(), 2, "internal/no-h3/dup filtered: {r:?}");
        assert_eq!(r[0].title, "Real One");
        assert_eq!(r[0].url, "https://ex.com/1");
        assert_eq!(r[1].url, "https://ex.com/2");
    }

    #[test]
    fn search_parses_searxng_json_and_skips_empty_url() {
        let r = parse_serp(built_in().get("searxng").unwrap(), SEARXNG_JSON, 10);
        // The url-less third entry is dropped.
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Sx One");
        assert_eq!(r[0].url, "https://example.com/s1");
        assert_eq!(r[0].snippet.as_deref(), Some("Sx snippet one."));
    }

    #[test]
    fn search_respects_limit() {
        let reg = built_in();
        assert_eq!(parse_serp(reg.get("bing").unwrap(), BING_HTML, 1).len(), 1);
        assert_eq!(
            parse_serp(reg.get("searxng").unwrap(), SEARXNG_JSON, 1).len(),
            1
        );
    }

    // The strategy `headers` field parses + is exposed on the built-in google strategy (the
    // data-driven nav-header knob, applied to the SERP fetch).
    #[test]
    fn google_strategy_exposes_nav_headers() {
        let reg = built_in();
        let g = reg.get("google").unwrap();
        assert_eq!(
            g.headers.get("referer").map(String::as_str),
            Some("https://www.google.com/")
        );
        assert_eq!(
            g.headers.get("sec-fetch-site").map(String::as_str),
            Some("same-origin")
        );
        // Other engines carry no extra headers by default.
        assert!(reg.get("bing").unwrap().headers.is_empty());
        // The structural internal-host filter is also config-driven on the google strategy.
        assert!(reg
            .get("google")
            .unwrap()
            .internal_hosts
            .iter()
            .any(|h| h == "gstatic.com"));
    }

    // The structural extractor's internal-host filter is data-driven (not google-hardcoded):
    // suffix patterns match a host or subdomain; a `.`-prefixed pattern is a substring; an empty
    // list disables filtering (so `structural` isn't secretly google-only).
    #[test]
    fn structural_internal_host_filter_is_config_driven() {
        let hosts = [
            "google.com".to_string(),
            ".google.".to_string(),
            "gstatic.com".to_string(),
        ];
        assert!(is_serp_internal_host("https://www.google.com/foo", &hosts));
        assert!(is_serp_internal_host("https://ssl.gstatic.com/x", &hosts));
        assert!(
            is_serp_internal_host("https://policies.google.de/", &hosts),
            ".google. substring"
        );
        assert!(!is_serp_internal_host("https://example.com/", &hosts));
        assert!(
            !is_serp_internal_host("https://notgoogle.com/", &hosts),
            "suffix, not substring"
        );
        // Empty list → nothing filtered (structural is a general format).
        assert!(!is_serp_internal_host("https://www.google.com/", &[]));
    }

    #[test]
    fn build_query_url_interpolates_and_searxng_requires_base() {
        let reg = built_in();
        assert_eq!(
            build_query_url(reg.get("duckduckgo").unwrap(), "rust lang", 10, None).unwrap(),
            "https://html.duckduckgo.com/html/?q=rust+lang"
        );
        assert_eq!(
            build_query_url(reg.get("google").unwrap(), "rust", 5, None).unwrap(),
            "https://www.google.com/search?q=rust&source=hp"
        );
        assert_eq!(
            build_query_url(
                reg.get("searxng").unwrap(),
                "rust",
                10,
                Some("http://localhost:8888/")
            )
            .unwrap(),
            "http://localhost:8888/search?q=rust&format=json"
        );
        // `{base}` present but no base supplied → error.
        assert!(build_query_url(reg.get("searxng").unwrap(), "rust", 10, None).is_err());
    }

    // The bundled default JSON must deserialize + carry all five engines, each
    // valid + dated — a malformed default fails the gate here.
    #[test]
    fn bundled_strategies_parse_validate_and_cover_five_engines() {
        // Deserializes as a whole (a syntax/shape error would fail here).
        let all: Vec<Strategy> =
            serde_json::from_str(BUNDLED_STRATEGIES_JSON).expect("bundled JSON should deserialize");
        assert_eq!(all.len(), 5, "expected 5 bundled engines");
        let reg = built_in();
        for engine in ["duckduckgo", "bing", "google", "searxng", "baidu"] {
            let s = reg
                .get(engine)
                .unwrap_or_else(|| panic!("bundled default missing '{engine}'"));
            s.validate()
                .unwrap_or_else(|e| panic!("bundled '{engine}' invalid: {e}"));
            assert!(!s.version.is_empty(), "'{engine}' needs a version date");
            assert!(s.query_url.contains("{query}"));
        }
    }

    // An unknown engine (no override, not in user-dir/built-in) resolves to a
    // helpful error naming the load tool.
    #[test]
    fn resolve_unknown_engine_errors() {
        let s = Session::new();
        let e = resolve_strategy(&s, "bogus").unwrap_err();
        assert!(e.contains("unknown engine 'bogus'"), "{e}");
        assert!(e.contains("web_search_load_strategy"), "{e}");
    }

    // `web_search_load_strategy` override wins over the built-in; `web_search_reset_strategy`
    // restores it.
    #[tokio::test]
    async fn load_strategy_overrides_builtin_then_reset_restores() {
        let mut s = Session::new();
        // Default: duckduckgo resolves to the built-in.
        assert_eq!(resolve_strategy(&s, "duckduckgo").unwrap().1, "built-in");
        // Load a session override for the same engine id.
        let r = call_tool(
            &mut s,
            "web_search_load_strategy",
            &json!({ "strategy": {
                "engine": "duckduckgo",
                "version": "2099-01-01",
                "query_url": "https://override.test/?q={query}",
                "format": "html",
                "result_container": ".r",
                "title": "a",
                "link": "a"
            }}),
        )
        .await
        .unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["version"], "2099-01-01");
        // Now the override wins.
        let (strat, source) = resolve_strategy(&s, "duckduckgo").unwrap();
        assert_eq!(source, "custom");
        assert_eq!(strat.version, "2099-01-01");
        // Reset drops it → back to built-in.
        let dropped = call_tool(
            &mut s,
            "web_search_reset_strategy",
            &json!({ "engine": "duckduckgo" }),
        )
        .await
        .unwrap();
        assert_eq!(dropped["dropped"], true);
        assert_eq!(resolve_strategy(&s, "duckduckgo").unwrap().1, "built-in");
    }

    // Loading an invalid strategy (missing the required html selectors) is rejected.
    #[tokio::test]
    async fn load_strategy_validates_required_keys() {
        let mut s = Session::new();
        let bad = call_tool(
            &mut s,
            "web_search_load_strategy",
            &json!({ "strategy": {
                "engine": "x",
                "query_url": "https://x/?q={query}",
                "format": "html"
            }}),
        )
        .await;
        assert!(bad.is_err(), "missing selectors should be rejected");
        // A query_url without {query} is rejected too.
        let bad2 = call_tool(
            &mut s,
            "web_search_load_strategy",
            &json!({ "strategy": {
                "engine": "x",
                "query_url": "https://x/search",
                "format": "json",
                "json_path": { "results": "r", "title": "t", "url": "u" }
            }}),
        )
        .await;
        assert!(
            bad2.is_err(),
            "query_url missing {{query}} should be rejected"
        );
    }

    // `web_search_strategies` lists all active strategies with their source; a session
    // override flips that engine's source to "custom".
    #[tokio::test]
    async fn search_strategies_lists_sources() {
        let mut s = Session::new();
        let list = call_tool(&mut s, "web_search_strategies", &json!({}))
            .await
            .unwrap();
        let arr = list.as_array().unwrap();
        let engines: Vec<&str> = arr.iter().map(|e| e["engine"].as_str().unwrap()).collect();
        for e in ["duckduckgo", "bing", "google", "searxng", "baidu"] {
            assert!(engines.contains(&e), "missing '{e}' in listing");
        }
        // All built-in by default.
        assert!(arr.iter().all(|e| e["source"] == "built-in"));
        // After an override, that engine reports "custom".
        call_tool(
            &mut s,
            "web_search_load_strategy",
            &json!({ "strategy": {
                "engine": "google",
                "version": "2099-01-01",
                "query_url": "https://x/?q={query}",
                "format": "html",
                "result_container": ".r", "title": "a", "link": "a"
            }}),
        )
        .await
        .unwrap();
        let list = call_tool(&mut s, "web_search_strategies", &json!({}))
            .await
            .unwrap();
        let google = list
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["engine"] == "google")
            .unwrap();
        assert_eq!(google["source"], "custom");
        assert_eq!(google["version"], "2099-01-01");
    }

    // `web_search_set_engine` stores a session default that `web_search` uses when a
    // call omits `engine`; an explicit `engine` arg still overrides it. Unknown → error.
    #[tokio::test]
    async fn set_engine_sets_session_default_and_arg_overrides() {
        let mut s = Session::new();
        // No default yet → falls through to duckduckgo.
        assert_eq!(pick_search_engine(&s, &json!({})), "duckduckgo");
        // Set a session default.
        let r = call_tool(
            &mut s,
            "web_search_set_engine",
            &json!({ "engine": "bing" }),
        )
        .await
        .unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["engine"], "bing");
        // A no-engine call now uses the stored default.
        assert_eq!(pick_search_engine(&s, &json!({})), "bing");
        // An explicit engine arg still wins.
        assert_eq!(
            pick_search_engine(&s, &json!({ "engine": "google" })),
            "google"
        );
        // Unknown engine → the registry's "unknown engine" error; default unchanged.
        let bad = call_tool(
            &mut s,
            "web_search_set_engine",
            &json!({ "engine": "bogus" }),
        )
        .await;
        assert!(bad.unwrap_err().contains("unknown engine 'bogus'"));
        assert_eq!(pick_search_engine(&s, &json!({})), "bing");
    }

    // The interpreter honors a runtime-loaded strategy end to end (parse only).
    #[test]
    fn interpreter_drives_a_loaded_strategy() {
        let g = strat(
            r#"{
              "engine":"g","version":"t",
              "query_url":"https://g/search?q={query}&num={limit}",
              "format":"html","result_container":"div.g",
              "title":"h3","link":"a[href]","link_redirect_param":"q","snippet":".VwiC3b"
            }"#,
        );
        assert_eq!(
            build_query_url(&g, "a b", 3, None).unwrap(),
            "https://g/search?q=a+b&num=3"
        );
        let r = parse_serp(&g, GOOGLE_HTML, 10);
        assert_eq!(r[0].title, "Google One");
        assert_eq!(r[0].url, "https://example.com/g1");
    }

    #[tokio::test]
    async fn run_playwright_script_over_loaded_page() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<main><h1>Widget</h1><button data-test-id='go'>Add</button>\
             <input id='q' value='hi'><p class='d'>nice widget</p></main>",
        );
        // A Playwright-style script: locators + getByTestId(config) + expect, no browser.
        let r = call_tool(
            &mut s,
            "run_playwright",
            &json!({
                "testIdAttribute": "data-test-id",
                "script": "\
                    await expect(page.locator('h1')).toHaveText('Widget');\n\
                    await expect(page.getByTestId('go')).toHaveCount(1);\n\
                    await expect(page.locator('.d')).toContainText('widget');\n\
                    await page.fill('#q', 'rust');\n\
                    await expect(page.locator('#q')).toHaveValue('rust');\n\
                    await expect(page.locator('button')).not.toHaveCount(5);\n\
                    expect(2 + 2).toBe(4);"
            }),
        )
        .await
        .unwrap();
        assert_eq!(r["ok"], true, "script should pass: {r}");

        // A failing assertion surfaces ok:false + the message (not a hard error).
        let bad = call_tool(
            &mut s,
            "run_playwright",
            &json!({ "script": "await expect(page.locator('h1')).toHaveText('Nope');" }),
        )
        .await
        .unwrap();
        assert_eq!(bad["ok"], false, "{bad}");
        assert!(
            bad["error"].as_str().unwrap().contains("expected text"),
            "{bad}"
        );

        // test() blocks are collected + run.
        let suite = call_tool(
            &mut s,
            "run_playwright",
            &json!({ "script": "test('h1 ok', async ({ page, expect }) => { await expect(page.locator('h1')).toHaveText('Widget'); });" }),
        )
        .await
        .unwrap();
        assert_eq!(suite["ok"], true, "{suite}");
        assert_eq!(suite["ran"][0], "h1 ok", "{suite}");
    }

    // A src list with an unresolvable ref ("" → url::resolve None) and a reachable
    // URL whose connection refuses (port 1) exercises both `continue` arms of
    // fetch_font_face and the all-URLs-failed `None` return — paths the
    // screenshot_web_fonts fixture never hits because its 404 misses return Ok(empty).
    #[tokio::test(flavor = "current_thread")]
    async fn fetch_font_face_skips_unresolvable_and_refused_urls() {
        let mut session = Session::new();
        session.url = "https://font-test.local/".into();
        let source = turbo_surf_render::WebFontSource {
            family: "Ghost".into(),
            weight: 400,
            italic: false,
            urls: vec!["".into(), "http://127.0.0.1:1/dead.woff2".into()],
            unicode_range: vec![],
        };
        let face = session
            .fetch_font_face("https://font-test.local/", &source)
            .await;
        assert!(face.is_none());
    }

    // Driving a text-measuring layout through the installed render hook executes
    // the measure_fn closure body ensure_render_hooks installs (the raster-backed
    // measure call); other mcp tests load pages but don't force text metrics.
    #[test]
    fn installed_measure_fn_closure_runs_on_a_text_measuring_layout() {
        initialize_render_hooks();
        let width = turbo_surf_render::run_with_dom(
            "<body><p id=t style='font:20px sans-serif'>probe</p></body>",
            "document.getElementById('t').offsetWidth",
        )
        .unwrap();
        let _ = width;
    }

    // Lock the measure_text_hook contract directly (the render isolate's measure
    // path goes through a Box<dyn Fn> indirection tarpaulin can't attribute, so a
    // pure-function call keeps the two lines of this hook on a test path).
    #[test]
    fn measure_text_hook_returns_raster_measurements_as_f64() {
        initialize_render_hooks();
        let (w, h) = measure_text_hook("probe", "sans-serif", 20.0);
        assert!(w > 0.0 && h > 0.0, "measure {w}x{h} should be non-zero");
    }

    // ===== compact tool profile + guidance (#552) =====

    #[tokio::test]
    async fn initialize_advertises_version_guidance_and_resources() {
        let mut s = Session::new();
        let init = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        )
        .await
        .unwrap();
        // No override → the launch-time default (Full in the test environment).
        assert_eq!(s.profile, tool_profile::Profile::Full);
        let result = &init["result"];
        assert!(result["capabilities"]["resources"].is_object());
        let instructions = result["instructions"].as_str().unwrap();
        assert!(instructions.contains(VERSION));
        assert!(instructions.contains(tool_profile::WORKFLOW_URI));
    }

    #[tokio::test]
    async fn initialize_honors_a_client_compact_profile_override() {
        let mut s = Session::new();
        let init = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"capabilities":{"experimental":{"toolProfile":"compact"}}}}),
        )
        .await
        .unwrap();
        assert_eq!(s.profile, tool_profile::Profile::Compact);
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("compact"));
        // tools/list now returns only the curated subset, strictly smaller.
        let list = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .await
        .unwrap();
        let compact_len = list["result"]["tools"].as_array().unwrap().len();
        assert_eq!(compact_len, tool_profile::COMPACT_TOOLS.len());
        // A full-profile-only tool stays callable despite being hidden.
        assert!(!list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "eval_js"));
        assert!(is_listed_tool("eval_js"));
    }

    #[tokio::test]
    async fn resources_list_and_read_serve_the_workflow_on_demand() {
        let mut s = Session::new();
        let list = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":1,"method":"resources/list"}),
        )
        .await
        .unwrap();
        assert_eq!(
            list["result"]["resources"][0]["uri"],
            tool_profile::WORKFLOW_URI
        );
        let read = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":2,"method":"resources/read",
                "params":{"uri":tool_profile::WORKFLOW_URI}}),
        )
        .await
        .unwrap();
        assert!(read["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains(VERSION));
        // An unknown uri is an INVALID_PARAMS error, not a panic or empty read.
        let bad = handle(
            &mut s,
            &json!({"jsonrpc":"2.0","id":3,"method":"resources/read",
                "params":{"uri":"turbo-surf://nope"}}),
        )
        .await
        .unwrap();
        assert_eq!(bad["error"]["code"], INVALID_PARAMS);
    }
    // ===== end compact tool profile (#552) =====
}

#[cfg(test)]
mod storage_response_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn read_fixture_request(reader: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
        const LIMIT: usize = 64 * 1024;
        let mut bytes = Vec::new();
        let mut chunk = [0; 2048];
        let head_end = loop {
            if let Some(at) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                break at + 4;
            }
            assert!(
                bytes.len() < LIMIT,
                "fixture request headers exceeded limit"
            );
            let size = reader.read(&mut chunk).await.unwrap();
            assert_ne!(size, 0, "fixture request ended inside headers");
            bytes.extend_from_slice(&chunk[..size]);
        };
        let length = String::from_utf8_lossy(&bytes[..head_end])
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
        assert!(length <= LIMIT, "fixture request body exceeded limit");
        while bytes.len() < head_end + length {
            let size = reader.read(&mut chunk).await.unwrap();
            assert_ne!(size, 0, "fixture request ended inside body");
            bytes.extend_from_slice(&chunk[..size]);
        }
        bytes
    }

    #[tokio::test(flavor = "current_thread")]
    async fn fixture_request_reader_collects_fragmented_headers_and_body() {
        let (mut write, mut read) = tokio::io::duplex(8);
        let producer = tokio::spawn(async move {
            for piece in [
                b"POST /sensor HTTP/1.1\r\nContent-Len".as_slice(),
                b"gth: 4\r\nSec-Fetch-Dest: empty\r\nCookie: legacy=kept\r\n\r",
                b"\nbo",
                b"dy",
            ] {
                write.write_all(piece).await.unwrap();
                tokio::task::yield_now().await;
            }
        });
        let request = read_fixture_request(&mut read).await;
        producer.await.unwrap();
        assert_eq!(request, b"POST /sensor HTTP/1.1\r\nContent-Length: 4\r\nSec-Fetch-Dest: empty\r\nCookie: legacy=kept\r\n\r\nbody");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_legacy_resource_callers_apply_storage_effects_and_request_context() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let wire = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = wire.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let received = received.clone();
                tokio::spawn(async move {
                    let bytes = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        read_fixture_request(&mut socket),
                    )
                    .await
                    .unwrap();
                    let head_end = bytes
                        .windows(4)
                        .position(|part| part == b"\r\n\r\n")
                        .unwrap()
                        + 4;
                    let request = String::from_utf8_lossy(&bytes[..head_end]);
                    let first = request.lines().next().unwrap().to_string();
                    let headers = request
                        .lines()
                        .skip(1)
                        .filter_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            Some((name.to_ascii_lowercase(), value.trim().to_string()))
                        })
                        .collect::<BTreeMap<_, _>>();
                    received.lock().unwrap().push((first.clone(), headers));
                    let redirect = first.starts_with("GET /classic ");
                    let headers = if redirect {
                        "Location: /final.js\r\n"
                    } else {
                        ""
                    };
                    let status = if redirect { 302 } else { 200 };
                    let body = if redirect {
                        ""
                    } else {
                        "globalThis.__legacyResponse=true;"
                    };
                    socket.write_all(format!("HTTP/1.1 {status} OK\r\n{headers}Clear-Site-Data: \"storage\"\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                });
            }
        });
        let mut outcomes = Vec::new();
        for kind in ["body", "style", "classic", "sensor"] {
            let mut session = Session::new();
            let base = format!("{origin}/{kind}");
            session.url = base.clone();
            session.jar.add("legacy", "kept", "127.0.0.1", "/", None);
            session.render_script("<body><script>localStorage.setItem('stored','before');sessionStorage.setItem('stored','before');</script>", &base, "").await.unwrap();
            match kind {
                "body" => {
                    session.fetch_body(&base).await.unwrap();
                }
                "style" => {
                    session
                        .fetch_resource_body(&base, Destination::Style)
                        .await
                        .unwrap();
                }
                "classic" => {
                    session.tree = Some(Tree::parse("<script src='/classic'></script>"));
                    let script = session.page_script().await;
                    assert!(
                        script.contains(&format!("//# sourceURL={origin}/final.js")),
                        "{script}"
                    );
                }
                "sensor" => {
                    assert!(session.test_sensor("offline-control").await);
                }
                _ => unreachable!(),
            }
            let html = session.render_script("<body><script>document.body.setAttribute('data-local',String(localStorage.getItem('stored')));document.body.setAttribute('data-session',String(sessionStorage.getItem('stored')));</script>", &base, "").await.unwrap();
            outcomes.push((
                kind,
                html.contains("data-local=\"null\""),
                html.contains("data-session=\"null\""),
            ));
        }
        server.abort();
        assert_eq!(
            outcomes,
            vec![
                ("body", true, true),
                ("style", true, true),
                ("classic", true, true),
                ("sensor", true, true)
            ]
        );
        let wire = wire.lock().unwrap();
        assert_eq!(wire.len(), 6);
        for ((line, headers), (destination, mode)) in wire.iter().zip([
            ("empty", "cors"),
            ("style", "no-cors"),
            ("script", "no-cors"),
            ("script", "no-cors"),
            ("empty", "cors"),
            ("document", "navigate"),
        ]) {
            assert_eq!(headers["sec-fetch-dest"], destination, "{line}");
            assert_eq!(headers["sec-fetch-mode"], mode, "{line}");
            assert!(headers["cookie"].contains("legacy=kept"), "{line}");
        }
        assert!(wire[4].0.starts_with("POST /sensor "));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_navigation_storage_effects_apply_before_the_next_document_script() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut bytes = [0; 8192];
                    let read = stream.read(&mut bytes).await.unwrap();
                    let request = String::from_utf8_lossy(&bytes[..read]);
                    let seed = request.starts_with("GET /seed ");
                    let clearing = request.starts_with("GET /clear ");
                    let script = if seed {
                        "localStorage.setItem('stored','before');sessionStorage.setItem('stored','before');"
                    } else {
                        ""
                    };
                    let html=format!("<!doctype html><body><script>{script}document.body.setAttribute('data-local',String(localStorage.getItem('stored')));document.body.setAttribute('data-session',String(sessionStorage.getItem('stored')));</script>");
                    let headers = if clearing {
                        "Clear-Site-Data: \"storage\"\r\n"
                    } else {
                        ""
                    };
                    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{html}",html.len()).as_bytes()).await.unwrap();
                });
            }
        });
        let mut session = Session::new();
        session.mode = "js".into();
        session.goto(&format!("{origin}/seed")).await.unwrap();
        assert!(serialize_doc(session.tree().unwrap()).contains("data-local=\"before\""));
        session.goto(&format!("{origin}/clear")).await.unwrap();
        let cleared = serialize_doc(session.tree().unwrap());
        assert!(cleared.contains("data-local=\"null\""), "{cleared}");
        assert!(cleared.contains("data-session=\"null\""), "{cleared}");
        session.goto(&format!("{origin}/read")).await.unwrap();
        let read = serialize_doc(session.tree().unwrap());
        assert!(read.contains("data-local=\"null\""), "{read}");
        assert!(read.contains("data-session=\"null\""), "{read}");
        server.abort();
    }
}

#[cfg(test)]
mod session_tool_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // A 2x2 opaque red PNG (8-bit RGB).
    const RED_PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2,
        0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0,
        68, 12, 16, 10, 0, 31, 238, 3, 253, 139, 95, 20, 212, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
        96, 130,
    ];

    const HOME: &str = "<html><head><title>Home</title>\
        <link rel=stylesheet href='/site.css'><link rel=stylesheet href='/missing.css'></head>\
        <body style='margin:0'>\
        <img src='/red.png' style='position:absolute;left:0;top:0;width:20px;height:20px'>\
        <div class=bg style='position:absolute;left:0;top:20px;width:20px;height:20px'></div>\
        <form id=f action='/search' method=get>\
        <input name=q value=cats><select name=s><option value=a>A</option>\
        <option value=b>B</option></select></form>\
        <form id=p action='/post' method=post><input name=x value=1></form></body></html>";

    fn route(path: &str) -> (&'static str, &'static str, Vec<u8>) {
        match path {
            "/" => ("200 OK", "text/html", HOME.as_bytes().to_vec()),
            "/site.css" => (
                "200 OK",
                "text/css",
                b"body{background:rgb(0,0,255)} .bg{background-image:url(/red.png)}".to_vec(),
            ),
            "/red.png" => ("200 OK", "image/png", RED_PNG.to_vec()),
            "/robots.txt" => (
                "200 OK",
                "text/plain",
                b"User-agent: *\nDisallow: /private\n".to_vec(),
            ),
            "/bad.json" => ("200 OK", "application/json", b"{nope".to_vec()),
            "/good.json" => ("200 OK", "application/json", b"{\"a\":[1,2]}".to_vec()),
            p if p.starts_with("/search") => (
                "200 OK",
                "text/html",
                format!("<title>Search</title><p id=q>{p}</p><a href='/'>home</a>").into_bytes(),
            ),
            "/post" => ("200 OK", "text/html", b"<title>Posted</title>".to_vec()),
            _ => (
                "404 Not Found",
                "text/html",
                b"<title>Missing</title>".to_vec(),
            ),
        }
    }

    async fn spawn_site() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (status, ty, body) = route(&path);
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.flush().await;
                });
            }
        });
        base
    }

    async fn call(s: &mut Session, name: &str, args: Value) -> Result<Value, String> {
        call_tool(s, name, &args).await
    }

    fn pixel(shot: &Value, x: u32, y: u32) -> [u8; 3] {
        let png = BASE64.decode(shot["base64"].as_str().unwrap()).unwrap();
        let img = turbo_dom_layout::image::decode_png_rgba(&png).unwrap();
        let at = ((y * img.width + x) * 4) as usize;
        [img.rgba[at], img.rgba[at + 1], img.rgba[at + 2]]
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn history_forms_and_network_tools_follow_the_session() {
        let base = spawn_site().await;
        let mut s = Session::new();
        assert_eq!(
            call(&mut s, "go_back", json!({})).await.unwrap_err(),
            "no back history"
        );
        assert_eq!(
            call(&mut s, "go_forward", json!({})).await.unwrap_err(),
            "no forward history"
        );
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        // select_option + submit (the first form when no selector is given).
        call(
            &mut s,
            "select_option",
            json!({ "selector": "select", "value": "b" }),
        )
        .await
        .unwrap();
        call(&mut s, "submit", json!({})).await.unwrap();
        assert_eq!(s.url, format!("{base}/search?q=cats&s=b"));
        assert_eq!(
            call(&mut s, "text_content", json!({ "selector": "#q" }))
                .await
                .unwrap(),
            json!("/search?q=cats&s=b")
        );
        // back → home, forward → search, reload keeps the URL.
        call(&mut s, "go_back", json!({})).await.unwrap();
        assert_eq!(s.url, format!("{base}/"));
        call(&mut s, "go_forward", json!({})).await.unwrap();
        assert_eq!(s.url, format!("{base}/search?q=cats&s=b"));
        call(&mut s, "reload", json!({})).await.unwrap();
        assert_eq!(s.url, format!("{base}/search?q=cats&s=b"));
        assert_eq!(
            call(&mut s, "text", json!({})).await.unwrap(),
            json!("/search?q=cats&s=b\nhome")
        );
        // A selected POST form.
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        call(&mut s, "submit", json!({ "selector": "#p" }))
            .await
            .unwrap();
        assert_eq!(s.url, format!("{base}/post"));
        assert_eq!(
            call(&mut s, "submit", json!({ "selector": "#nope" }))
                .await
                .unwrap_err(),
            "no element matches #nope"
        );
        assert_eq!(
            call(&mut s, "submit", json!({})).await.unwrap_err(),
            "no form on page"
        );
        assert_eq!(
            call(
                &mut s,
                "select_option",
                json!({ "selector": "select", "value": "x" })
            )
            .await
            .unwrap_err(),
            "no element matches select"
        );

        // fetch_json / fetch_raw over the session client.
        assert_eq!(
            call(
                &mut s,
                "fetch_json",
                json!({ "url": format!("{base}/good.json") })
            )
            .await
            .unwrap(),
            json!({ "a": [1, 2] })
        );
        assert!(call(
            &mut s,
            "fetch_json",
            json!({ "url": format!("{base}/bad.json") })
        )
        .await
        .unwrap_err()
        .starts_with("invalid JSON: "));
        assert_eq!(
            call(&mut s, "fetch_json", json!({})).await.unwrap_err(),
            "fetch_json: missing 'url'"
        );

        // robots_check: the explicit url, then the session url; UA from set_user_agent.
        assert_eq!(
            call(
                &mut s,
                "robots_check",
                json!({ "url": format!("{base}/private/x") })
            )
            .await
            .unwrap(),
            json!({ "url": format!("{base}/private/x"), "allowed": false })
        );
        call(&mut s, "set_user_agent", json!({ "value": "probe-bot" }))
            .await
            .unwrap();
        assert_eq!(
            call(&mut s, "robots_check", json!({})).await.unwrap(),
            json!({ "url": format!("{base}/post"), "allowed": true })
        );
        assert_eq!(
            call(&mut Session::new(), "robots_check", json!({}))
                .await
                .unwrap_err(),
            "robots_check: missing 'url'"
        );

        // set_cookie lands in the jar and get_cookies dumps it.
        call(
            &mut s,
            "set_cookie",
            json!({ "name": "sid", "value": "v1", "domain": ".127.0.0.1", "expires": 4102444800.0 }),
        )
        .await
        .unwrap();
        let cookies = call(&mut s, "get_cookies", json!({})).await.unwrap();
        let sid = cookies
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "sid")
            .unwrap();
        assert_eq!(sid["value"], "v1");
        assert_eq!(sid["domain"], "127.0.0.1");
        assert_eq!(sid["path"], "/");
        assert_eq!(
            call(&mut s, "set_cookie", json!({})).await.unwrap_err(),
            "set_cookie: missing 'name'"
        );

        // crawl + batch (bulk tools, fresh navigators).
        let crawl = call(
            &mut s,
            "crawl",
            json!({ "url": format!("{base}/search?z"), "maxPages": 2, "maxDepth": 1, "itemSelector": "p" }),
        )
        .await
        .unwrap();
        let pages = crawl.as_array().unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0]["url"], format!("{base}/search?z"));
        assert_eq!(pages[0]["title"], "Search");
        assert_eq!(pages[0]["items"], 1);
        assert_eq!(pages[1]["url"], format!("{base}/"));
        assert_eq!(pages[1]["title"], "Home");
        let crawl_start = call(
            &mut s,
            "crawl",
            json!({ "start": [format!("{base}/post"), 7], "maxPages": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(crawl_start[0]["title"], "Posted");
        assert_eq!(crawl_start.as_array().unwrap().len(), 1);
        let batch = call(
            &mut s,
            "batch",
            json!({ "urls": [format!("{base}/post"), "http://127.0.0.1:1/", 3], "concurrency": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(
            batch[0],
            json!({ "url": format!("{base}/post"), "status": 200, "title": "Posted" })
        );
        assert_eq!(batch[1]["url"], "http://127.0.0.1:1/");
        assert!(batch[1]["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(batch.as_array().unwrap().len(), 2);
        assert_eq!(
            call(&mut s, "batch", json!({})).await.unwrap_err(),
            "batch: missing 'urls' array"
        );
        assert_eq!(
            call(&mut s, "no_such_tool", json!({})).await.unwrap_err(),
            "unknown tool: no_such_tool"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn screenshot_fetches_linked_css_and_images_over_the_session() {
        let base = spawn_site().await;
        let mut s = Session::new();
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        assert_eq!(
            call(&mut s, "set_viewport", json!({ "width": 64, "height": 0 }))
                .await
                .unwrap(),
            json!({ "viewport": { "width": 64, "height": s.viewport.height } })
        );
        let shot = call(&mut s, "screenshot", json!({ "height": 48 }))
            .await
            .unwrap();
        assert_eq!(
            (shot["width"].as_u64(), shot["height"].as_u64()),
            (Some(64), Some(48))
        );
        assert_eq!(shot["mimeType"], "image/png");
        // The fetched <img> (red), the background-image from the linked sheet (red)
        // and the linked sheet's blue body background, sampled beside the <select>
        // (form controls paint since turbo-dom#239; Chrome 156 is blue there too).
        assert_eq!(pixel(&shot, 5, 5), [255, 0, 0]);
        assert_eq!(pixel(&shot, 5, 25), [255, 0, 0]);
        assert_eq!(pixel(&shot, 40, 30), [0, 0, 255]);
        // The quirks-mode first <form> keeps Chrome's 1em block-end margin, so the second
        // form starts at y=56 and y=45 is still body background (Chrome 156: forms at y=0
        // and y=56; turbo-surf#132, fixed by turbo-dom#282).
        assert_eq!(pixel(&shot, 40, 45), [0, 0, 255]);
        assert!(s.requests.iter().any(|r| r.ends_with("/red.png")));
        // Without external CSS or images: white canvas, nothing fetched.
        s.requests.clear();
        let bare = call(
            &mut s,
            "screenshot",
            json!({ "height": 48, "external_css": false, "images": false }),
        )
        .await
        .unwrap();
        assert_eq!(pixel(&bare, 40, 30), [255, 255, 255]);
        // The unfetched <img> paints its placeholder, never the image's red.
        assert_ne!(pixel(&bare, 5, 5), [255, 0, 0]);
        assert_ne!(pixel(&bare, 5, 25), [255, 0, 0]);
        assert!(s.requests.is_empty(), "{:?}", s.requests);
        let svg = call(
            &mut s,
            "screenshot",
            json!({ "format": "svg", "height": 30, "images": false }),
        )
        .await
        .unwrap();
        assert_eq!(svg["mimeType"], "image/svg+xml");
        assert_eq!(svg["height"], 30);
        assert!(svg["svg"].as_str().unwrap().starts_with("<svg"));
        assert_eq!(
            call(&mut s, "screenshot", json!({ "format": "gif" }))
                .await
                .unwrap_err(),
            "screenshot: unknown format 'gif' (png|svg)"
        );
        assert_eq!(
            call(&mut s, "screenshot", json!({ "snapshot": 3 }))
                .await
                .unwrap_err(),
            "screenshot: snapshot 3 out of range (have 0)"
        );
        // inject_js keeps the hydrated DOM as a history snapshot.
        call(
            &mut s,
            "inject_js",
            json!({ "script": "document.title='Injected'" }),
        )
        .await
        .unwrap();
        assert_eq!(s.dom_history.len(), 1);
        let latest = call(&mut s, "latest_dom", json!({})).await.unwrap();
        assert!(
            latest.as_str().unwrap().contains("<title>Injected</title>"),
            "{latest}"
        );
        assert!(call(
            &mut s,
            "screenshot",
            json!({ "snapshot": 0, "images": false, "external_css": false })
        )
        .await
        .is_ok());
        assert_eq!(png_dims(b"short"), None);
        assert_eq!(svg_height("<svg width=\"3\">"), None);
        assert_eq!(svg_height("<svg height=\"x\">"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stealth_status_and_fingerprint_overrides() {
        let mut s = Session::new();
        let blank = call(&mut s, "stealth_status", json!({})).await.unwrap();
        assert_eq!(blank["solver"], Value::Null);
        assert_eq!(blank["poolSize"], json!(fingerprint::pool_size()));
        assert_eq!(blank["renderFingerprintOverrides"], json!({}));
        let p = s.profile_for("about:blank");
        assert_eq!(blank["profile"]["userAgent"], json!(p.user_agent));
        assert_eq!(blank["profile"]["chromeMajor"], json!(p.chrome_major));
        assert_eq!(
            call(
                &mut s,
                "set_fingerprint",
                json!({ "overrides": { "hardwareConcurrency": 6 } })
            )
            .await
            .unwrap(),
            json!({ "ok": true, "fingerprint": { "hardwareConcurrency": 6 } })
        );
        s.load("https://shop.test/", "<p>x</p>");
        let st = call(&mut s, "stealth_status", json!({})).await.unwrap();
        assert_eq!(
            st["renderFingerprintOverrides"],
            json!({ "hardwareConcurrency": 6 })
        );
        assert_eq!(
            st["profile"]["userAgent"],
            json!(s.profile_for("https://shop.test/").user_agent)
        );
        call(&mut s, "set_fingerprint", json!({ "overrides": null }))
            .await
            .unwrap();
        assert_eq!(s.fingerprint, "{}");
        turbo_surf_render::set_fingerprint("{}");
    }

    // A sensor-gated page: GET without the clearance cookie serves the gate (with the
    // Akamai script), the sensor POST sets the cookie, and GET with it is the real page.
    async fn spawn_akamai_site() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = req.lines().next().unwrap_or("").to_string();
                let (head, body) = if line.starts_with("GET /ak.js") {
                    (
                        "Content-Type: application/javascript".to_string(),
                        "var bmak={sensor_data:1};navigator.webdriver;".to_string(),
                    )
                } else if line.starts_with("GET /other.js") {
                    (
                        "Content-Type: application/javascript".to_string(),
                        "var x=1;".to_string(),
                    )
                } else if line.starts_with("POST /") {
                    ("Set-Cookie: ak_ok=1; Path=/".to_string(), "{}".to_string())
                } else if req.contains("ak_ok=1") {
                    (
                        "Content-Type: text/html".to_string(),
                        "<title>Shop</title>".to_string(),
                    )
                } else {
                    (
                        "Content-Type: text/html".to_string(),
                        "<title>Wall</title><script src='/other.js'></script><script src='/ak.js'></script>".to_string(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\n{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        base
    }

    // Serializes the tests that point TURBO_SURF_SENSOR_DIR somewhere.
    static SENSOR_DIR_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test(flavor = "current_thread")]
    async fn analyze_akamai_builds_candidates_and_retry_keeps_the_accepted_one() {
        let _env = SENSOR_DIR_ENV.lock().await;
        let base = spawn_akamai_site().await;
        let dir = std::env::temp_dir().join(format!("surf-sensors-{}", std::process::id()));
        std::env::set_var("TURBO_SURF_SENSOR_DIR", &dir);
        let mut s = Session::new();
        assert_eq!(
            call(&mut s, "analyze_akamai", json!({})).await.unwrap_err(),
            "no Akamai script found on the current page"
        );
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        let script = "var bmak={sensor_data:1};navigator.webdriver;";
        let dry = call(&mut s, "analyze_akamai", json!({})).await.unwrap();
        assert_eq!(dry["scriptUrl"], format!("{base}/ak.js"));
        assert_eq!(dry["scriptBytes"], script.len());
        assert_eq!(dry["scriptHash"], format!("{:016x}", fnv_hex(script)));
        assert_eq!(dry["retried"], false);
        assert_eq!(dry["accepted"], Value::Null);
        let versions = turbo_surf_core::akamai::SensorVersion::all();
        assert_eq!(dry["candidates"].as_array().unwrap().len(), versions.len());
        assert!(dry["candidates"][0].get("accepted").is_none());

        let hot = call(&mut s, "analyze_akamai", json!({ "retry": true }))
            .await
            .unwrap();
        let first = format!("{:?}", versions[0]);
        assert_eq!(hot["candidates"][0]["accepted"], true);
        let saved = format!(
            "{}/{}-{first}.json",
            dir.display(),
            dry["scriptHash"].as_str().unwrap()
        );
        assert_eq!(
            hot["accepted"],
            json!({ "version": first, "savedTo": saved })
        );
        // Only the first accepted candidate is tested.
        if versions.len() > 1 {
            assert!(hot["candidates"][1].get("accepted").is_none());
        }
        let blob: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert_eq!(blob["pageUrl"], format!("{base}/"));
        assert_eq!(blob["sensor_data"], hot["candidates"][0]["sensor_data"]);
        assert_eq!(s.jar.cookie_header(&format!("{base}/"), 0.0), "ak_ok=1");
        std::env::remove_var("TURBO_SURF_SENSOR_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn probe_reports_what_the_page_scripts_read() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<body><script>navigator.userAgent; navigator.notAThing;</script></body>",
        );
        let report = call(&mut s, "probe", json!({})).await.unwrap();
        let accesses = report["accesses"].to_string();
        assert!(accesses.contains("userAgent"), "{report}");
        assert!(
            report["shim_needed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "navigator.notAThing"),
            "{report}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn fetch_markdown_tools_and_run_playwright_navigate_first() {
        let base = spawn_site().await;
        let mut s = Session::new();
        let one = call(
            &mut s,
            "fetch_markdown",
            json!({ "url": format!("{base}/search?m"), "links": true, "mode": "no-js" }),
        )
        .await
        .unwrap();
        assert_eq!(s.mode, "no-js");
        assert_eq!(one["title"], "Search");
        assert_eq!(one["markdown"], "/search?m\n\nhome");
        assert_eq!(one["links"], json!([format!("{base}/")]));
        let plain = call(
            &mut s,
            "fetch_markdown",
            json!({ "url": format!("{base}/post") }),
        )
        .await
        .unwrap();
        assert!(plain.get("links").is_none());
        assert_eq!(
            call(&mut s, "fetch_markdown", json!({})).await.unwrap_err(),
            "fetch_markdown: missing 'url'"
        );
        let many = call(
            &mut s,
            "fetch_markdown_batch",
            json!({ "urls": [format!("{base}/search?b"), "http://127.0.0.1:1/x"], "links": true, "concurrency": 0 }),
        )
        .await
        .unwrap();
        assert_eq!(many[0]["url"], format!("{base}/search?b"));
        assert_eq!(many[0]["status"], 200);
        assert_eq!(many[0]["title"], "Search");
        assert_eq!(many[0]["links"], json!([format!("{base}/")]));
        assert_eq!(many[1]["url"], "http://127.0.0.1:1/x");
        assert!(many[1]["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(
            call(&mut s, "fetch_markdown_batch", json!({}))
                .await
                .unwrap_err(),
            "fetch_markdown_batch: missing 'urls' array"
        );
        // run_playwright navigates to `url` first, then runs the script on that page.
        let run = call(
            &mut s,
            "run_playwright",
            json!({ "url": format!("{base}/post"), "script": "console.log(document.title)" }),
        )
        .await
        .unwrap();
        assert_eq!(run["ok"], true, "{run}");
        assert_eq!(s.url, format!("{base}/post"));
        assert_eq!(
            call(&mut s, "run_playwright", json!({})).await.unwrap_err(),
            "run_playwright: missing 'script'"
        );
    }

    #[test]
    fn strategy_validation_names_each_missing_piece() {
        let mut s = Session::new();
        let load = |s: &mut Session, strategy: Value| {
            tool_search_load_strategy(s, &json!({ "strategy": strategy })).unwrap_err()
        };
        assert_eq!(
            load(&mut s, json!({ "engine": " ", "query_url": "{query}" })),
            "web_search_load_strategy: 'engine' must be non-empty"
        );
        assert_eq!(
            load(
                &mut s,
                json!({ "engine": "e", "query_url": "https://e.test/" })
            ),
            "web_search_load_strategy: 'query_url' must contain '{query}'"
        );
        assert_eq!(
            load(&mut s, json!({ "engine": "e", "query_url": "{query}" })),
            "web_search_load_strategy: format 'html' requires result_container/title/link"
        );
        assert_eq!(
            load(
                &mut s,
                json!({ "engine": "e", "query_url": "{query}", "format": "json" })
            ),
            "web_search_load_strategy: format 'json' requires 'json_path'"
        );
        assert_eq!(
            load(
                &mut s,
                json!({ "engine": "e", "query_url": "{query}", "format": "json",
                        "json_path": { "results": "r", "title": "", "url": "u" } })
            ),
            "web_search_load_strategy: 'json_path' needs results/title/url"
        );
        assert_eq!(
            load(
                &mut s,
                json!({ "engine": "e", "query_url": "{query}", "format": "xml" })
            ),
            "web_search_load_strategy: unknown format 'xml' (html|json|structural)"
        );
        assert!(load(&mut s, json!({ "engine": 1 }))
            .starts_with("web_search_load_strategy: invalid strategy ("));
        assert_eq!(
            tool_search_load_strategy(&mut s, &json!({})).unwrap_err(),
            "web_search_load_strategy: missing 'strategy' object"
        );
        assert_eq!(
            tool_search_load_strategy(
                &mut s,
                &json!({ "strategy": { "engine": "g2", "query_url": "{query}", "format": "structural" } })
            )
            .unwrap(),
            json!({ "engine": "g2", "version": "", "ok": true })
        );
    }

    // A Google-style consent wall on localhost: GET / without NID is the interstitial,
    // POST /save mints NID and 302s back, GET / with NID is the real page.
    async fn spawn_consent_site() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let page = base.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp = if req.starts_with("POST /save") {
                    format!("HTTP/1.1 302 Found\r\nSet-Cookie: NID=earned; Path=/\r\nLocation: {page}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                } else {
                    let body = if req.contains("NID=earned") {
                        "<title>Real</title>".to_string()
                    } else {
                        format!("<title>Before you continue to Google</title><form action=\"/save\" method=\"post\"><input name=\"set_aps\" value=\"true\"><input name=\"set_sc\" value=\"true\"><input name=\"continue\" value=\"{page}/\"></form>")
                    };
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test(flavor = "current_thread")]
    async fn consent_walls_are_handshaken_unless_bypass_is_off() {
        let base = spawn_consent_site().await;
        let mut raw = Session::new();
        assert_eq!(
            call(&mut raw, "set_bypass_consent", json!({ "enabled": false }))
                .await
                .unwrap(),
            json!({ "bypassConsent": false })
        );
        let walled = call(&mut raw, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        assert_eq!(walled["title"], "Before you continue to Google");
        let mut s = Session::new();
        let real = call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        assert_eq!(real["title"], "Real");
        assert_eq!(real["status"], 200);
        assert_eq!(s.jar.cookie_header(&format!("{base}/"), 0.0), "NID=earned");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_failing_or_idle_solver_leaves_the_fetched_page() {
        let base = spawn_site().await;
        let failing = Box::new(challenge::BrowserSolver::new(
            "cat >/dev/null; exit 1".into(),
        ));
        let mut s = Session::with_solver(failing);
        // Not a wall: the solver is never consulted.
        let page = call(&mut s, "goto", json!({ "url": format!("{base}/post") }))
            .await
            .unwrap();
        assert_eq!(page["title"], "Posted");
        assert_eq!(s.requests.len(), 1);
        assert_eq!(
            call(&mut s, "stealth_status", json!({})).await.unwrap()["solver"],
            "browser"
        );
        // A wall whose solve fails stays in place: no retry fetch, wall status kept.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wall = format!(
            "http://127.0.0.1:{}/",
            listener.local_addr().unwrap().port()
        );
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let body = "<title>Just a moment...</title><script src='/cdn-cgi/challenge-platform/h/b'></script>";
                let resp = format!("HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let out = call(&mut s, "goto", json!({ "url": wall })).await.unwrap();
        assert_eq!(
            (out["status"].as_u64(), out["title"].as_str()),
            (Some(403), Some("Just a moment..."))
        );
        assert_eq!(s.requests.len(), 2);
    }

    #[test]
    fn serp_diagnostics_name_cookies_flatten_bodies_and_pick_the_marker() {
        let cookie = |name: &str| -> EnidCookie {
            serde_json::from_value(json!({ "name": name, "value": "v" })).unwrap()
        };
        let cookies = vec![cookie("NID"), cookie("AEC")];
        assert_eq!(cookie_names(&cookies), "NID,AEC");
        assert_eq!(body_prefix("a\nb\rc"), "a b c");
        assert_eq!(body_prefix(&"x".repeat(200)).len(), 160);
        assert_eq!(serp_marker("<div id=\"rso\">"), "id=rso");
        assert_eq!(serp_marker("<h3>t</h3>"), "<h3>");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn web_search_runs_a_loaded_strategy_against_a_localhost_engine() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = tx.send(req.lines().next().unwrap_or("").to_string());
                // The third result is only added by the page's own script (js mode).
                let body = "<div class=r><a href='https://a.test/1'>One</a><p class=s>first</p></div>\
                    <div class=r><a href='https://a.test/2'>Two</a></div><div id=more></div>\
                    <script>document.getElementById('more').outerHTML=\"<div class=r><a href='https://a.test/3'>Three</a></div>\"</script>";
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let mut s = Session::new();
        let strategy = |engine: &str, mode: &str| {
            json!({ "strategy": { "engine": engine, "query_url": "{base}/s?q={query}&n={limit}", "mode": mode,
                "result_container": ".r", "title": "a", "link": "a", "snippet": ".s" } })
        };
        call(&mut s, "web_search_load_strategy", strategy("local", ""))
            .await
            .unwrap();
        let hits = call(
            &mut s,
            "web_search",
            json!({ "query": "rust lang", "engine": "local", "base": format!("{base}/"), "limit": 5 }),
        )
        .await
        .unwrap();
        assert_eq!(
            hits,
            json!([
                { "title": "One", "url": "https://a.test/1", "snippet": "first" },
                { "title": "Two", "url": "https://a.test/2" }
            ])
        );
        assert_eq!(rx.recv().await.unwrap(), "GET /s?q=rust+lang&n=5 HTTP/1.1");
        // js mode renders the SERP's own script before parsing; limit caps the results.
        call(
            &mut s,
            "web_search_load_strategy",
            strategy("localjs", "js"),
        )
        .await
        .unwrap();
        let rendered = call(
            &mut s,
            "web_search",
            json!({ "query": "q", "engine": "localjs", "base": base, "limit": 3 }),
        )
        .await
        .unwrap();
        assert_eq!(rendered.as_array().unwrap().len(), 3);
        assert_eq!(rendered[2]["title"], "Three");
        assert_eq!(
            call(
                &mut s,
                "web_search",
                json!({ "query": "q", "engine": "local" })
            )
            .await
            .unwrap_err(),
            "web_search: engine 'local' requires 'base'"
        );
        assert_eq!(
            call(&mut s, "web_search", json!({})).await.unwrap_err(),
            "web_search: missing 'query'"
        );
        // The page and history are untouched by a search.
        assert!(s.tree.is_none());
    }

    // turbo-surf#58: a real Akamai exchange. The gate sets the seed `_abck` (+ `bm_sz`),
    // the sensor POST answers with a cleared `_abck` (`~0~`), and only a request
    // carrying the cleared value gets the real page.
    async fn spawn_real_akamai_site() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = req.lines().next().unwrap_or("").to_string();
                let (status, head, body) = if line.starts_with("GET /ak.js") {
                    (
                        "200 OK",
                        "Content-Type: application/javascript".to_string(),
                        "var bmak={sensor_data:1};".to_string(),
                    )
                } else if line.starts_with("POST /") {
                    (
                        "201 Created",
                        "Set-Cookie: _abck=CLEARED~0~ok; Path=/".to_string(),
                        "{}".to_string(),
                    )
                } else if req.contains("_abck=CLEARED~0~ok") {
                    (
                        "200 OK",
                        "Content-Type: text/html".to_string(),
                        "<title>Shop</title>".to_string(),
                    )
                } else {
                    (
                        "403 Forbidden",
                        "Content-Type: text/html\r\nSet-Cookie: _abck=0~seed~-1~-1; Path=/\r\nSet-Cookie: bm_sz=s1; Path=/".to_string(),
                        "<title>Wall</title><script src='/ak.js'></script>".to_string(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\n{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test(flavor = "current_thread")]
    async fn analyze_akamai_retry_accepts_a_cleared_abck() {
        let _env = SENSOR_DIR_ENV.lock().await;
        let base = spawn_real_akamai_site().await;
        let dir = std::env::temp_dir().join(format!("surf-sensors58-{}", std::process::id()));
        std::env::set_var("TURBO_SURF_SENSOR_DIR", &dir);
        let mut s = Session::new();
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        let hot = call(&mut s, "analyze_akamai", json!({ "retry": true }))
            .await
            .unwrap();
        std::env::remove_var("TURBO_SURF_SENSOR_DIR");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hot["candidates"][0]["accepted"], true, "{hot}");
        assert_eq!(
            hot["accepted"]["version"],
            format!("{:?}", turbo_surf_core::akamai::SensorVersion::all()[0])
        );
        assert!(s
            .jar
            .cookie_header(&format!("{base}/"), 0.0)
            .contains("_abck=CLEARED~0~ok"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn analyze_akamai_retry_rejects_a_still_walled_page() {
        // The sensor POST yields nothing: the seed `_abck` stays and the page is still
        // the wall, so no candidate is accepted.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if req.starts_with("GET /ak.js") {
                    "var bmak=1;"
                } else {
                    "<title>Wall</title><script src='/ak.js'></script>"
                };
                let resp = format!("HTTP/1.1 200 OK\r\nSet-Cookie: _abck=0~seed~-1~-1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let mut s = Session::new();
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        let hot = call(&mut s, "analyze_akamai", json!({ "retry": true }))
            .await
            .unwrap();
        assert_eq!(hot["accepted"], Value::Null, "{hot}");
        for c in hot["candidates"].as_array().unwrap() {
            assert_eq!(c["accepted"], false);
        }
    }

    fn strategy_of(v: Value) -> Strategy {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn json_serps_follow_dotted_paths_and_skip_empty_urls() {
        let st = strategy_of(
            json!({ "engine": "j", "query_url": "{query}", "format": "json",
            "json_path": { "results": "data.hits", "title": "t", "url": "meta.u", "snippet": "s" } }),
        );
        let body = r#"{"data":{"hits":[
            {"t":"One","meta":{"u":"https://a.test/1"},"s":"first"},
            {"t":"NoUrl","meta":{"u":""}},
            {"meta":{"u":"https://a.test/3"},"s":""},
            {"t":"Four","meta":{"u":"https://a.test/4"}}]}}"#;
        let hits: Vec<Value> = parse_serp(&st, body, 2)
            .iter()
            .map(SearchResult::to_json)
            .collect();
        assert_eq!(
            hits,
            vec![
                json!({ "title": "One", "url": "https://a.test/1", "snippet": "first" }),
                json!({ "title": "", "url": "https://a.test/3" }),
            ]
        );
        assert!(parse_serp(&st, "not json", 5).is_empty());
        assert!(parse_serp(&st, r#"{"data":{"hits":{}}}"#, 5).is_empty());
        assert!(parse_serp(&st, r#"{"data":[]}"#, 5).is_empty());
        let no_path =
            strategy_of(json!({ "engine": "j", "query_url": "{query}", "format": "json" }));
        assert!(parse_serp(&no_path, body, 5).is_empty());
        assert_eq!(json_lookup(&json!({"a":{"b":1}}), "a.b"), Some(&json!(1)));
        assert_eq!(json_lookup(&json!({"a":1}), "a.b"), None);
    }

    #[test]
    fn redirect_wrappers_unwrap_their_target_parameter() {
        assert_eq!(
            decode_redirect(None, "https://x.test/").as_deref(),
            Some("https://x.test/")
        );
        assert_eq!(
            decode_redirect(Some("q"), "/url?q=https://a.test/p&sa=U").as_deref(),
            Some("https://a.test/p")
        );
        assert_eq!(
            decode_redirect(
                Some("uddg"),
                "//duckduckgo.com/l/?uddg=https%3A%2F%2Fb.test%2F"
            )
            .as_deref(),
            Some("https://b.test/")
        );
        // No wrapper parameter: the href stands; an unparsable href is dropped.
        assert_eq!(
            decode_redirect(Some("q"), "https://c.test/direct").as_deref(),
            Some("https://c.test/direct")
        );
        assert_eq!(decode_redirect(Some("q"), "http://[bad"), None);
    }

    #[test]
    fn user_strategy_dir_loads_only_valid_json_strategies() {
        // Initialise the process-wide registry first so this env change cannot leak
        // into it; then exercise the loader directly.
        let _ = static_registry();
        let dir = std::env::temp_dir().join(format!("surf-strategies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ok.json"),
            r#"{"engine":"mine","query_url":"https://m.test/?q={query}","format":"structural"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("blank.json"),
            r#"{"engine":" ","query_url":"{query}"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        std::fs::write(dir.join("notes.txt"), "{}").unwrap();
        std::fs::create_dir_all(dir.join("sub.json")).unwrap();
        std::env::set_var("TURBO_SURF_SEARCH_STRATEGIES", &dir);
        let loaded = load_user_dir();
        std::env::set_var("TURBO_SURF_SEARCH_STRATEGIES", "");
        let empty = load_user_dir();
        std::env::set_var("TURBO_SURF_SEARCH_STRATEGIES", dir.join("missing"));
        let missing = load_user_dir();
        std::env::remove_var("TURBO_SURF_SEARCH_STRATEGIES");
        let unset = load_user_dir();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(loaded.keys().collect::<Vec<_>>(), vec!["mine"]);
        assert_eq!(loaded["mine"].format, "structural");
        assert!(empty.is_empty() && missing.is_empty() && unset.is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn strategy_listing_reports_each_engines_winning_layer() {
        let mut s = Session::new();
        call(
            &mut s,
            "web_search_load_strategy",
            json!({ "strategy": { "engine": "bing", "version": "v9", "query_url": "{query}", "format": "structural" } }),
        )
        .await
        .unwrap();
        let list = call(&mut s, "web_search_strategies", json!({}))
            .await
            .unwrap();
        let by = |engine: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|e| e["engine"] == engine)
                .cloned()
                .unwrap()
        };
        assert_eq!(
            by("bing"),
            json!({ "engine": "bing", "version": "v9", "source": "custom", "format": "structural" })
        );
        assert_eq!(by("duckduckgo")["source"], "built-in");
        let engines: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["engine"].as_str().unwrap())
            .collect();
        let mut sorted = engines.clone();
        sorted.sort();
        assert_eq!(engines, sorted);
        // Set engine: unknown is an error, a known one becomes the session default.
        assert_eq!(
            call(&mut s, "web_search_set_engine", json!({ "engine": "nope" }))
                .await
                .unwrap_err(),
            "unknown engine 'nope' (load one with web_search_load_strategy)"
        );
        assert_eq!(
            call(&mut s, "web_search_set_engine", json!({ "engine": "bing" }))
                .await
                .unwrap(),
            json!({ "engine": "bing", "ok": true })
        );
        assert_eq!(pick_search_engine(&s, &json!({})), "bing");
        assert_eq!(pick_search_engine(&s, &json!({ "engine": "x" })), "x");
        assert_eq!(
            pick_search_engine(&Session::new(), &json!({})),
            "duckduckgo"
        );
        assert_eq!(
            call(
                &mut s,
                "web_search_reset_strategy",
                json!({ "engine": "bing" })
            )
            .await
            .unwrap(),
            json!({ "engine": "bing", "dropped": true })
        );
        assert_eq!(
            call(&mut s, "web_search_reset_strategy", json!({}))
                .await
                .unwrap(),
            json!({ "dropped": [] })
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn browser_sidecar_failures_are_explicit() {
        let fail = browser_fetch_serp_cmd(
            "https://e/",
            "node -e process.stdin.resume();process.stdout.write('boom');process.exitCode=3",
            None,
        )
        .await
        .unwrap_err();
        assert!(
            fail.starts_with("browser sidecar failed (exit status: 3): boom"),
            "{fail}"
        );
        let junk = browser_fetch_serp_cmd(
            "https://e/",
            "node -e process.stdin.resume();process.stdout.write('x')",
            None,
        )
        .await
        .unwrap_err();
        assert!(
            junk.starts_with("browser sidecar returned non-JSON: "),
            "{junk}"
        );
        let no_html = browser_fetch_serp_cmd(
            "https://e/",
            "node -e process.stdin.resume();process.stdout.write('{}')",
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(no_html, "browser sidecar response has no 'html'");
        assert_eq!(
            browser_fetch_serp_cmd("https://e/", "  ", None)
                .await
                .unwrap_err(),
            "TURBO_SURF_BROWSER_FETCH_CMD is empty"
        );
        assert!(
            browser_fetch_serp_cmd("https://e/", "/no/such/sidecar", None)
                .await
                .unwrap_err()
                .starts_with("spawn browser sidecar (/no/such/sidecar): ")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn setup_browser_runs_the_sidecar_setup_script() {
        let dir = std::env::temp_dir().join(format!("surf-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.display().to_string();
        let missing = call(
            &mut Session::new(),
            "web_search_setup_browser",
            json!({ "dir": d }),
        )
        .await
        .unwrap_err();
        assert!(
            missing.starts_with(&format!("setup script not found at {d}/setup.sh")),
            "{missing}"
        );
        std::fs::write(
            dir.join("setup.sh"),
            "echo installed; echo warn >&2; exit 2\n",
        )
        .unwrap();
        let out = call(
            &mut Session::new(),
            "web_search_setup_browser",
            json!({ "dir": d }),
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out["ok"], false);
        assert_eq!(out["output"], "installed\n");
        assert_eq!(out["stderr"], "warn\n");
        assert!(
            out.to_string()
                .contains(&format!("node {d}/fetch-serp.mjs")),
            "{out}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_covers_checks_consent_socs_eval_render_and_names() {
        let mut s = Session::new();
        s.load(
            "https://x.test/",
            "<body><input id=c type=checkbox><button aria-label='Send it'>S</button>\
             <p id=p>a</p><script>document.getElementById('p').textContent='ran'</script></body>",
        );
        assert_eq!(
            call(&mut s, "check", json!({ "selector": "#c" }))
                .await
                .unwrap(),
            json!({ "ok": true })
        );
        assert_eq!(
            call(&mut s, "is_checked", json!({ "selector": "#c" }))
                .await
                .unwrap(),
            json!(true)
        );
        call(&mut s, "uncheck", json!({ "selector": "#c" }))
            .await
            .unwrap();
        assert_eq!(
            call(&mut s, "is_checked", json!({ "selector": "#c" }))
                .await
                .unwrap(),
            json!(false)
        );
        assert_eq!(
            call(&mut s, "check", json!({})).await.unwrap_err(),
            "check: missing 'selector'"
        );
        assert_eq!(
            call(&mut s, "accessible_name", json!({ "selector": "button" }))
                .await
                .unwrap(),
            json!("Send it")
        );
        assert_eq!(
            call(&mut s, "set_consent_socs", json!({ "socs": "" }))
                .await
                .unwrap(),
            json!({ "consentSocs": "" })
        );
        assert_eq!(
            call(&mut s, "set_consent_socs", json!({})).await.unwrap(),
            json!({ "consentSocs": null })
        );
        assert_eq!(
            call(
                &mut s,
                "evaluate",
                json!({ "script": "document.getElementById('p').textContent" })
            )
            .await
            .unwrap(),
            json!("a")
        );
        assert_eq!(
            call(&mut s, "eval_js", json!({})).await.unwrap_err(),
            "eval_js: missing 'script'"
        );
        // render without a script runs the page's own scripts; with one, injects it.
        assert_eq!(
            call(&mut s, "render", json!({})).await.unwrap(),
            json!({ "ok": true })
        );
        assert_eq!(
            call(&mut s, "text_content", json!({ "selector": "#p" }))
                .await
                .unwrap(),
            json!("ran")
        );
        call(
            &mut s,
            "render",
            json!({ "script": "document.getElementById('p').textContent='again'" }),
        )
        .await
        .unwrap();
        assert_eq!(
            call(&mut s, "text_content", json!({ "selector": "#p" }))
                .await
                .unwrap(),
            json!("again")
        );
        assert_eq!(
            call(&mut s, "get_cookies", json!({})).await.unwrap(),
            json!([])
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn click_follows_links_submits_forms_and_reports_inert_targets() {
        let base = spawn_site().await;
        let mut s = Session::new();
        call(&mut s, "set_user_agent", json!({ "value": "ClickBot/1" }))
            .await
            .unwrap();
        assert_eq!(
            s.request_headers().get("user-agent").map(String::as_str),
            Some("ClickBot/1")
        );
        call(&mut s, "goto", json!({ "url": format!("{base}/search?c") }))
            .await
            .unwrap();
        assert_eq!(
            call(&mut s, "click", json!({ "selector": "#q" }))
                .await
                .unwrap(),
            json!({ "action": "inert" })
        );
        call(&mut s, "click_selector", json!({ "selector": "a" }))
            .await
            .unwrap();
        assert_eq!(s.url, format!("{base}/"));
        // A form control: submits its form (GET) and records history.
        call(&mut s, "click", json!({ "selector": "#f input" }))
            .await
            .unwrap();
        assert_eq!(s.url, format!("{base}/search?q=cats&s=a"));
        call(&mut s, "go_back", json!({})).await.unwrap();
        // A POST form: the submission's method and body reach the site.
        call(&mut s, "click", json!({ "selector": "#p input" }))
            .await
            .unwrap();
        assert_eq!(s.url, format!("{base}/post"));
        assert_eq!(
            call(&mut s, "click", json!({ "selector": "#none" }))
                .await
                .unwrap_err(),
            "no element matches #none"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn probe_mint_reports_reads_and_cookies_earned_by_the_page_scripts() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if req.starts_with("GET /p.js") {
                    "navigator.userAgent;document.cookie='__Secure-ENID=e1; Secure';"
                } else {
                    "<title>P</title><script>document.cookie='seen=1'</script><script src='/p.js'></script>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let out = call(
            &mut Session::new(),
            "probe_mint",
            json!({ "url": format!("{base}/") }),
        )
        .await
        .unwrap();
        assert_eq!(out["url"], format!("{base}/"));
        assert_eq!(out["status"], 200);
        assert!(out["scripts_bytes"].as_u64().unwrap() > 40, "{out}");
        assert!(out["accesses"].to_string().contains("userAgent"), "{out}");
        assert!(
            out["earned_cookies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "seen"),
            "{out}"
        );
        assert_eq!(
            call(&mut Session::new(), "probe_mint", json!({}))
                .await
                .unwrap_err(),
            "probe_mint: missing 'url'"
        );
        assert_eq!(earned_cookie_names("not json"), Vec::<String>::new());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_serp_bounced_to_a_keyless_sorry_wall_fails_explicitly() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp = if req.starts_with("GET /search") {
                    "HTTP/1.1 302 Found\r\nLocation: /sorry/index?continue=x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    let body = "<p>Our systems have detected unusual traffic from your computer network.</p><form action='/sorry/index' method='post'><input name='continue' value='x'></form>";
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let mut s = Session::new();
        call(
            &mut s,
            "web_search_load_strategy",
            json!({ "strategy": { "engine": "walled", "query_url": "{base}/search?q={query}", "format": "structural" } }),
        )
        .await
        .unwrap();
        let err = call(
            &mut s,
            "web_search",
            json!({ "query": "q", "engine": "walled", "base": base }),
        )
        .await
        .unwrap_err();
        assert_eq!(
            err,
            "google /sorry clearance failed: solver response parse error: recaptcha: no site key found on the page"
        );
    }

    async fn spawn_routes(routes: Vec<(&'static str, &'static str, String)>) -> String {
        // (request-line prefix, extra headers, body); first match wins, else 404.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, head, body) = routes
                    .iter()
                    .find(|(p, _, _)| req.starts_with(p))
                    .map_or(("404 Not Found", "", String::new()), |(_, h, b)| {
                        ("200 OK", *h, b.clone())
                    });
                let resp = format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test(flavor = "current_thread")]
    async fn browserless_serp_runs_home_scripts_and_replays_the_jar_on_search() {
        let base = spawn_routes(vec![
            (
                "GET /search",
                "",
                "<div id=\"rso\"><a href=\"https://r.test/1\"><h3>One</h3></a></div>".into(),
            ),
            ("GET /shell", "", "<p>enablejs</p>".into()),
            (
                "GET / ",
                "Set-Cookie: AEC=a1; Path=/\r\n",
                "<title>Home</title><script>document.cookie='JS=1'</script>".into(),
            ),
        ])
        .await;
        let st = |path: &str| -> Strategy {
            serde_json::from_value(json!({ "engine": "g", "format": "structural",
                "query_url": format!("{base}{path}?q={{query}}") }))
            .unwrap()
        };
        let out = browserless_serp(&st("/search"), &format!("{base}/"), "q")
            .await
            .unwrap();
        assert_eq!(out["consent_handshake"], false);
        assert_eq!(out["has_aec"], true);
        assert_eq!(out["has_nid"], false);
        assert_eq!(out["has_serp_markers"], true);
        assert_eq!(out["marker"], "id=rso");
        assert_eq!(
            out["results"],
            json!([{ "title": "One", "url": "https://r.test/1" }])
        );
        assert!(
            out["earned_cookies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "JS"),
            "{out}"
        );
        let shell = browserless_serp(&st("/shell"), &format!("{base}/"), "q")
            .await
            .unwrap();
        assert_eq!(shell["has_serp_markers"], false);
        assert_eq!(shell["marker"], "");
        assert_eq!(shell["results"], json!([]));
        assert_eq!(
            shell["verdict"],
            "no SERP markers — search challenge not executed; cookie trust unknown"
        );
        // A consent interstitial at home: the accept form is replayed (NID earned) and
        // its continue page is the home whose scripts run.
        let consent = spawn_consent_site().await;
        let st2: Strategy = serde_json::from_value(json!({ "engine": "g", "format": "structural",
            "query_url": format!("{consent}/search?q={{query}}") }))
        .unwrap();
        let handshaken = browserless_serp(&st2, &format!("{consent}/"), "q")
            .await
            .unwrap();
        assert_eq!(handshaken["consent_handshake"], true);
        assert_eq!(handshaken["has_nid"], true);
        turbo_surf_render::set_fingerprint("{}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_v2_checkbox_sorry_wall_without_an_external_solver_is_explained() {
        let base = spawn_routes(vec![(
            "GET /sorry",
            "",
            "<p>Our systems have detected unusual traffic from your computer network.</p><form action='/sorry/index'><input name='continue' value='x'><div class='g-recaptcha' data-sitekey='K'></div></form>".into(),
        )])
        .await;
        let mut jar = CookieJar::new();
        let page = format!("{base}/sorry/index");
        let html = String::from("<p>unusual traffic from your computer network</p><form action='/sorry/index'><input name='continue' value='x'><div class='g-recaptcha' data-sitekey='K'></div></form>");
        let err = maybe_clear_sorry(&mut jar, page, html).await.unwrap_err();
        assert!(err.starts_with("google /sorry is a v2 image / score-gated challenge the in-isolate flow can't clear (reCAPTCHA v2 image-grid"), "{err}");
        // A page that is not a wall passes through untouched.
        let (u, h) = maybe_clear_sorry(&mut jar, format!("{base}/x"), "<p>ok</p>".into())
            .await
            .unwrap();
        assert_eq!(
            (u.as_str(), h.as_str()),
            (format!("{base}/x").as_str(), "<p>ok</p>")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn session_misc_tools_and_parsing_edges() {
        let base = spawn_site().await;
        let mut s = Session::new();
        // fetch_raw returns the body verbatim; accessible_description reads aria.
        assert_eq!(
            call(
                &mut s,
                "fetch_raw",
                json!({ "url": format!("{base}/bad.json") })
            )
            .await
            .unwrap(),
            json!("{nope")
        );
        assert_eq!(
            call(&mut s, "fetch_raw", json!({})).await.unwrap_err(),
            "fetch_raw: missing 'url'"
        );
        s.load(
            "https://x.test/",
            "<p id=d>hint</p><button aria-describedby=d>B</button>",
        );
        assert_eq!(
            call(
                &mut s,
                "accessible_description",
                json!({ "selector": "button" })
            )
            .await
            .unwrap(),
            json!("hint")
        );
        assert_eq!(
            call(&mut s, "set_viewport", json!({ "height": 77 }))
                .await
                .unwrap()["viewport"]["height"],
            77
        );
        // run_playwright on a session with no URL uses about:blank as the base.
        let mut blank = Session::new();
        blank.load("", "<p>x</p>");
        let run = call(
            &mut blank,
            "run_playwright",
            json!({ "script": "console.log(location.href)" }),
        )
        .await
        .unwrap();
        assert_eq!(run["ok"], true, "{run}");
        // Screenshot: a non-URL stylesheet href and a duplicated image are fetched once.
        s.load(
            &format!("{base}/"),
            "<link rel=stylesheet href='http://[bad'><img src='/red.png'><img src='/red.png'><img src='http://[bad'>",
        );
        s.requests.clear();
        call(&mut s, "screenshot", json!({ "width": 20, "height": 20 }))
            .await
            .unwrap();
        assert_eq!(s.requests, vec![format!("{base}/red.png")]);
        // Structural and html SERP parsing honour the limit and skip href-less/non-http links.
        let structural: Strategy = serde_json::from_value(
            json!({ "engine": "s", "query_url": "{query}", "format": "structural" }),
        )
        .unwrap();
        let three = "<a href='https://a.test/1'><h3>1</h3></a><a href='https://a.test/2'><h3>2</h3></a><a href='https://a.test/3'><h3>3</h3></a>";
        assert_eq!(parse_serp(&structural, three, 2).len(), 2);
        let html: Strategy = serde_json::from_value(json!({ "engine": "h", "query_url": "{query}",
            "result_container": ".r", "title": "b", "link": "a" }))
        .unwrap();
        let body = "<div class=r><i>no link</i></div><div class=r><a>none</a></div><div class=r><a href='mailto:x'>m</a></div><div class=r><b>T</b><a href='https://a.test/'>a</a></div><div class=r><a href='https://b.test/'>b</a></div>";
        let hits: Vec<Value> = parse_serp(&html, body, 1)
            .iter()
            .map(SearchResult::to_json)
            .collect();
        assert_eq!(
            hits,
            vec![json!({ "title": "T", "url": "https://a.test/" })]
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn solver_tokens_set_session_headers_and_unearned_consent_leaves_the_wall() {
        // A Cloudflare-style wall cleared by a header token from the sidecar solver.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wall = format!(
            "http://127.0.0.1:{}/",
            listener.local_addr().unwrap().port()
        );
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let (status, extra, body) = if req.contains("\r\nx-pass: 1\r\n") {
                    ("200 OK", "", "<title>Open</title>")
                } else {
                    ("403 Forbidden", "", "<title>Wall</title><script src='/cdn-cgi/challenge-platform/h/b'></script>")
                };
                let resp = format!("HTTP/1.1 {status}\r\n{extra}Content-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let solver = Box::new(challenge::BrowserSolver::new(
            r#"cat >/dev/null; echo '{"headers":{"X-Pass":"1"}}'"#.into(),
        ));
        let mut s = Session::with_solver(solver);
        let out = call(&mut s, "goto", json!({ "url": wall })).await.unwrap();
        assert_eq!(
            (out["status"].as_u64(), out["title"].as_str()),
            (Some(200), Some("Open"))
        );
        assert_eq!(s.headers.get("x-pass").map(String::as_str), Some("1"));

        // A consent wall whose accept POST earns no NID stays as fetched.
        let base = spawn_routes(vec![
            ("POST /save", "", "<p>saved</p>".into()),
            ("GET /", "", "<title>Before you continue to Google</title><form action=\"/save\" method=\"post\"><input name=\"set_aps\" value=\"true\"><input name=\"set_sc\" value=\"true\"></form>".into()),
        ])
        .await;
        let mut c = Session::new();
        let out = call(&mut c, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        assert_eq!(out["title"], "Before you continue to Google");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn analyze_akamai_retry_survives_transport_failures() {
        // Serves the gate and the script, then drops the connection for the sensor POST
        // (first round) and for the re-fetch after a successful POST (second round).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let drop_get = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = drop_get.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let posting = req.starts_with("POST");
                let dropping = flag.load(std::sync::atomic::Ordering::SeqCst);
                if (posting && !dropping)
                    || (!posting && dropping && !req.starts_with("GET /ak.js"))
                {
                    continue; // close without a response
                }
                let body = if req.starts_with("GET /ak.js") {
                    "var bmak=1;"
                } else if posting {
                    "{}"
                } else {
                    "<title>Gate</title><script src='/ak.js'></script>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let mut s = Session::new();
        call(&mut s, "goto", json!({ "url": format!("{base}/") }))
            .await
            .unwrap();
        let first = call(&mut s, "analyze_akamai", json!({ "retry": true }))
            .await
            .unwrap();
        assert_eq!(first["accepted"], Value::Null);
        drop_get.store(true, std::sync::atomic::Ordering::SeqCst);
        let second = call(&mut s, "analyze_akamai", json!({ "retry": true }))
            .await
            .unwrap();
        assert_eq!(second["accepted"], Value::Null);
        assert!(second["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["accepted"] == false));
    }

    #[test]
    fn user_dir_strategies_rank_between_built_ins_and_session_overrides() {
        let mine: Strategy = serde_json::from_value(json!({ "engine": "bing", "version": "u1", "query_url": "{query}", "format": "structural" })).unwrap();
        let reg = StaticRegistry {
            built_in: strategies_from_json_array(BUNDLED_STRATEGIES_JSON),
            user_dir: HashMap::from([("bing".to_string(), mine)]),
        };
        let mut s = Session::new();
        let (st, source) = resolve_strategy_in(&reg, &s, "bing").unwrap();
        assert_eq!((st.version.as_str(), source), ("u1", "user-dir"));
        assert_eq!(
            resolve_strategy_in(&reg, &s, "duckduckgo").unwrap().1,
            "built-in"
        );
        let listed = list_active_strategies_in(&reg, &s);
        let bing = listed.iter().find(|e| e["engine"] == "bing").unwrap();
        assert_eq!(bing["source"], "user-dir");
        s.search_overrides.insert(
            "bing".into(),
            serde_json::from_value(
                json!({ "engine": "bing", "query_url": "{query}", "format": "structural" }),
            )
            .unwrap(),
        );
        assert_eq!(resolve_strategy_in(&reg, &s, "bing").unwrap().1, "custom");
    }

    // Answers the /sorry clearance as an external solver would (exemption cookie), or fails.
    struct ExemptSolver(bool);
    #[async_trait::async_trait]
    impl ChallengeSolver for ExemptSolver {
        fn name(&self) -> &'static str {
            "exempt-stub"
        }
        async fn solve(
            &self,
            _: &challenge::Challenge,
            _: &SolveContext,
        ) -> Result<challenge::SolvedToken, challenge::SolveError> {
            if !self.0 {
                return Err(challenge::SolveError::Http("down".into()));
            }
            Ok(challenge::SolvedToken {
                cookies: vec![("GOOGLE_ABUSE_EXEMPTION".into(), "EX".into())],
                headers: Vec::new(),
                ttl: std::time::Duration::from_secs(1),
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_v2_sorry_wall_defers_to_the_external_solver() {
        let base = spawn_routes(vec![(
            "GET /search",
            "",
            "<div id=rso>cleared</div>".into(),
        )])
        .await;
        let html = format!("<p>unusual traffic from your computer network</p><form action='/sorry/index'><input name='continue' value='{base}/search?q=1'><div class='g-recaptcha' data-sitekey='K'></div></form>");
        // The v2 wall page the in-isolate solver re-fetches is served from the URL itself.
        let wall = spawn_routes(vec![("GET /sorry", "", html.clone())]).await;
        let page = format!("{wall}/sorry/index");
        let mut jar = CookieJar::new();
        fn ok() -> Option<Box<dyn ChallengeSolver>> {
            Some(Box::new(ExemptSolver(true)))
        }
        fn down() -> Option<Box<dyn ChallengeSolver>> {
            Some(Box::new(ExemptSolver(false)))
        }
        let (u, h) = maybe_clear_sorry_with(&mut jar, page.clone(), html.clone(), ok)
            .await
            .unwrap();
        assert_eq!(
            (u, h.as_str()),
            (format!("{base}/search?q=1"), "<div id=rso>cleared</div>")
        );
        let err = maybe_clear_sorry_with(&mut jar, page, html, down)
            .await
            .unwrap_err();
        assert!(
            err.starts_with("google /sorry clearance failed (in-isolate: reCAPTCHA v2 image-grid"),
            "{err}"
        );
        assert!(
            err.ends_with("external exempt-stub: solver HTTP error: down)"),
            "{err}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn serp_tracing_changes_no_results() {
        // With tracing forced on, the diagnostics are formatted and the outcomes are the
        // same as untraced runs: a cached-token hit, a shell → re-mint → shell error, and
        // probe_mint.
        FORCE_TRACE.with(|f| f.set(true));
        let port = super::tests::enid_server_for_trace().await;
        let url = format!("http://127.0.0.1:{port}/search?q=x");
        let cache = EnidCache::new(
            std::env::temp_dir().join(format!("surf-trace-{}.json", std::process::id())),
        );
        cache
            .set(&[serde_json::from_value(json!({ "name": "__Secure-ENID", "value": "TRUSTED", "domain": "127.0.0.1", "path": "/" })).unwrap()])
            .unwrap();
        let hit = google_enid_flow(&url, &cache, "false", None, false, &BTreeMap::new())
            .await
            .unwrap();
        assert!(hit.contains("id=\"rso\""));
        let stale = super::tests::stale_mint_cmd();
        let err = google_enid_flow(&url, &cache, &stale, None, true, &BTreeMap::new())
            .await
            .unwrap_err();
        assert!(err.starts_with("google served the enablejs shell"), "{err}");
        let probe = call(&mut Session::new(), "probe_mint", json!({ "url": url }))
            .await
            .unwrap();
        assert_eq!(probe["status"], 200);
        let _ = std::fs::remove_file(
            std::env::temp_dir().join(format!("surf-trace-{}.json", std::process::id())),
        );
        FORCE_TRACE.with(|f| f.set(false));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn color_scheme_emulation_applies_to_the_screenshot_canvas() {
        let mut session = Session::new();
        session.load(
            "https://example.test/",
            "<html><body style='margin:0'><p>page</p></body></html>",
        );
        let light = call(
            &mut session,
            "screenshot",
            json!({"format": "svg", "width": 32, "height": 32, "external_css": false}),
        )
        .await
        .unwrap();
        let light_svg = light["svg"].as_str().unwrap().to_owned();
        assert!(
            !light_svg.contains("#121212"),
            "light screenshot must not inject the dark canvas default"
        );
        call(
            &mut session,
            "set_emulation",
            json!({"colorScheme": "dark"}),
        )
        .await
        .unwrap();
        let dark = call(
            &mut session,
            "screenshot",
            json!({"format": "svg", "width": 32, "height": 32, "external_css": false}),
        )
        .await
        .unwrap();
        let dark_svg = dark["svg"].as_str().unwrap();
        assert!(
            dark_svg.contains("#121212") || dark_svg.contains("rgb(18,18,18)"),
            "dark screenshot must carry the dark canvas default: {dark_svg}"
        );
        // Reset: a cleared emulation goes back to the light default.
        call(&mut session, "set_emulation", json!({}))
            .await
            .unwrap();
        let reset = call(
            &mut session,
            "screenshot",
            json!({"format": "svg", "width": 32, "height": 32, "external_css": false}),
        )
        .await
        .unwrap();
        assert_eq!(reset["svg"].as_str().unwrap(), light_svg);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn set_proxy_stores_override_and_strips_credentials_in_status() {
        let mut session = Session::new();
        let initial = call(&mut session, "set_proxy", json!({})).await.unwrap();
        assert_eq!(initial["active"], false);
        assert_eq!(initial["proxy"], Value::Null);
        // Valid proxy with basic-auth: stored and enforced.
        let applied = call(
            &mut session,
            "set_proxy",
            json!({"proxy": "http://alice:secret@proxy.test:3128"}),
        )
        .await
        .unwrap();
        assert_eq!(applied["active"], true);
        let label = applied["proxy"].as_str().unwrap();
        // Credentials must not appear in the reported label.
        assert!(!label.contains("alice"));
        assert!(!label.contains("secret"));
        assert!(label.contains("proxy.test:3128"));
        // stealth_status folds the same label in.
        let status = call(&mut session, "stealth_status", json!({}))
            .await
            .unwrap();
        assert_eq!(status["proxy"]["active"], true);
        assert_eq!(status["proxy"]["override"].as_str().unwrap(), label);
        // Invalid URLs fail fast without changing state.
        for bad in [
            json!({"proxy": "ftp://proxy.test"}),
            json!({"proxy": "socks5://user:pass@socks.test"}),
            json!({"proxy": "not a url"}),
            json!({"proxy": 1}),
        ] {
            assert!(
                call_tool(&mut session, "set_proxy", &bad).await.is_err(),
                "{bad}"
            );
        }
        // Still holds the previous override after a rejected call.
        let still = call(&mut session, "stealth_status", json!({}))
            .await
            .unwrap();
        assert_eq!(still["proxy"]["override"].as_str().unwrap(), label);
        // Clear restores the fallback and invalidates the stored label.
        let cleared = call(&mut session, "set_proxy", json!({"proxy": null}))
            .await
            .unwrap();
        assert_eq!(cleared["active"], false);
        assert_eq!(cleared["proxy"], Value::Null);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn set_emulation_wires_the_surface_and_reports_status() {
        let mut session = Session::new();
        let result = call(
            &mut session,
            "set_emulation",
            json!({
                "colorScheme": "dark",
                "reducedMotion": "reduce",
                "locale": "fr-FR",
                "geolocation": {"latitude": 41.0, "longitude": -73.0, "accuracy": 7},
                "permissions": [{"permissions": ["geolocation"]}],
                "extraHTTPHeaders": {"X-Probe": "set"},
                "httpCredentials": {"username": "alice", "password": "s3cret"},
                "offline": true,
            }),
        )
        .await
        .unwrap();
        assert_eq!(result["colorScheme"], "dark");
        assert_eq!(result["reducedMotion"], "reduce");
        assert_eq!(result["locale"], "fr-FR");
        assert_eq!(result["geolocation"]["latitude"], 41.0);
        assert_eq!(result["extraHTTPHeaders"]["X-Probe"], "set");
        // Credentials are reported masked — username only, no password echo.
        assert_eq!(result["httpCredentials"]["configured"], true);
        assert_eq!(result["httpCredentials"]["username"], "alice");
        assert!(result["httpCredentials"].get("password").is_none());
        assert_eq!(result["offline"], true);
        // stealth_status now folds the same shape in.
        let status = call(&mut session, "stealth_status", json!({}))
            .await
            .unwrap();
        assert_eq!(status["emulation"]["colorScheme"], "dark");
        assert_eq!(status["emulation"]["offline"], true);
        // Unknown field fails fast.
        assert!(
            call_tool(&mut session, "set_emulation", &json!({"bogusField": 1}))
                .await
                .is_err()
        );
        // Timezone is pinned at session boot and is a different tool.
        assert!(
            call_tool(&mut session, "set_emulation", &json!({"timezone": "UTC"}))
                .await
                .is_err()
        );
        // Clearing every known field returns the fields to their unset state;
        // offline still toggles back to false.
        let cleared = call(&mut session, "set_emulation", json!({"offline": false}))
            .await
            .unwrap();
        assert_eq!(cleared["colorScheme"], Value::Null);
        assert_eq!(cleared["reducedMotion"], Value::Null);
        assert_eq!(cleared["locale"], Value::Null);
        assert_eq!(cleared["offline"], false);
    }
}

#[cfg(test)]
#[path = "canvas_capture_tests.rs"]
mod canvas_capture_tests;

#[cfg(test)]
#[path = "dialog_acceptance_tests.rs"]
mod dialog_acceptance_tests;

#[cfg(test)]
#[path = "media_capture_tests.rs"]
mod media_capture_tests;

#[cfg(test)]
mod storage_acceptance_tests;

#[cfg(test)]
mod output_sources_native_tests;

#[cfg(test)]
mod output_policy_workflow_tests;

#[cfg(test)]
mod network_policy_acceptance_tests;

#[cfg(test)]
mod network_control_policy_tests;

#[cfg(test)]
mod network_adapter_policy_tests;

#[cfg(test)]
mod snapshot_frames_acceptance_tests;

#[cfg(test)]
mod solver_handoff_tests;

#[cfg(test)]
#[path = "session_identity_cache_tests.rs"]
mod session_identity_cache_tests;

#[cfg(test)]
#[path = "diagnostic_profile_gap_tests.rs"]
mod diagnostic_profile_gap_tests;

mod session_profiles;

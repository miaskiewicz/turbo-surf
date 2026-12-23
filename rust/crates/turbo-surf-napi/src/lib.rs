//! turbo-surf napi-rs addon — the in-process bridge from the Rust core to Node.
//! Stateless functional surface: Node holds the HTML, each call parses it with
//! turbo-dom and runs a Rust view/extract pass. `fetchHtml` + `crawl` are async
//! (driven on napi's tokio runtime). The thin `@playwright/test` shim (task #10)
//! composes these; `goto` = `fetchHtml` then view calls on the cached HTML.

mod context_emulation;
mod document_response;
pub use context_emulation::live_actor_configure_emulation;
mod document_images;
mod image_metadata;
mod parse_cache;
mod screenshot_options;
mod screenshot_output;
pub use screenshot_options::{screenshot_capture, screenshot_capture_svg};
mod screenshot_resources;
mod screenshot_scene;
pub use screenshot_output::{screenshot_crop, screenshot_jpeg};
pub use screenshot_resources::screenshot_capture_resources;
pub use screenshot_scene::ScreenshotScene;
mod session;
mod upload_mime;
// Re-export the live-session napi free functions so they're reachable from the crate
// root (a `pub fn` in a private module is otherwise dead-code-flagged in the lib build;
// napi still registers them either way).
pub use session::{
    live_actor_close, live_auxiliary_adopt, live_auxiliary_configure, live_auxiliary_state,
    live_auxiliary_wait, live_close, live_close_opening_target, live_continue_initial_hydration,
    live_cookies, live_dialog_cancel, live_dialog_configure, live_dialog_respond,
    live_dispatch_engine, live_drag, live_drag_in_frame, live_eval, live_eval_engine,
    live_eval_engine_expression, live_eval_expression, live_eval_expression_tracked,
    live_image_assets, live_initial_hydration_status, live_mouse_input, live_mouse_input_in_frame,
    live_navigate_target, live_network_log, live_network_log_acknowledge, live_network_log_create,
    live_network_log_discard_handles, live_network_log_publish_intercepted, live_network_log_wait,
    live_network_log_wake, live_open, live_read_engine, live_read_engine_async, live_read_snapshot,
    live_read_snapshot_async, live_reconcile_hover, live_reconcile_hover_in_frame, live_resize,
    live_serialize, live_set_content, live_set_cookies, live_target_configure,
    live_target_history_state, live_target_history_state_async, live_target_network_state,
    live_touch_tap,
};

use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use turbo_dom_parser::rtdom::serialize::serialize_inner;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::Tree;
use turbo_dom_raster as raster;
use turbo_surf_core::crawl::{crawl as run_crawl, CrawlOptions, Record};
use turbo_surf_core::net::{build_client, fetch_html as net_fetch, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};
use turbo_surf_page::TurboNavigator;
use turbo_surf_view as view;

/// Install process-global render hooks once, then ensure the V8 platform. The render crate has no
/// font stack, so we inject a raster-backed text measurer (system fonts on) that backs the isolate's
/// offsetWidth/offsetHeight. Every render/live entry point funnels through here.
pub(crate) fn ensure_render_init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        turbo_surf_render::set_measure_fn(Box::new(|text, family, size| {
            let (w, h) = raster::measure_text(text, family, size as f32, true);
            (w as f64, h as f64)
        }));
        // Raster-backed canvas toDataURL (real PNG bytes vs the vendored ~94-byte stub).
        turbo_surf_render::set_raster_fn(Box::new(|w, h, ops_json| {
            raster::canvas_ops_png(w, h, ops_json).ok()
        }));
        turbo_surf_render::set_raster_rgba_fn(Box::new(|w, h, ops_json| {
            raster::canvas_ops_rgba(w, h, ops_json).ok()
        }));
        // WebGL→GPU bridge (only under `gpu-metal`; else the synthetic stub stands).
        #[cfg(feature = "gpu-metal")]
        turbo_surf_render::set_webgl_fn(Box::new(|w, h, calls| {
            raster::webgl_readback(w, h, calls)
        }));
        #[cfg(feature = "gpu-metal")]
        turbo_surf_render::set_webgl_metadata_fn(Box::new(raster::webgl_metadata));
    });
    turbo_surf_render::ensure_platform();
}
use view::{Field, FieldType, QueryType, TextMode};

#[napi]
pub fn file_mime_type(path: String) -> String {
    upload_mime::file_mime_type(&path)
}

#[napi]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[napi]
pub fn engine_version() -> String {
    turbo_surf_render::v8_version().to_string()
}

fn to_json_string<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".to_string())
}

thread_local! {
    // Retain immutable snapshots across interleaved pages, bounded by eight
    // entries and 4 MiB of input HTML per thread. Mutating actions parse separately.
    static PARSE_CACHE: std::cell::RefCell<parse_cache::ParseCache<Tree>> =
        const { std::cell::RefCell::new(parse_cache::ParseCache::new()) };
}

fn parsed(html: &str) -> std::rc::Rc<Tree> {
    PARSE_CACHE.with(|cache| cache.borrow_mut().get_or_insert_with(html, Tree::parse))
}

// --- view passes (parse cached per page; the shim caches the HTML) ----------

#[napi]
pub fn markdown(html: String, base_url: String) -> String {
    let tree = parsed(&html);
    view::markdown(&tree, tree.root(), &base_url)
}

// --- synthetic screenshots (no browser) --------------------------------------
// Render an HTML snapshot into an image via the native layout+paint tier. The
// viewport width drives CSS layout; `width`/`height` default to the standard
// desktop viewport when omitted, so a caller can pass nothing for the default.

fn viewport(width: Option<u32>, height: Option<u32>) -> raster::Viewport {
    let d = raster::Viewport::DEFAULT;
    raster::Viewport {
        width: width.unwrap_or(d.width),
        height: height.unwrap_or(d.height),
    }
}

/// PNG screenshot of `html` at the given (or default) viewport → `Buffer`.
#[napi]
pub fn screenshot(html: String, width: Option<u32>, height: Option<u32>) -> Result<Buffer> {
    screenshot_capture(
        html,
        String::new(),
        Default::default(),
        width,
        height,
        None,
        None,
    )
}

/// SVG screenshot of `html` at the given (or default) viewport → document string.
#[napi]
pub fn screenshot_svg(html: String, width: Option<u32>, height: Option<u32>) -> Result<String> {
    screenshot_capture_svg(
        html,
        String::new(),
        Default::default(),
        width,
        height,
        None,
        None,
    )
}

/// The `href`s of `html`'s `<link rel="stylesheet">` elements (verbatim). The
/// caller resolves them against the page URL + fetches them for `*WithCss`.
#[napi]
pub fn stylesheet_hrefs(html: String) -> Vec<String> {
    raster::stylesheet_hrefs(&html)
}

/// PNG screenshot of `html` with caller-fetched `external_css` (the concatenated
/// bodies of the page's `<link>` stylesheets) cascaded on top of its inline CSS.
#[napi]
pub fn screenshot_with_css(
    html: String,
    external_css: String,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<Buffer> {
    screenshot_capture(
        html,
        external_css,
        Default::default(),
        width,
        height,
        None,
        None,
    )
}

/// SVG screenshot of `html` with caller-fetched `external_css` → document string.
#[napi]
pub fn screenshot_svg_with_css(
    html: String,
    external_css: String,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<String> {
    screenshot_capture_svg(
        html,
        external_css,
        Default::default(),
        width,
        height,
        None,
        None,
    )
}

/// Every image reference in `html` (`<img src>` + `background-image: url(...)`),
/// verbatim + de-duplicated (`data:` skipped). The caller resolves each against
/// the page URL, fetches the bytes, and passes them as the `images` map to
/// `*WithAssets`.
#[napi]
pub fn image_urls(html: String) -> Vec<String> {
    raster::image_urls(&html)
}

/// `background-image: url(...)` references in a raw CSS string (external `<link>`
/// stylesheets) — the backgrounds the layout paints but that `imageUrls(html)`
/// alone misses. Fetch these too and add them to the `images` map.
#[napi]
pub fn image_urls_in_css(css: String) -> Vec<String> {
    raster::image_urls_in_css(&css)
}

/// Rewrite `src`-less / placeholder lazy `<img>`s so their real URL (from
/// `data-src`/`data-srcset`/`srcset`/`data-*-url`) lands in `src` — the eager
/// markup a browser would have after its lazy-loader ran. The URLs match
/// `imageUrls`, so the caller fetches those bytes and passes them to `*WithAssets`.
/// Returns the rewritten HTML.
#[napi]
pub fn delazy_images(html: String) -> String {
    raster::delazy_images(&html)
}

/// Convert a JS `{ ref: Buffer }` image map into the raster's asset map.
fn to_assets(images: std::collections::HashMap<String, Buffer>) -> raster::ImageAssets {
    images.into_iter().map(|(k, v)| (k, v.to_vec())).collect()
}

/// PNG screenshot of `html` with caller-fetched `external_css` and `images` (a
/// map from each `imageUrls` ref to its fetched bytes). PNG/JPEG/GIF/WebP/SVG/BMP/ICO
/// (and, with the default `avif` / `jxl` features, AVIF / JPEG XL) images are painted
/// into their layout box; others fall back to a placeholder.
#[napi]
pub fn screenshot_with_assets(
    html: String,
    external_css: String,
    images: std::collections::HashMap<String, Buffer>,
    width: Option<u32>,
    height: Option<u32>,
    full_page: Option<bool>,
    system_fonts: Option<bool>,
) -> Result<Buffer> {
    screenshot_capture(
        html,
        external_css,
        images,
        width,
        height,
        Some(
            serde_json::json!({"fullPage": full_page.unwrap_or(false),
            "systemFonts": system_fonts.unwrap_or(false)})
            .to_string(),
        ),
        None,
    )
}

/// SVG screenshot of `html` with caller-fetched `external_css` and `images`;
/// images embed as base64 `data:` URIs. `fullPage` grows the height to the full
/// content height instead of clipping to the viewport. `systemFonts` resolves the
/// page's fonts against the machine's installed fonts. → document string.
#[napi]
pub fn screenshot_svg_with_assets(
    html: String,
    external_css: String,
    images: std::collections::HashMap<String, Buffer>,
    width: Option<u32>,
    height: Option<u32>,
    full_page: Option<bool>,
    system_fonts: Option<bool>,
) -> Result<String> {
    screenshot_capture_svg(
        html,
        external_css,
        images,
        width,
        height,
        Some(
            serde_json::json!({"fullPage": full_page.unwrap_or(false),
            "systemFonts": system_fonts.unwrap_or(false)})
            .to_string(),
        ),
        None,
    )
}

#[napi]
pub fn text(html: String) -> String {
    let tree = parsed(&html);
    view::text(&tree, tree.root())
}

/// Document `<title>` (raw text — the text view skips TITLE, so read it directly).
#[napi]
pub fn title(html: String) -> String {
    let tree = parsed(&html);
    tree.query_selector("title")
        .map(|h| tree.text_content(h).trim().to_string())
        .unwrap_or_default()
}

#[napi]
pub fn html(html: String) -> String {
    let tree = parsed(&html);
    serialize_inner(&tree, tree.root())
}

#[napi]
pub fn links(html: String, base_url: String) -> Vec<String> {
    let tree = parsed(&html);
    view::links(&tree, &base_url)
}

#[napi]
pub fn interactive_elements(html: String, base_url: String) -> String {
    let tree = parsed(&html);
    to_json_string(&view::interactive_elements(&tree, &base_url, true))
}

#[napi]
pub fn accessibility_tree(html: String) -> String {
    let tree = parsed(&html);
    to_json_string(&view::accessibility_tree(&tree))
}

#[napi]
pub fn aria_snapshot(html: String) -> String {
    let tree = parsed(&html);
    match tree.query_selector("body") {
        Some(b) => view::aria_snapshot(&tree, b),
        None => String::new(),
    }
}

#[napi]
pub fn hydration_state(html: String) -> String {
    let tree = parsed(&html);
    to_json_string(&view::extract_hydration_state(&tree))
}

#[napi]
pub fn detect(html: String) -> String {
    let tree = parsed(&html);
    to_json_string(&view::detect_js_required(&tree, None, None))
}

#[napi]
pub fn query(html: String, selector: String, kind: Option<String>, root: Option<u32>) -> String {
    let tree = parsed(&html);
    let ty = match kind.as_deref() {
        Some("css") => QueryType::Css,
        Some("xpath") => QueryType::Xpath,
        _ => QueryType::Auto,
    };
    let root = root.map(Handle::from_raw).unwrap_or_else(|| tree.root());
    to_json_string(&view::query(&tree, root, &selector, ty))
}

/// Match count without serialized node HTML or text.
#[napi]
pub fn query_count(html: String, selector: String, kind: Option<String>) -> u32 {
    let tree = parsed(&html);
    let ty = match kind.as_deref() {
        Some("css") => QueryType::Css,
        Some("xpath") => QueryType::Xpath,
        _ => QueryType::Auto,
    };
    view::query::query_count(&tree, tree.root(), &selector, ty) as u32
}

/// Locate by `kind` ("role" | "text" | "label") → JSON `[{ node, text }]`.
/// `name` filters a role match by accessible name (substring).
#[napi]
pub fn get_by(
    html: String,
    kind: String,
    value: String,
    name: Option<String>,
    root: Option<String>,
    options: Option<String>,
) -> String {
    let tree = parsed(&html);
    let options: view::locator::LocatorOptions = options
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let mode_for = |s: &str| {
        if view::locator::is_regex_literal(s) {
            TextMode::Regex
        } else if options.exact {
            TextMode::Exact
        } else {
            TextMode::Substring
        }
    };
    let nm = name.as_deref().map(|n| (n, mode_for(n)));
    let mut hits = match kind.as_str() {
        "role" => match root.as_deref().filter(|s| !s.is_empty()) {
            Some(selector) => {
                view::locator::by_role_in(&tree, &tree.query_selector_all(selector), &value, nm)
            }
            None => view::by_role(&tree, &value, nm),
        },
        "text" => view::by_text(&tree, &value, mode_for(&value)),
        "label" => view::by_label(&tree, &value, mode_for(&value)),
        _ => Vec::new(),
    };
    if kind == "role" {
        hits.retain(|&h| view::locator::matches_role_options(&tree, h, &options));
    }
    // Scope to a parent locator's subtree: keep only hits that are a descendant (or self) of
    // some element matching `root`. Backs `parentLocator.getByRole/getByText/getByLabel(...)`.
    if let Some(root_sel) = root.as_deref().filter(|s| !s.is_empty()) {
        let roots: std::collections::HashSet<Handle> =
            tree.query_selector_all(root_sel).iter().copied().collect();
        if !roots.is_empty() {
            hits.retain(|&h| {
                let mut n = Some(h);
                while let Some(x) = n {
                    if roots.contains(&x) {
                        return true;
                    }
                    n = tree.parent(x);
                }
                false
            });
        }
    }
    // `idx` = the element's position in document order (querySelectorAll('*')), so the
    // Playwright shim can drive a getBy* match in the LIVE isolate by index (these
    // locators have no CSS selector to dispatch through).
    let order: std::collections::HashMap<Handle, usize> = tree
        .query_selector_all("*")
        .iter()
        .copied()
        .enumerate()
        .map(|(index, handle)| (handle, index))
        .collect();
    let out: Vec<Value> = hits
        .iter()
        .map(|&h| {
            json!({ "node": h.raw(), "text": view::text(&tree, h), "idx": order.get(&h).copied() })
        })
        .collect();
    Value::Array(out).to_string()
}

#[napi]
pub fn extract(html: String, base_url: String, schema_json: String) -> Result<String> {
    let schema_value: Value =
        serde_json::from_str(&schema_json).map_err(|e| Error::from_reason(e.to_string()))?;
    let tree = parsed(&html);
    let schema = parse_schema(&schema_value);
    Ok(to_json_string(&view::extract_schema(
        &tree, &schema, &base_url,
    )))
}

fn parse_schema(v: &Value) -> BTreeMap<String, Field> {
    v.as_object()
        .map(|o| o.iter().map(|(k, s)| (k.clone(), parse_field(s))).collect())
        .unwrap_or_default()
}

fn parse_field(spec: &Value) -> Field {
    let s = |k: &str| spec.get(k).and_then(Value::as_str).map(str::to_string);
    Field {
        selector: s("selector"),
        attr: s("attr"),
        ftype: match spec.get("type").and_then(Value::as_str) {
            Some("number") => FieldType::Number,
            Some("boolean") => FieldType::Boolean,
            _ => FieldType::String,
        },
        list: spec.get("list").and_then(Value::as_bool).unwrap_or(false),
        fields: spec.get("fields").map(parse_schema),
    }
}

// --- JS execution (tier 3, deno_core) ---------------------------------------

/// Evaluate `script` against the page's DOM and return its result as a string
/// (Playwright `page.evaluate`-ish; synchronous, no event loop).
#[napi]
pub fn evaluate(html: String, script: String) -> Result<String> {
    ensure_render_init();
    turbo_surf_render::run_with_dom(&html, &script).map_err(Error::from_reason)
}

/// [`evaluate`] for a driver script that needs the engine namespace: `script` is a
/// function body whose `__tsNs` parameter is the namespace and whose `return` value
/// is read (turbo-dom#222).
#[napi]
pub fn evaluate_engine(html: String, script: String) -> Result<String> {
    ensure_render_init();
    turbo_surf_render::run_engine_with_dom(&html, &script).map_err(Error::from_reason)
}

/// Run the page's own `script` over its DOM (promises/await + virtual timers +
/// `document.cookie`/`fetch` against `baseUrl`) and return the hydrated HTML —
/// the no-Chromium render. The V8 isolate is not `Send`, so it runs on a
/// dedicated thread with its own current-thread runtime (only strings cross).
#[napi]
pub fn render(html: String, base_url: String, script: String) -> Result<String> {
    // Init the V8 platform on THIS (Node main) thread before the per-call worker spawns,
    // so the platform parent is the long-lived main thread, not a transient one.
    ensure_render_init();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(turbo_surf_render::render_page(&html, &base_url, &script))
    })
    .join()
    .map_err(|_| Error::from_reason("render thread panicked"))?
    .map_err(Error::from_reason)
}

/// A persistent worker reuses one OS thread and tokio current-thread runtime.
/// Render jobs serialize through the channel. Each job gets a fresh V8 isolate;
/// lexical bindings and mutations to built-ins must not survive a navigation.
type RenderJob = (
    String,
    String,
    String,
    std::sync::mpsc::Sender<Result<String>>,
);

fn render_worker() -> &'static std::sync::Mutex<std::sync::mpsc::Sender<RenderJob>> {
    static WORKER: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<RenderJob>>> =
        std::sync::OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<RenderJob>();
        std::thread::Builder::new()
            .name("turbo-render".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(_) => return,
                };
                while let Ok((html, base, script, reply)) = rx.recv() {
                    let out = rt
                        .block_on(turbo_surf_render::render_page_pooled(
                            &html,
                            &base,
                            &script,
                            turbo_surf_render::DEFAULT_RENDER_BUDGET_MS,
                        ))
                        .map_err(Error::from_reason);
                    let _ = reply.send(out);
                }
            })
            .expect("spawn render worker");
        std::sync::Mutex::new(tx)
    })
}

/// Like [`render`] but routed to the persistent render worker (reused thread + tokio
/// runtime). Same string-in/string-out contract; each page gets a fresh isolate, a
/// true isolate per page, with cross-page page-JS isolation relaxed for crawl speed.
#[napi]
pub fn render_pooled(html: String, base_url: String, script: String) -> Result<String> {
    // Parent the V8 platform on the main thread before the persistent worker spins up.
    ensure_render_init();
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    render_worker()
        .lock()
        .map_err(|_| Error::from_reason("render worker poisoned"))?
        .send((html, base_url, script, reply_tx))
        .map_err(|_| Error::from_reason("render worker gone"))?;
    reply_rx
        .recv()
        .map_err(|_| Error::from_reason("render worker dropped reply"))?
}

/// Hydrate a page by running ITS OWN scripts (inline + dynamically-injected chunks)
/// the way a browser does — backs a JS-mode `goto` that drives a real SPA bundle to
/// mount, with no caller-side script concatenation.
///
/// ASYNC (returns a Promise): hydration fetches chunks over the network, and a same
/// process server (a test's localhost app) can only answer while Node's event loop is
/// free — so this must NOT block it. The render runs on a libuv worker thread (its own
/// current-thread tokio runtime + the non-`Send` V8 isolate, both created and dropped
/// there), and the Promise resolves with the hydrated HTML.
pub struct HydrateTask {
    response: document_response::DocumentResponse,
    html: String,
    base_url: String,
    cookies: String,
    user_agent: String,
    client_hints: ClientHints,
    storage: turbo_surf_render::BrowserStorage,
}

#[napi]
impl Task for HydrateTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::from_reason(e.to_string()))?;
        rt.block_on(async {
            let mut page = turbo_surf_render::PageSession::open_with_document_response(
                &self.html,
                &self.base_url,
                &self.cookies,
                &self.user_agent,
                turbo_surf_render::DEFAULT_RENDER_BUDGET_MS,
                "",
                self.client_hints.clone(),
                &self.response.headers,
                self.storage.clone(),
                self.response.metadata.clone(),
            )
            .await?;
            let html = page.serialize_checked()?;
            page.close();
            Ok::<String, String>(html)
        })
        .map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, output: String) -> Result<String> {
        Ok(output)
    }
}

#[napi]
pub fn hydrate(
    html: String,
    base_url: String,
    cookies: Option<String>,
    user_agent: Option<String>,
    request_state_id: Option<u32>,
    document_response: Option<String>,
) -> Result<AsyncTask<HydrateTask>> {
    // Parent the V8 platform on the main thread before the libuv worker runs compute().
    ensure_render_init();
    let state = request_state(request_state_id)?;
    Ok(AsyncTask::new(HydrateTask {
        response: document_response::parse(document_response)?,
        html,
        base_url,
        cookies: cookies.unwrap_or_default(),
        user_agent: user_agent.unwrap_or_default(),
        client_hints: state.client_hints,
        storage: state.storage,
    }))
}

/// Transform TS/JSX page source → classic JS (swc) so a bundle written in
/// TS/JSX runs under the render tier. Pass `ts`/`jsx` for the input syntax.
#[napi]
pub fn transform(src: String, ts: bool, jsx: bool) -> Result<String> {
    turbo_surf_transform::transform(&src, ts, jsx).map_err(Error::from_reason)
}

/// Render a TS/JSX bundle: transform → run over the DOM → hydrated HTML.
#[napi]
pub fn render_ts(
    html: String,
    base_url: String,
    src: String,
    ts: bool,
    jsx: bool,
) -> Result<String> {
    let script = turbo_surf_transform::transform(&src, ts, jsx).map_err(Error::from_reason)?;
    render(html, base_url, script)
}

// --- per-element accessors (by node handle; back the shim Locator) ----------
// Handles are stable for a given HTML parse, so the shim resolves matches (which
// carry `node`) then reads by handle — works for both `query` and `getBy`.

/// Raw DOM descendant text; distinct from the structured agent-facing text view.
#[napi]
pub fn text_content_of(html: String, node: u32) -> String {
    let tree = parsed(&html);
    tree.text_content(Handle::from_raw(node))
}

#[napi]
pub fn attr_of(html: String, node: u32, name: String) -> Option<String> {
    let node = Handle::from_raw(node);
    parsed(&html).get_attribute(node, &name).map(str::to_string)
}

#[napi]
pub fn input_value_of(html: String, node: u32) -> String {
    let node = Handle::from_raw(node);
    view::input_value_of(&parsed(&html), node)
}

#[napi]
pub fn is_visible(html: String, node: u32) -> bool {
    let node = Handle::from_raw(node);
    view::is_visible(&parsed(&html), node)
}

#[napi]
pub fn is_checked(html: String, node: u32) -> bool {
    let node = Handle::from_raw(node);
    view::is_checked(&parsed(&html), node)
}

#[napi]
pub fn is_enabled(html: String, node: u32) -> bool {
    let node = Handle::from_raw(node);
    view::is_enabled(&parsed(&html), node)
}

#[napi]
pub fn is_editable(html: String, node: u32) -> bool {
    let node = Handle::from_raw(node);
    view::is_editable(&parsed(&html), node)
}

#[napi]
pub fn is_empty(html: String, node: u32) -> bool {
    let node = Handle::from_raw(node);
    view::is_empty(&parsed(&html), node)
}

#[napi]
pub fn aria_role_of(html: String, node: u32) -> String {
    let node = Handle::from_raw(node);
    view::role_of(&parsed(&html), node)
}

#[napi]
pub fn accessible_name_of(html: String, node: u32) -> String {
    let node = Handle::from_raw(node);
    view::accessible_name(&parsed(&html), node)
}

#[napi]
pub fn accessible_description_of(html: String, node: u32) -> String {
    let node = Handle::from_raw(node);
    view::accessible_description(&parsed(&html), node)
}

#[napi]
pub fn selected_values_of(html: String, node: u32) -> Vec<String> {
    let node = Handle::from_raw(node);
    view::selected_values(&parsed(&html), node)
}

#[napi]
pub fn css_value_of(html: String, node: u32, name: String) -> String {
    let node = Handle::from_raw(node);
    view::css_value(&parsed(&html), node, &name)
}

/// Whether `expected` is an ordered ARIA-snapshot subset of `node`'s subtree.
#[napi]
pub fn matches_aria_snapshot(html: String, node: u32, expected: String) -> bool {
    let node = Handle::from_raw(node);
    view::matches_aria_snapshot(&parsed(&html), node, &expected)
}

/// Batch read every state-machine accessor for one node in a SINGLE crossing —
/// backs the shim's `expect(locator)` chain so `toBeVisible()` + `toHaveText()` +
/// `toBeEnabled()` marshal the HTML once instead of three times. Returns JSON
/// `{visible,checked,enabled,editable,empty,text,value,role,name,description}`.
/// Attribute/class/CSS matchers stay per-name (no attr-map iterator on the seam).
#[napi]
pub fn node_snapshot(html: String, node: u32) -> String {
    let node = Handle::from_raw(node);
    let tree = parsed(&html);
    json!({
        "visible": view::is_visible(&tree, node),
        "checked": view::is_checked(&tree, node),
        "enabled": view::is_enabled(&tree, node),
        "editable": view::is_editable(&tree, node),
        "empty": view::is_empty(&tree, node),
        "text": view::text(&tree, node),
        "value": view::input_value_of(&tree, node),
        "role": view::role_of(&tree, node),
        "name": view::accessible_name(&tree, node),
        "description": view::accessible_description(&tree, node),
    })
    .to_string()
}

// --- actions (Lane A intent graph) ------------------------------------------
// Each mutating action parses the HTML, mutates the tree, and returns the new
// serialized HTML; the shim swaps its cached HTML for the result.

fn first_match(tree: &Tree, selector: &str) -> Result<Handle> {
    tree.query_selector(selector)
        .ok_or_else(|| Error::from_reason(format!("no element matches {selector}")))
}

/// Fill a control's value (checkbox/radio toggle on non-empty) → new HTML.
#[napi]
pub fn fill(html: String, selector: String, value: String) -> Result<String> {
    let mut tree = Tree::parse(&html);
    let h = first_match(&tree, &selector)?;
    view::fill_value(&mut tree, h, &value);
    Ok(serialize_inner(&tree, tree.root()))
}

/// Set/clear a checkbox/radio's checked state → new HTML.
#[napi]
pub fn set_checked(html: String, selector: String, on: bool) -> Result<String> {
    let mut tree = Tree::parse(&html);
    let h = first_match(&tree, &selector)?;
    view::set_checked(&mut tree, h, on);
    Ok(serialize_inner(&tree, tree.root()))
}

/// Select `<option>`(s) of a `<select>` by value/label → new HTML.
#[napi]
pub fn select_option(html: String, selector: String, value: String) -> Result<String> {
    let mut tree = Tree::parse(&html);
    let h = first_match(&tree, &selector)?;
    view::select_option(&mut tree, h, &value);
    Ok(serialize_inner(&tree, tree.root()))
}

fn intent_json(intent: view::ClickIntent) -> String {
    match intent {
        view::ClickIntent::Navigate(url) => json!({ "action": "navigate", "url": url }).to_string(),
        view::ClickIntent::Submit(s) => json!({
            "action": "submit", "method": s.method, "url": s.url,
            "body": s.body, "contentType": s.content_type,
        })
        .to_string(),
        view::ClickIntent::Inert => json!({ "action": "inert" }).to_string(),
    }
}

/// Resolve what clicking the first `selector` match does (no JS): JSON
/// `{action:"navigate",url}` / `{action:"submit",...}` / `{action:"inert"}`.
#[napi]
pub fn click(html: String, selector: String, base_url: String) -> Result<String> {
    let tree = parsed(&html);
    let h = first_match(&tree, &selector)?;
    Ok(intent_json(view::click_intent(&tree, h, &base_url)))
}

// Node-handle action variants (back locator-scoped actions; work for getBy too).

#[napi]
pub fn fill_node(html: String, node: u32, value: String) -> String {
    let node = Handle::from_raw(node);
    let mut tree = Tree::parse(&html);
    view::fill_value(&mut tree, node, &value);
    serialize_inner(&tree, tree.root())
}

#[napi]
pub fn set_checked_node(html: String, node: u32, on: bool) -> String {
    let node = Handle::from_raw(node);
    let mut tree = Tree::parse(&html);
    view::set_checked(&mut tree, node, on);
    serialize_inner(&tree, tree.root())
}

#[napi]
pub fn select_option_node(html: String, node: u32, value: String) -> String {
    let node = Handle::from_raw(node);
    let mut tree = Tree::parse(&html);
    view::select_option(&mut tree, node, &value);
    serialize_inner(&tree, tree.root())
}

#[napi]
pub fn click_node(html: String, node: u32, base_url: String) -> String {
    let node = Handle::from_raw(node);
    intent_json(view::click_intent(&parsed(&html), node, &base_url))
}

// --- async: fetch + crawl ---------------------------------------------------

/// Process-shared HTTP client so connections + TLS sessions are pooled across
/// every `fetchHtml`/`request`/`goto` (without it, each fetch paid a fresh TLS
/// handshake — the dominant per-page cost in a multi-page crawl).
fn shared_client() -> &'static turbo_surf_core::http_backend::Client {
    static CLIENT: std::sync::OnceLock<turbo_surf_core::http_backend::Client> =
        std::sync::OnceLock::new();
    CLIENT.get_or_init(build_client)
}

// Opaque native handles share profile state across HTTP and V8 workers.
#[derive(Clone, Default)]
pub(crate) struct RequestState {
    pub(crate) client_hints: ClientHints,
    pub(crate) storage: turbo_surf_render::BrowserStorage,
    pub(crate) document_images: document_images::DocumentImages,
}
fn request_states() -> &'static std::sync::Mutex<std::collections::HashMap<u32, RequestState>> {
    static STATES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u32, RequestState>>,
    > = std::sync::OnceLock::new();
    STATES.get_or_init(Default::default)
}

#[napi]
pub fn request_state_configure(id: u32, options_json: String) -> Result<()> {
    request_state(Some(id))?
        .storage
        .configure_emulation(&options_json)
        .map_err(Error::from_reason)
}

#[napi]
pub fn request_state_import_storage(id: u32, origins_json: String) -> Result<()> {
    request_state(Some(id))?
        .storage
        .import_local_storage_state(&origins_json)
        .map_err(Error::from_reason)
}

#[napi]
pub fn request_state_storage(id: u32) -> Result<String> {
    request_state(Some(id))?
        .storage
        .local_storage_state()
        .map_err(Error::from_reason)
}

#[napi]
pub fn request_state_set_offline(id: u32, offline: bool) -> Result<()> {
    request_state(Some(id))?.client_hints.set_offline(offline);
    Ok(())
}

#[napi]
pub fn request_state_new_api(parent_context_id: Option<u32>) -> Result<u32> {
    new_request_state(parent_context_id, true)
}

#[napi]
pub fn request_state_new(parent_context_id: Option<u32>) -> Result<u32> {
    new_request_state(parent_context_id, false)
}

fn new_request_state(parent_context_id: Option<u32>, independent_network: bool) -> Result<u32> {
    let state = match parent_context_id {
        Some(parent) => {
            let parent = request_state(Some(parent))?;
            RequestState {
                client_hints: if independent_network {
                    parent.client_hints.with_independent_network_conditions()
                } else {
                    parent.client_hints
                },
                storage: parent.storage.new_tab().map_err(Error::from_reason)?,
                document_images: Default::default(),
            }
        }
        None => RequestState::default(),
    };
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let id = NEXT
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |id| id.checked_add(1),
        )
        .map_err(|_| Error::from_reason("request state handles exhausted"))?;
    request_states()
        .lock()
        .map_err(|_| Error::from_reason("request state registry poisoned"))?
        .insert(id, state);
    Ok(id)
}

#[napi]
pub fn request_state_close(id: u32) -> Result<()> {
    let removed = request_states()
        .lock()
        .map_err(|_| Error::from_reason("request state registry poisoned"))?
        .remove(&id);
    if let Some(state) = removed {
        state.document_images.clear();
    }
    Ok(())
}

pub(crate) fn request_state(id: Option<u32>) -> Result<RequestState> {
    match id {
        None => Ok(RequestState::default()),
        Some(id) => request_states()
            .lock()
            .map_err(|_| Error::from_reason("request state registry poisoned"))?
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::from_reason("no such request state")),
    }
}

fn request_context(raw: Option<&str>) -> Result<RequestContext> {
    let Some(raw) = raw else {
        return Ok(RequestContext::default());
    };
    let value: Value = serde_json::from_str(raw).map_err(|e| Error::from_reason(e.to_string()))?;
    let source = value["source"].as_str();
    let destination = match value["destination"].as_str() {
        None | Some("document") => Destination::Document,
        Some("iframe") => Destination::Iframe,
        Some("script") => Destination::Script,
        Some("style") => Destination::Style,
        Some("image") => Destination::Image,
        Some("empty") => Destination::Empty,
        _ => return Err(Error::from_reason("invalid request destination")),
    };
    if destination == Destination::Document {
        let mut context = RequestContext::navigation(
            source.map(str::to_owned),
            value["userActivation"].as_bool().unwrap_or(true),
        );
        if let Some(policy) = value["referrerPolicy"]
            .as_str()
            .and_then(turbo_surf_core::referrer_policy::ReferrerPolicy::parse)
        {
            context.referrer_policy = policy;
        }
        return Ok(context);
    }
    let mode = match value["mode"].as_str() {
        Some("cors") => RequestMode::Cors,
        Some("same-origin") => RequestMode::SameOrigin,
        Some("navigate") => RequestMode::Navigate,
        None | Some("no-cors") => RequestMode::NoCors,
        _ => return Err(Error::from_reason("invalid request mode")),
    };
    let mut context = RequestContext::resource(source.unwrap_or(""), destination, mode);
    context.source = source.map(str::to_owned);
    Ok(context)
}

fn browsing_cache_partition(context: &RequestContext, target: &str) -> String {
    let top = if context.destination == Destination::Document {
        target
    } else {
        context
            .top_level_source
            .as_deref()
            .or(context.source.as_deref())
            .unwrap_or(target)
    };
    let source = if context.destination == Destination::Document {
        target
    } else {
        context.source.as_deref().unwrap_or(top)
    };
    format!(
        "{}\n{}\n0\n0",
        turbo_surf_core::request_context::schemeful_site(top).unwrap_or_default(),
        turbo_surf_core::request_context::schemeful_site(source)
            .or_else(|| turbo_surf_core::request_context::schemeful_site(top))
            .unwrap_or_default(),
    )
}

async fn do_fetch(
    url: &str,
    method: Option<String>,
    body: Option<String>,
    cookies: Option<String>,
) -> Result<String> {
    do_fetch_headers(
        url, method, body, cookies, None, false, None, None, None, None, None, None,
    )
    .await
}

/// `do_fetch` plus extra request headers (JSON object) — backs the shim's
/// `page.setExtraHTTPHeaders` / context `extraHTTPHeaders` (real, not a no-op).
#[allow(clippy::too_many_arguments)]
async fn do_fetch_headers(
    url: &str,
    method: Option<String>,
    body: Option<String>,
    cookies: Option<String>,
    headers_json: Option<String>,
    bypass_consent: bool,
    request_state_id: Option<u32>,
    context_json: Option<String>,
    body_bytes: Option<Buffer>,
    max_redirects: Option<u32>,
    no_cache: Option<bool>,
    max_bytes: Option<u32>,
) -> Result<String> {
    let mut jar = cookies
        .as_deref()
        .map(turbo_surf_core::cookies::CookieJar::from_storage_state);
    let headers = headers_json
        .as_deref()
        .and_then(|h| serde_json::from_str::<BTreeMap<String, String>>(h).ok())
        .unwrap_or_default();
    let RequestState {
        client_hints,
        storage,
        ..
    } = request_state(request_state_id)?;
    let client_hints = storage.client_hints(client_hints);
    let headers = storage.request_headers(headers);
    let auth_credentials = storage.http_credentials();
    let storage_effects = storage.response_storage_effects();
    let http_cache = storage.http_cache();
    // Network jobs need native backing, not the tab/profile owner.
    drop(storage);
    let context = request_context(context_json.as_deref())?;
    let cache_partition = browsing_cache_partition(&context, url);
    let response_metadata = std::sync::Mutex::new(
        turbo_surf_render::DocumentResponseMetadata::from_request(200, &context, url),
    );
    let response_policy =
        |context: &RequestContext, target: &str, _headers: &[(String, String)]| {
            *response_metadata.lock().unwrap() =
                turbo_surf_render::DocumentResponseMetadata::from_request(200, context, target);
            true
        };
    let request_hops = std::sync::Mutex::new(Vec::<Value>::new());
    let request_body = body_bytes
        .as_ref()
        .map(|bytes| bytes.to_vec())
        .or_else(|| body.as_ref().map(|body| body.as_bytes().to_vec()));
    let request_method = method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    let before_request = |_context: RequestContext,
                          target: String,
                          method: String,
                          headers: BTreeMap<String, String>|
     -> turbo_surf_core::net::BeforeRequestFuture {
        let body = (method == request_method)
            .then(|| request_body.clone())
            .flatten();
        request_hops.lock().unwrap().push(
            json!({"url":target,"method":method,"request":{"headers":headers,"bodyBytes":body}}),
        );
        Box::pin(async { Ok(Default::default()) })
    };
    let opts = FetchOptions {
        http_credentials: auth_credentials.as_ref(),
        max_bytes: max_bytes.map(|bytes| bytes as usize),
        method,
        body,
        body_bytes: body_bytes.map(|bytes| bytes.to_vec()),
        max_redirects: max_redirects.map(|count| count as usize),
        cache_mode: if no_cache.unwrap_or(false) {
            turbo_surf_core::http_cache::CacheMode::NoStore
        } else {
            Default::default()
        },
        redirect: max_redirects.map(|count| {
            if count == 0 {
                turbo_surf_core::net::RedirectMode::Manual
            } else {
                turbo_surf_core::net::RedirectMode::Follow
            }
        }),
        headers,
        context: Some(context),
        response_policy: Some(&response_policy),
        before_request: Some(&before_request),
        response_side_effects: Some(storage_effects.as_ref()),
        http_cache: Some(&http_cache),
        cache_partition,
        client_hints: Some(&client_hints),
        allow_non_html: true,
        jar: jar.as_mut(),
        client: Some(shared_client()),
        bypass_consent,
        ..Default::default()
    };
    let res = net_fetch(url, opts)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let cookie_state = jar
        .as_ref()
        .map(|j| j.storage_state())
        .unwrap_or_else(|| "[]".to_string());
    Ok(json!({
        "html": res.html,
        "bodyBytes": res.body_bytes,
        "finalUrl": res.final_url,
        "status": res.status,
        "statusText": res.status_text,
        "referrer": response_metadata.lock().unwrap().referrer,
        "headers": res.headers,
        "redirected": res.redirected,
        "contentType": res.content_type,
        "cookies": cookie_state,
        "requests": request_hops.into_inner().unwrap(),
    })
    .to_string())
}

/// Fetch a URL (GET); returns JSON `{ html, finalUrl, status, redirected, cookies }`.
#[napi]
pub async fn fetch_html(url: String) -> Result<String> {
    do_fetch(&url, None, None, None).await
}

/// Allocate a document-owned image handoff; replacing it retires pending captures.
#[napi]
pub fn request_state_image_document(id: u32, source: String) -> Result<u32> {
    request_state(Some(id))?
        .document_images
        .begin(source)
        .ok_or_else(|| Error::from_reason("image document handles exhausted"))
}

/// Release only the addressed static document's retained native response bodies.
#[napi]
pub fn request_state_discard_image_document(id: u32, token: u32) -> Result<()> {
    request_state(Some(id))?.document_images.discard(token);
    Ok(())
}

/// Fetch a URL as raw bytes (no charset decode) → a `Buffer`. For binary
/// resources — images for `screenshotWithAssets` — that a `fetchHtml` string
/// would corrupt. Uses the shared pooled client; non-HTML content types allowed.
///
/// Sends Chrome's image `Accept` (the image destination's: `image/jxl,image/avif,…`)
/// when the addon is built with its default `avif` and `jxl` features, which paint
/// AVIF and JPEG XL. Without one of them the request advertises only formats the
/// screenshot raster paints (PNG/JPEG/WebP/GIF/SVG, plus whichever of JPEG XL / AVIF is
/// built), so a content-negotiating CDN (`f_auto` on Nike/Cloudinary/etc.) falls back
/// to WebP instead of serving an image that would paint as a placeholder.
#[napi]
pub async fn fetch_bytes(
    url: String,
    request_state_id: Option<u32>,
    source_url: Option<String>,
    cookies: Option<String>,
    image_document: Option<u32>,
) -> Result<Buffer> {
    let mut headers = std::collections::BTreeMap::new();
    if let Some(accept) = turbo_surf_core::request_context::paintable_image_accept(
        cfg!(feature = "avif"),
        cfg!(feature = "jxl"),
    ) {
        headers.insert("accept".to_string(), accept);
    }
    let RequestState {
        client_hints,
        storage,
        document_images,
    } = request_state(request_state_id)?;
    let client_hints = storage.client_hints(client_hints);
    let headers = storage.request_headers(headers);
    let auth_credentials = storage.http_credentials();
    let storage_effects = storage.response_storage_effects();
    let http_cache = storage.http_cache();
    drop(storage);
    let mut jar = cookies
        .as_deref()
        .map(turbo_surf_core::cookies::CookieJar::from_storage_state);
    let mut context = RequestContext::resource(
        source_url.as_deref().unwrap_or(""),
        Destination::Image,
        RequestMode::NoCors,
    );
    context.source = source_url.clone();
    let redirected = std::sync::atomic::AtomicBool::new(false);
    let observe_request = |_: &str, is_redirect: bool| {
        redirected.fetch_or(is_redirect, std::sync::atomic::Ordering::Relaxed);
        true
    };
    let cache_partition = browsing_cache_partition(&context, &url);
    let opts = FetchOptions {
        http_credentials: auth_credentials.as_ref(),
        allow_non_html: true,
        client: Some(shared_client()),
        headers,
        client_hints: Some(&client_hints),
        response_side_effects: Some(storage_effects.as_ref()),
        http_cache: Some(&http_cache),
        cache_partition,
        context: Some(context),
        request_policy: Some(&observe_request),
        jar: jar.as_mut(),
        ..Default::default()
    };
    let response = turbo_surf_core::net::fetch_typed_bytes(&url, opts)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let bytes =
        if image_document.is_some() && !redirected.load(std::sync::atomic::Ordering::Relaxed) {
            let bytes = response.bytes.clone();
            document_images.record(
                image_document,
                source_url.as_deref().unwrap_or(""),
                &url,
                response,
            );
            bytes
        } else {
            response.bytes
        };
    Ok(Buffer::from(bytes))
}

/// Fetch with an explicit method/body (e.g. a POST form submission).
#[napi]
pub async fn request(url: String, method: String, body: Option<String>) -> Result<String> {
    do_fetch(&url, Some(method), body, None).await
}

/// Fetch carrying a `storageState` cookie string in, and the updated state out
/// (Set-Cookie ingested) — cookie persistence across navigations.
#[napi]
#[allow(clippy::too_many_arguments)]
pub async fn fetch_with_cookies(
    url: String,
    cookies: String,
    method: Option<String>,
    body: Option<String>,
    headers: Option<String>,
    bypass_consent: Option<bool>,
    request_state_id: Option<u32>,
    context_json: Option<String>,
    body_bytes: Option<Buffer>,
    max_redirects: Option<u32>,
    no_cache: Option<bool>,
    timeout_ms: Option<u32>,
    max_bytes: Option<u32>,
) -> Result<String> {
    let fetch = do_fetch_headers(
        &url,
        method,
        body,
        Some(cookies),
        headers,
        bypass_consent.unwrap_or(false),
        request_state_id,
        context_json,
        body_bytes,
        max_redirects,
        no_cache,
        max_bytes,
    );
    match timeout_ms.filter(|timeout| *timeout > 0) {
        Some(timeout) => {
            tokio::time::timeout(std::time::Duration::from_millis(timeout as u64), fetch)
                .await
                .map_err(|_| Error::from_reason(format!("navigation timeout after {timeout}ms")))?
        }
        None => fetch.await,
    }
}

fn record_json(r: &Record) -> Value {
    json!({
        "url": r.url, "status": r.status, "depth": r.depth,
        "title": r.title, "links": r.links, "error": r.error, "items": r.items,
    })
}

fn crawl_options(opts: &Value) -> CrawlOptions {
    let start = opts
        .get("start")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let u = |k: &str, d: u64| opts.get(k).and_then(Value::as_u64).unwrap_or(d);
    let concurrency = u("concurrency", 4) as usize;
    CrawlOptions {
        start,
        max_pages: u("maxPages", 100) as usize,
        max_depth: u("maxDepth", 3) as usize,
        concurrency,
        // default per-host to the global cap; politeness off unless asked. These let
        // a benchmark match a competitor's fairness settings exactly.
        per_host_concurrency: u("perHostConcurrency", concurrency as u64) as usize,
        politeness_ms: u("politenessMs", 0),
        same_host_only: opts
            .get("sameHost")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        ..Default::default()
    }
}

/// Crawl from `optsJson` (`{ start:[…], maxPages?, maxDepth?, concurrency?,
/// sameHost?, itemSelector? }`); returns a JSON array of page records. When
/// `itemSelector` is set, each record's `items` is the count of matching elements
/// on that page (extraction-during-crawl, for the crawler benchmark's parity metric).
#[napi]
pub async fn crawl(opts_json: String) -> Result<String> {
    let opts_value: Value =
        serde_json::from_str(&opts_json).map_err(|e| Error::from_reason(e.to_string()))?;
    let opts = crawl_options(&opts_value);
    let item_selector = opts_value
        .get("itemSelector")
        .and_then(Value::as_str)
        .map(str::to_string);
    let nav = TurboNavigator::default().with_item_selector(item_selector);
    let recs = run_crawl(opts, Arc::new(nav)).await;
    let arr: Vec<Value> = recs.iter().map(record_json).collect();
    Ok(Value::Array(arr).to_string())
}

#[cfg(test)]
mod export_tests {
    #[test]
    fn image_assets_task_is_available_from_the_crate_root_without_a_live_session() {
        // Creating an asynchronous asset read must not dispatch before NAPI schedules it.
        drop(crate::live_image_assets(u32::MAX, "[]".to_owned()));
    }
}

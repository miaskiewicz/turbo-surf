//! Actual native layout behind CSSOM reads. Each read captures current native
//! tree/CSS state; no public getters or page-installed layout cache participates.
use crate::live_layout_media::{HostMedia, ViewportMedia};
use crate::live_layout_resources::{Query, QueryKind};
use deno_core::{op2, v8};
use deno_error::JsErrorBox;
use serde::Serialize;
use turbo_dom_layout::cssom_view::metrics::{ClientMetrics, OffsetSize};
use turbo_dom_layout::image::{ImageResolver, Intrinsic};
use turbo_dom_layout::layout_snapshot::SnapshotInputs;
use turbo_dom_layout::text::SystemFontPolicy;
use turbo_dom_layout::{Diagnostics, FontRegistry, ImageCtx};

#[path = "live_layout_collection.rs"]
mod collection;
pub(crate) use collection::Guard as McpCollection;
#[path = "live_layout_layer_capture.rs"]
pub(crate) mod layer_capture;

// FontFace bytes and shaping caches are thread-safe and contain no V8 roots.
// Loading every installed font per isolate thread multiplies native memory, so
// live layout shares turbo-dom-layout's process-wide HTML-policy registry.
fn system_fonts() -> &'static std::sync::OnceLock<FontRegistry> {
    FontRegistry::system_cell(SystemFontPolicy::Html)
}

// Native font discovery is process startup work, not part of a trusted input turn.
// Geometry installation primes this same immutable registry before page execution.
pub(crate) fn initialize_system_fonts() -> &'static FontRegistry {
    FontRegistry::system(SystemFontPolicy::Html)
}

/// The shared system registry if font discovery already ran (no discovery here).
pub(crate) fn loaded_system_fonts() -> Option<&'static FontRegistry> {
    system_fonts().get()
}

pub(crate) async fn initialize_system_fonts_async() -> Result<(), String> {
    if system_fonts().get().is_some() {
        return Ok(());
    }
    // Cold discovery must leave a current-thread runtime free to retire pooled
    // connections while preserving the eager cache before any guest turn.
    tokio::task::spawn_blocking(|| {
        initialize_system_fonts();
    })
    .await
    .map_err(|error| format!("Native font initialization failed: {error}"))
}

#[derive(PartialEq)]
struct CacheKey {
    state: LayoutStateKey,
    resource_query: Option<Query>,
}

impl CacheKey {
    fn admits(&self, requested: &Self) -> bool {
        self.state == requested.state
            && (self.resource_query.is_none() || self.resource_query == requested.resource_query)
    }
}

#[derive(PartialEq)]
enum DocumentInputVersion {
    Full(u64),
    Connected(turbo_dom_browser_env::host_internals::DocumentCheckpoint),
}

fn document_input_version(
    scope: &mut v8::PinScope<'_, '_>,
    input: &crate::live_layout_dom::NativeLayoutInput<'_>,
) -> DocumentInputVersion {
    // The input retains an owner witness, which may be an Element rather than a Document.
    let _owner = turbo_dom_browser_env::host_internals::enter_document_of(scope, input.document);
    let checkpoint = crate::live_layout_dom::current_document_checkpoint(scope);
    checkpoint.map_or(
        DocumentInputVersion::Full(input.tree.capture.tree_version),
        DocumentInputVersion::Connected,
    )
}

#[derive(PartialEq)]
struct LayoutStateKey {
    realm: u64,
    document: u32,
    version: DocumentInputVersion,
    width: u32,
    height: u32,
    layout_scale: u32,
    host: HostMedia,
    rules: Vec<crate::live_stylesheets::ActiveRule>,
    composition: Vec<(u32, Vec<u32>)>,
    inline_policy: Vec<(u32, String)>,
    /// The document's loaded-image epoch: a finished load resizes its replaced box.
    images: u64,
    fonts: u64,
}
/// Natural sizes of the images surf's loader has decoded, per document and raw `src`
/// attribute (turbo-dom-layout names an `<img>` box's image by that string). Live layout
/// sizes a replaced `<img>` from it as Chrome does once the image has loaded; until then
/// (and for a broken image) the box has no intrinsic size.
#[derive(Default)]
struct LoadedImages {
    epoch: u64,
    sizes: std::rc::Rc<std::collections::HashMap<String, Intrinsic>>,
}
// Native document IDs repeat across isolates; the owning context also owns its sizes.
type LoadedImageState = std::rc::Rc<std::cell::RefCell<LoadedImages>>;
struct LoadedImageResolver(std::rc::Rc<std::collections::HashMap<String, Intrinsic>>);
impl ImageResolver for LoadedImageResolver {
    fn resolve(&self, _name: &str) -> Option<&[u8]> {
        None
    }
    fn intrinsic(&self, name: &str) -> Option<Intrinsic> {
        self.0.get(name).copied()
    }
}
fn loaded_images(context: Option<v8::Local<v8::Context>>) -> (u64, LoadedImageResolver) {
    let state = context.and_then(|context| context.get_slot::<std::cell::RefCell<LoadedImages>>());
    match state {
        Some(state) => {
            let state = state.borrow();
            (state.epoch, LoadedImageResolver(state.sizes.clone()))
        }
        None => (0, LoadedImageResolver(Default::default())),
    }
}
pub(crate) fn screenshot_image_metadata(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
) -> std::rc::Rc<std::collections::HashMap<String, Intrinsic>> {
    let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, document);
    let context = turbo_dom_browser_env::host_internals::current_document_context(scope);
    loaded_images(context).1 .0
}

pub(crate) fn clear_document_images(scope: &mut v8::PinScope, document: v8::Local<v8::Object>) {
    crate::runtime::resident_image_assets::clear_document(scope, document);
    let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, document);
    let Some(context) = turbo_dom_browser_env::host_internals::current_document_context(scope)
    else {
        return;
    };
    if let Some(state) = context.get_slot::<std::cell::RefCell<LoadedImages>>() {
        let mut state = state.borrow_mut();
        if !state.sizes.is_empty() {
            state.sizes = Default::default();
            state.epoch += 1;
        }
    }
}

/// Record the outcome of an `<img>` load (`src` is its raw attribute): a decoded image's
/// natural size, or none for a broken one. `ratio` (else 0) is a viewBox-only SVG's
/// natural aspect ratio from `image::probe_natural`: such an image has no natural size
/// for layout and sizes from its container and the ratio, as in Chrome (turbo-surf#161).
#[op2(fast)]
pub(crate) fn op_live_image_loaded(
    scope: &mut v8::PinScope,
    image: v8::Local<v8::Object>,
    #[string] src: String,
    width: u32,
    height: u32,
    ratio: f64,
) {
    let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, image);
    let Some(context) = turbo_dom_browser_env::host_internals::current_document_context(scope)
    else {
        return;
    };
    let state: LoadedImageState = context
        .get_slot::<std::cell::RefCell<LoadedImages>>()
        .unwrap_or_else(|| {
            let state = LoadedImageState::default();
            context.set_slot(state.clone());
            state
        });
    let size = (width > 0 && height > 0).then(|| {
        if ratio > 0.0 && ratio.is_finite() {
            Intrinsic::ratio_only(width, height, ratio as f32, true)
        } else {
            Intrinsic::new(width, height, true)
        }
    });
    let mut entry = state.borrow_mut();
    if entry.sizes.get(&src) != size.as_ref() {
        let sizes = std::rc::Rc::make_mut(&mut entry.sizes);
        match size {
            Some(size) => sizes.insert(src, size),
            None => sizes.remove(&src),
        };
        entry.epoch += 1;
    }
}
struct LayoutView {
    snapshot: turbo_dom_layout::layout_snapshot::LayoutSnapshot,
    styles: turbo_dom_layout::cssom_view::scroll::SourceStyles,
    omitted: std::collections::HashSet<turbo_dom_layout::layout_snapshot::SourceId>,
    quirks: bool,
    body: Option<turbo_dom_layout::layout_snapshot::SourceId>,
    /// `@font-face` families this layout used, and whether the realm's font loader
    /// has been told (a cached view still reports once a loader exists).
    fonts: Vec<String>,
    fonts_reported: std::cell::Cell<bool>,
}
impl LayoutView {
    fn zoom(&self, id: turbo_dom_layout::layout_snapshot::SourceId) -> f32 {
        self.styles.get(&id).map_or(1.0, |entry| entry.zoom)
    }
    /// CSSOM View: the standards root and the quirks-mode body report the
    /// viewport's client size (excluding scrollbars), never their own box.
    fn viewport_client(&self, id: turbo_dom_layout::layout_snapshot::SourceId) -> bool {
        if self.quirks {
            self.body == Some(id)
        } else {
            turbo_dom_layout::cssom_view::scroll::is_root(&self.styles, id)
        }
    }
    /// Whether an element's scroll APIs address the viewport (the scrolling
    /// element): the standards root, or a quirks body that is not itself a
    /// scroll container.
    fn addresses_viewport(&self, id: turbo_dom_layout::layout_snapshot::SourceId) -> bool {
        use turbo_dom_layout::cssom_view::scroll as scrolling;
        if self.quirks {
            self.body == Some(id) && !scrolling::element_scroller(&self.styles, id)
        } else {
            scrolling::is_root(&self.styles, id)
        }
    }
}
struct CacheEntry {
    key: CacheKey,
    snapshot: std::rc::Rc<LayoutView>,
}
thread_local! {static LAYOUT_CACHE:std::cell::RefCell<std::collections::VecDeque<CacheEntry>>=const {std::cell::RefCell::new(std::collections::VecDeque::new())};}
#[derive(Clone, Copy)]
pub(crate) struct Viewport {
    realm: u64,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) device_scale: f64,
    pub(crate) layout_scale: f32,
    host: HostMedia,
}
impl crate::live_stylesheets::Conditions for Viewport {
    fn media(&self, query: &str) -> Result<bool, String> {
        ViewportMedia {
            width: self.width,
            height: self.height,
            initial_font_size: 16.0,
            device_scale: self.device_scale as f32,
            host: self.host,
        }
        .matches(query)
    }
    fn supports(&self, condition: &str) -> Result<bool, String> {
        crate::live_layout_supports::matches(condition)
    }
}

const VIEWPORT_PENDING: &str = "native layout viewport was not captured";

pub(crate) fn viewport<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<std::rc::Rc<Viewport>, String> {
    let value = viewport_at_depth(scope, context, 0)?;
    emulated_viewport(scope, context, value)
}

/// Capture the same native dimensions exposed by CSSOM, never guest getters.
pub(crate) fn request_viewport<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<[u32; 2], String> {
    let viewport = viewport(scope, context)?;
    Ok([viewport.width.ceil() as u32, viewport.height.ceil() as u32])
}

fn emulated_viewport<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    value: std::rc::Rc<Viewport>,
) -> Result<std::rc::Rc<Viewport>, String> {
    let host = effective_media(scope, value.host);
    synchronize_media(scope, context, host)?;
    if host == value.host {
        return Ok(value);
    }
    Ok(std::rc::Rc::new(Viewport { host, ..*value }))
}

/// The effective host media the context's computed-style caches were filled under.
struct ObservedMedia(HostMedia);

fn effective_media(scope: &mut v8::PinScope, host: HostMedia) -> HostMedia {
    deno_core::JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<crate::runtime::BrowserStorage>()
        .with_emulation(|options| host.emulated(options))
}

/// Record the media a new realm starts under, before authored code computes a style.
/// Without it the first geometry read sees an unknown environment and drops every
/// computed style the page warmed, although no media changed. A realm that already
/// has a record keeps it, so a real change still invalidates.
fn observe_initial_media(
    scope: &mut v8::PinScope,
    context: v8::Local<v8::Context>,
    host: HostMedia,
) {
    if context.get_slot::<ObservedMedia>().is_none() {
        let effective = effective_media(scope, host);
        context.set_slot(std::rc::Rc::new(ObservedMedia(effective)));
    }
}

fn synchronize_media<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    host: HostMedia,
) -> Result<(), String> {
    if context
        .get_slot::<ObservedMedia>()
        .is_some_and(|observed| observed.0 == host)
    {
        return Ok(());
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    crate::browser_env::run_engine_script(scope, "__tsNs.invalidateComputedStyles();")
        .ok_or("Native media cache invalidation failed")?;
    context.set_slot(std::rc::Rc::new(ObservedMedia(host)));
    Ok(())
}
fn synchronize_element_media<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<(), String> {
    let _owner = turbo_dom_browser_env::host_internals::enter_document_of(scope, receiver);
    let context = turbo_dom_browser_env::host_internals::current_document_context(scope)
        .ok_or("Native media owner unavailable")?;
    let Some(value) = context.get_slot::<Viewport>() else {
        return Ok(());
    };
    let host = effective_media(scope, value.host);
    synchronize_media(scope, context, host)
}

fn viewport_at_depth<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    depth: usize,
) -> Result<std::rc::Rc<Viewport>, String> {
    if depth > 12 {
        return Err("native frame viewport hierarchy exceeds its depth limit".into());
    }
    let current = context.get_slot::<Viewport>().ok_or(VIEWPORT_PENDING)?;
    let [width, height] = if crate::runtime::native_frame_is_retired(context) {
        [0.0; 2]
    } else if let Some(host) = crate::runtime::native_frame_layout_host(scope, context) {
        frame_content_size(scope, host, depth + 1)?
    } else {
        return Ok(current);
    };
    if current.width == width && current.height == height {
        return Ok(current);
    }
    let mut updated = *current;
    updated.width = width;
    updated.height = height;
    let updated = std::rc::Rc::new(updated);
    context.set_slot(updated.clone());
    Ok(updated)
}

fn frame_content_size<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    host: v8::Local<'s, v8::Object>,
    depth: usize,
) -> Result<[f32; 2], String> {
    let mut input = crate::live_layout_dom::capture(scope, host)?;
    if !input.connected || !input.browsing_context {
        return Ok([0.0; 2]);
    }
    let context = input
        .owner_context
        .ok_or("frame layout owner unavailable")?;
    let viewport = viewport_at_depth(scope, context, depth)?;
    let viewport = emulated_viewport(scope, context, viewport)?;
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
    let source = view
        .snapshot
        .source(id)
        .ok_or("frame layout source unavailable")?;
    if source.excluded_from_layout || view.omitted.contains(&id) {
        return Ok([0.0; 2]);
    }
    let used = source
        .fragment_indices
        .iter()
        .find_map(|&index| {
            let fragment = &view.snapshot.fragments()[index];
            (fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox)
                .then_some(fragment.used_box)
                .flatten()
        })
        .ok_or("frame content box unavailable")?;
    // Child browsing-context viewports are snapped to the parent's layout pixel
    // grid; transforms and border/padding remain outside that content surface.
    let snap = |value: f32| (value * viewport.layout_scale + 0.5).floor() / viewport.layout_scale;
    Ok([snap(used.content_width), snap(used.content_height)])
}
/// The rendered box an `<img>`'s `width`/`height`/`x`/`y` IDL attributes read (turbo-dom#26,
/// the binding's `imageHost.setLayoutQuery`).
#[derive(Serialize)]
pub(crate) struct ImageBox {
    width: i32,
    height: i32,
    x: i32,
    y: i32,
}
/// `None` while the image is not being rendered (disconnected, no browsing context,
/// `display:none` on it or an ancestor, `display:contents`); else Blink's answers: the
/// content box pixel-snapped at its offset in the border box and adjusted for zoom
/// (`AdjustForAbsoluteZoom::AdjustInt`), and the border box's untransformed document
/// position truncated to an integer.
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_image_box<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<ImageBox>, JsErrorBox> {
    image_box(scope, receiver).map_err(JsErrorBox::generic)
}
/// A rendered element's first border-box fragment with its used box metrics, the layout
/// it came from and its source id; `None` while the element has no box (disconnected, no
/// browsing context, `display:none` on it or an ancestor, `display:contents`).
type RenderedBox = (
    std::rc::Rc<LayoutView>,
    turbo_dom_layout::layout_snapshot::SourceId,
    turbo_dom_layout::layout_snapshot::Rect,
    turbo_dom_layout::layout_snapshot::UsedBoxMetrics,
);
fn rendered_box<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<RenderedBox>, String> {
    rendered_box_with_query(scope, receiver, None)
}
fn rendered_box_with_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    query: Option<QueryKind>,
) -> Result<Option<RenderedBox>, String> {
    let mut input = crate::live_layout_dom::capture(scope, receiver)?;
    if let Some(kind) = query {
        set_resource_query(&mut input, kind);
    }
    if !input.connected || !input.browsing_context {
        return Ok(None);
    }
    let context = input
        .owner_context
        .ok_or("native layout owner realm unavailable")?;
    let viewport = viewport(scope, context)?;
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
    let Some(source) = view.snapshot.source(id) else {
        return Ok(None);
    };
    let contents = view
        .styles
        .get(&id)
        .is_some_and(|entry| entry.style.get("display") == Some("contents"));
    if source.excluded_from_layout || view.omitted.contains(&id) || contents {
        return Ok(None);
    }
    let found = source.fragment_indices.iter().find_map(|&index| {
        let fragment = &view.snapshot.fragments()[index];
        (fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox)
            .then_some(fragment.used_box.map(|used| (fragment.rect, used)))
            .flatten()
    });
    Ok(found.map(|(rect, used)| (view.clone(), id, rect, used)))
}
fn image_box<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<ImageBox>, String> {
    let Some((view, id, rect, used)) = rendered_box(scope, receiver)? else {
        return Ok(None);
    };
    let zoom = view.zoom(id);
    let snapped = |offset: f32, size: f32| (offset + size).round() as i32 - offset.round() as i32;
    Ok(Some(ImageBox {
        width: adjust_int(
            snapped(used.border.left + used.padding.left, used.content_width),
            zoom,
        ),
        height: adjust_int(
            snapped(used.border.top + used.padding.top, used.content_height),
            zoom,
        ),
        x: rect.x as i32,
        y: rect.y as i32,
    }))
}
/// The binding's `layoutUsedSize(element)` (turbo-dom#316, #353): [border-box width,
/// border-box height, content-box width, content-box height, font size] in the element's
/// unzoomed CSS px, the used values getComputedStyle reports for width / height and
/// resolves `%` / `em` translates against; `None` for an element without a box of its own
/// (a non-atomic inline fragment included).
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_element_used_size<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<[f64; 5]>, JsErrorBox> {
    let rendered = rendered_box_with_query(scope, receiver, Some(QueryKind::LocalBox))
        .map_err(JsErrorBox::generic)?;
    Ok(rendered.and_then(|(view, id, rect, used)| used_size(&view, id, rect, used)))
}
fn used_size(
    view: &LayoutView,
    id: turbo_dom_layout::layout_snapshot::SourceId,
    rect: turbo_dom_layout::layout_snapshot::Rect,
    used: turbo_dom_layout::layout_snapshot::UsedBoxMetrics,
) -> Option<[f64; 5]> {
    if used.inline_fragment {
        return None;
    }
    let zoom = f64::from(view.zoom(id));
    let font_size = view
        .styles
        .get(&id)
        .and_then(|entry| entry.style.get("font-size"))
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(16.0 * zoom);
    let unzoom = |size: f32| f64::from(size) / zoom;
    Some([
        unzoom(rect.width),
        unzoom(rect.height),
        unzoom(used.content_width),
        unzoom(used.content_height),
        font_size / zoom,
    ])
}
#[derive(Serialize)]
pub(crate) struct Geometry {
    bounds: [f32; 4],
    rects: Vec<[f32; 4]>,
    client: ClientMetrics,
    offset: OffsetSize,
}
// Viewport client extents are host viewport metrics, not animated tree boxes.
// As in window_viewport.js, this engine draws no classic scrollbars to subtract.
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_viewport_client<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<[i32; 2]>, JsErrorBox> {
    viewport_client(scope, receiver).map_err(JsErrorBox::generic)
}
fn viewport_client<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<[i32; 2]>, String> {
    use turbo_dom_browser_env::host_internals::{enter_document_of, handle_of, with_tree};
    let _document = enter_document_of(scope, receiver);
    let handle = handle_of(scope, receiver).ok_or("Illegal invocation")?;
    let candidate = with_tree(|tree| {
        tree.parent(handle)
            .is_some_and(|parent| tree.node_type_id(parent) == 9)
            || tree.namespace_id(handle) == 0 && tree.local_name(handle) == Some("body")
    })
    .unwrap_or(false);
    if !candidate {
        return Ok(None);
    }
    let input = crate::live_layout_dom::capture(scope, receiver)?;
    if !input.connected || !input.browsing_context {
        return Ok(None);
    }
    let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
    let eligible = if input.tree.capture.quirks {
        input.tree.capture.body == Some(id)
    } else {
        let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, receiver);
        turbo_dom_browser_env::host_internals::with_tree(|tree| {
            tree.parent(input.handle)
                .is_some_and(|parent| tree.node_type_id(parent) == 9)
        })
        .unwrap_or(false)
    };
    if !eligible {
        return Ok(None);
    }
    let context = input
        .owner_context
        .ok_or("native layout owner realm unavailable")?;
    let viewport = viewport(scope, context)?;
    Ok(Some([
        viewport.width.floor() as i32,
        viewport.height.floor() as i32,
    ]))
}

#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_element_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    visual_rect: bool,
    rect_only: bool,
) -> Result<Geometry, JsErrorBox> {
    measure(scope, receiver, visual_rect, rect_only).map_err(|error| {
        if error == "Illegal invocation" {
            JsErrorBox::type_error(error)
        } else {
            JsErrorBox::generic(error)
        }
    })
}
fn zero_scroll_offsets(context: v8::Local<v8::Context>) -> bool {
    scroll_state(context)
        .values
        .borrow()
        .values()
        .all(|offset| *offset == [0.0; 2])
}
fn current_resource_query(
    input: &crate::live_layout_dom::NativeLayoutInput<'_>,
    mut query: Query,
) -> Option<Query> {
    query.retained_scroll = !zero_scroll_offsets(input.owner_context?);
    (!(query.kind == QueryKind::ScrollExtent
        && input.tree.capture.quirks
        && input.tree.capture.body
            == Some(crate::live_layout::source_id(
                input.tree.document_id(),
                query.source,
            ))))
    .then_some(query)
}
fn set_resource_query(input: &mut crate::live_layout_dom::NativeLayoutInput<'_>, kind: QueryKind) {
    let query = Query {
        source: input.handle,
        kind,
        retained_scroll: false,
    };
    input.tree.resource_query = current_resource_query(input, query);
}

fn measure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    visual_rect: bool,
    rect_only: bool,
) -> Result<Geometry, String> {
    synchronize_element_media(scope, receiver)?;
    measure_current(scope, receiver, visual_rect, rect_only)
}

fn measure_current<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    visual_rect: bool,
    rect_only: bool,
) -> Result<Geometry, String> {
    // The cache proof covers rectangles; client/offset metrics keep their normal capture.
    if rect_only
        && turbo_dom_browser_env::host_internals::cached_own_box(scope, receiver)
            == turbo_dom_browser_env::host_internals::CachedOwnBox::DisplayNone
    {
        return Ok(geometry_value(
            turbo_dom_layout::cssom_view::metrics::empty_geometry(),
        ));
    }
    if rect_only && visual_rect {
        if let Some(geometry) = collection::measure(scope, receiver)? {
            return Ok(geometry);
        }
    }
    let revisions = turbo_dom_browser_env::host_internals::style_revisions();
    #[cfg(test)]
    collection::record_capture();
    let mut input = crate::live_layout_dom::capture(scope, receiver)?;
    if visual_rect {
        set_resource_query(&mut input, QueryKind::LocalBox);
    }
    let geometry = if !input.connected || !input.browsing_context {
        turbo_dom_layout::cssom_view::metrics::empty_geometry()
    } else {
        let context = input
            .owner_context
            .ok_or("native layout owner realm unavailable")?;
        let viewport = viewport(scope, context)?;
        let snapshot = resolve(scope, &mut input, viewport.as_ref())?;
        collection::remember(scope, &input, viewport.as_ref(), &snapshot, revisions);
        let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
        measured_geometry(context, id, viewport.as_ref(), &snapshot)?
    };
    Ok(geometry_value(geometry))
}
fn measured_geometry(
    context: v8::Local<v8::Context>,
    id: turbo_dom_layout::layout_snapshot::SourceId,
    viewport: &Viewport,
    snapshot: &LayoutView,
) -> Result<turbo_dom_layout::cssom_view::metrics::ElementGeometry, String> {
    let mut geometry = element_geometry(snapshot, id)?;
    unzoom_metrics(&mut geometry, snapshot.zoom(id));
    if snapshot.viewport_client(id) {
        geometry.client.width = viewport.width.floor() as i32;
        geometry.client.height = viewport.height.floor() as i32;
    }
    if !geometry.rects.is_empty() {
        let state = scroll_state(context);
        let translation = turbo_dom_layout::cssom_view::scroll::scroll_translation(
            &snapshot.snapshot,
            &snapshot.styles,
            id,
            &state.values.borrow(),
        )?;
        geometry.bounds.x -= translation[0];
        geometry.bounds.y -= translation[1];
        for rect in &mut geometry.rects {
            rect.x -= translation[0];
            rect.y -= translation[1];
        }
    }
    Ok(geometry)
}
fn geometry_value(geometry: turbo_dom_layout::cssom_view::metrics::ElementGeometry) -> Geometry {
    let rect = |r: turbo_dom_layout::layout_snapshot::Rect| [r.x, r.y, r.width, r.height];
    Geometry {
        bounds: rect(geometry.bounds),
        rects: geometry.rects.into_iter().map(rect).collect(),
        client: geometry.client,
        offset: geometry.offset,
    }
}
/// Offset and client metrics report an element's own unzoomed CSS pixels: the
/// pixel-snapped layout value divided by its effective zoom, then rounded.
fn unzoom_metrics(
    geometry: &mut turbo_dom_layout::cssom_view::metrics::ElementGeometry,
    zoom: f32,
) {
    if zoom == 1.0 {
        return;
    }
    let client = &mut geometry.client;
    for value in [
        &mut client.left,
        &mut client.top,
        &mut client.width,
        &mut client.height,
        &mut geometry.offset.width,
        &mut geometry.offset.height,
    ] {
        *value = unzoom(*value, zoom);
    }
}
/// Chrome 156 saturates an unzoomed metric at its layout-unit range (2^25).
const UNZOOMED_MAX: f64 = 33_554_432.0;
fn unzoom(value: i32, zoom: f32) -> i32 {
    (f64::from(value) / f64::from(zoom))
        .round()
        .clamp(-UNZOOMED_MAX, UNZOOMED_MAX) as i32
}
/// Blink's AdjustForAbsoluteZoom::AdjustInt for integral content sizes: zooming
/// in compensates for truncation before dividing.
fn adjust_int(value: i32, zoom: f32) -> i32 {
    if zoom == 1.0 {
        return value;
    }
    let value = match (zoom > 1.0, value < 0) {
        (false, _) => value,
        (true, true) => value - 1,
        (true, false) => value + 1,
    };
    (f64::from(value) / f64::from(zoom)) as i32
}
fn element_geometry(
    view: &LayoutView,
    id: turbo_dom_layout::layout_snapshot::SourceId,
) -> Result<turbo_dom_layout::cssom_view::metrics::ElementGeometry, String> {
    if view.omitted.contains(&id)
        || view
            .styles
            .get(&id)
            .is_some_and(|entry| entry.style.get("display") == Some("contents"))
    {
        return Ok(turbo_dom_layout::cssom_view::metrics::empty_geometry());
    }
    match turbo_dom_layout::cssom_view::metrics::element_geometry(&view.snapshot, id) {
        Err(error) if error == "native live layout requires inline border/cluster provenance for this element" =>
            turbo_dom_layout::cssom_view::inline::geometry(&view.snapshot, &view.styles, id),
        result => result,
    }
}
/// How many times one read captures again before reporting a tree that keeps
/// changing under its own capture.
const RECAPTURE_LIMIT: usize = 4;

/// Geometry reflects the DOM as it is when the read lays it out, as in Chrome: a
/// capture that a mutation outdated (the live tree's version moved past the
/// capture's) is taken again from the same receiver rather than laid out — or
/// served from a cache entry keyed on its old version — stale.
fn refresh<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    input: &mut crate::live_layout_dom::NativeLayoutInput<'s>,
) -> Result<(), String> {
    #[cfg(test)]
    recapture_tests::after_capture(scope, input.owner_context);
    if input.tree.lifecycle_observed && !crate::live_layout_dom::is_current(scope, input)? {
        return Err("native layout capture changed after lifecycle inspection".into());
    }
    for _ in 0..RECAPTURE_LIMIT {
        if crate::live_layout_dom::is_current(scope, input)? {
            return Ok(());
        }
        let fresh = crate::live_layout_dom::recapture(scope, input)?;
        // The viewport and owner realm were resolved for the captured document.
        if fresh.tree.document_id() != input.tree.document_id()
            || !fresh.connected
            || !fresh.browsing_context
        {
            return Err("native layout source left its document after its capture".into());
        }
        let resource_query = input.tree.resource_query;
        *input = fresh;
        input.tree.resource_query = resource_query;
        #[cfg(test)]
        recapture_tests::after_capture(scope, input.owner_context);
    }
    Err("native layout tree kept changing during its capture".into())
}
fn resolve<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    input: &mut crate::live_layout_dom::NativeLayoutInput<'s>,
    viewport: &Viewport,
) -> Result<std::rc::Rc<LayoutView>, String> {
    let view = resolve_layout(scope, input, viewport)?;
    // A layout that used `@font-face` families starts their loads (turbo-surf#130) in
    // the laid-out document's own realm: a frame's layout can run while another
    // realm's script is current (turbo-surf#166).
    if !view.fonts.is_empty() && !view.fonts_reported.get() {
        let reported = match input.owner_context {
            Some(context) => {
                let scope = &mut v8::ContextScope::new(scope, context);
                crate::web_fonts::report_used(scope, &view.fonts)
            }
            None => crate::web_fonts::report_used(scope, &view.fonts),
        };
        if reported {
            view.fonts_reported.set(true);
        }
    }
    Ok(view)
}
fn resolve_layout<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    input: &mut crate::live_layout_dom::NativeLayoutInput<'s>,
    viewport: &Viewport,
) -> Result<std::rc::Rc<LayoutView>, String> {
    let mut request = None;
    let first = resolve_layout_once(scope, input, viewport, &mut request);
    let Some(request) = request else {
        return first;
    };
    let completed = crate::live_layout_dom::observe_animation_candidates(scope, input, &request)?;
    if completed.is_empty() {
        return Err(request.rejection);
    }
    // Synchronizing canonical CSS can invalidate style epochs. No old native
    // capture or persistent completion permission survives into this final pass.
    let fresh = crate::live_layout_dom::recapture(scope, input)?;
    if fresh.tree.document_id() != input.tree.document_id()
        || !fresh.connected
        || !fresh.browsing_context
    {
        return Err("native layout source left its document during lifecycle inspection".into());
    }
    let query = input.tree.resource_query;
    *input = fresh;
    input.tree.resource_query = query;
    input.tree.completed_animations = completed;
    input.tree.cacheable_effects = false;
    input.tree.lifecycle_observed = true;
    // Observed input cannot request a second inspection round.
    resolve_layout_once(scope, input, viewport, &mut None)
}

fn resolve_layout_once<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    input: &mut crate::live_layout_dom::NativeLayoutInput<'s>,
    viewport: &Viewport,
    lifecycle_request: &mut Option<crate::live_layout_resources::AnimationNeedsLifecycle>,
) -> Result<std::rc::Rc<LayoutView>, String> {
    refresh(scope, input)?;
    let query = input
        .tree
        .resource_query
        .and_then(|query| current_resource_query(input, query));
    input.tree.resource_query = query;
    let input = &*input;
    let (tree, sheets) = (&input.tree, input.sheets.as_slice());
    let key_timer =
        crate::layout_profile::Timer::new(scope, crate::layout_profile::Stage::RulesKey);
    let profile = crate::layout_profile::LayoutProfile::current(scope);
    let rules = crate::live_stylesheets::active_rule_snapshots(sheets, viewport)?;
    let (font_epoch, web_fonts) = crate::web_fonts::document_fonts(tree.document_id());
    let fonts = web_fonts
        .as_deref()
        .unwrap_or_else(|| initialize_system_fonts());
    let (image_epoch, resolver) = loaded_images(input.owner_context);
    let images = ImageCtx {
        resolver: &resolver,
        body_height: None,
    };
    let mut key = CacheKey {
        resource_query: tree.resource_query,
        state: LayoutStateKey {
            realm: viewport.realm,
            document: tree.document_id(),
            // This is solved-geometry equivalence only. Fresh live layout below
            // still verifies the capture's original, full native storage version.
            version: document_input_version(scope, input),
            width: viewport.width.to_bits(),
            height: viewport.height.to_bits(),
            layout_scale: viewport.layout_scale.to_bits(),
            host: viewport.host,
            rules,
            composition: tree
                .composition
                .as_ref()
                .map_or_else(Vec::new, |graph| graph.cache_edges()),
            inline_policy: tree.composition.as_ref().map_or_else(Vec::new, |graph| {
                let mut rows = graph
                    .inline_overrides
                    .iter()
                    .map(|(handle, text)| (handle.raw(), text.clone()))
                    .collect::<Vec<_>>();
                rows.sort_by_key(|(handle, _)| *handle);
                rows
            }),
            images: image_epoch,
            fonts: font_epoch,
        },
    };
    let cached = LAYOUT_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|entry| tree.cacheable_effects && entry.key.admits(&key))
            .map(|entry| entry.snapshot.clone())
    });
    drop(key_timer);
    if let Some(profile) = profile {
        profile.cache(cached.is_some());
    }
    let snapshot = if let Some(snapshot) = cached {
        snapshot
    } else {
        // Drop families an earlier, failed layout collected.
        crate::live_layout_resources::take_used_fonts();
        let layout_timer =
            crate::layout_profile::Timer::new(scope, crate::layout_profile::Stage::Layout);
        // Layout reads the live tree it captured: re-enter that document. `refresh`
        // made the capture current and nothing since mutates the tree (rule
        // activation is read-only), so the capture's provenance still describes it.
        let _dom = turbo_dom_browser_env::host_internals::enter_document_of(scope, input.document);
        let resolved = turbo_dom_browser_env::host_internals::with_tree(|live| {
            if live.version != tree.capture.tree_version {
                return Err(String::from("native layout tree changed during layout"));
            }
            crate::live_layout::layout_active_rules_attempt(
                live,
                tree,
                &key.state.rules,
                viewport.layout_scale,
                &SnapshotInputs {
                    width: viewport.width,
                    height: viewport.height,
                    fonts,
                    images: &images,
                },
                &mut Diagnostics::default(),
            )
        })
        .ok_or("native layout document is unavailable")??;
        let resolved = match resolved {
            crate::live_layout::LayoutAttempt::Ready(layout) => layout,
            crate::live_layout::LayoutAttempt::AnimationNeedsLifecycle(request) => {
                let rejection = request.rejection.clone();
                *lifecycle_request = Some(request);
                return Err(rejection);
            }
        };
        if resolved.query_independent {
            // The actual styled scene passed strict admission, without the target's
            // animation-independence exception. Its geometry is safe for other reads.
            key.resource_query = None;
        }
        drop(layout_timer);
        // Native Range boundaries follow the original DOM. Unassigned light
        // children and inactive fallback nodes are connected but lack flat boxes.
        let omitted =
            tree.composition
                .as_ref()
                .map_or_else(std::collections::HashSet::new, |graph| {
                    let placed = tree
                        .capture
                        .identities
                        .iter()
                        .map(|identity| identity.id)
                        .collect::<std::collections::HashSet<_>>();
                    graph
                        .scopes
                        .keys()
                        .map(|handle| crate::live_layout::source_id(tree.document_id(), *handle))
                        .filter(|source| !placed.contains(source))
                        .collect()
                });
        let snapshot = std::rc::Rc::new(LayoutView {
            snapshot: resolved.snapshot,
            styles: resolved.styles,
            omitted,
            quirks: tree.capture.quirks,
            body: tree.capture.body,
            fonts: crate::live_layout_resources::take_used_fonts(),
            fonts_reported: std::cell::Cell::new(false),
        });
        LAYOUT_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.retain(|entry| {
                entry.key.state.realm != key.state.realm
                    || entry.key.state.document != key.state.document
            });
            if cache.len() == 4 {
                cache.pop_front();
            }
            if tree.cacheable_effects {
                cache.push_back(CacheEntry {
                    key,
                    snapshot: snapshot.clone(),
                });
            }
        });
        snapshot
    };
    Ok(snapshot)
}

#[derive(Default)]
struct ScrollState {
    values: std::cell::RefCell<
        std::collections::BTreeMap<turbo_dom_layout::layout_snapshot::SourceId, [f64; 2]>,
    >,
}
fn scroll_state(context: v8::Local<v8::Context>) -> std::rc::Rc<ScrollState> {
    if let Some(state) = context.get_slot::<ScrollState>() {
        return state;
    }
    let state = std::rc::Rc::new(ScrollState::default());
    context.set_slot(state.clone());
    state
}
#[derive(Serialize)]
pub(crate) struct ScrollResult {
    width: i32,
    height: i32,
    left: f64,
    top: f64,
    /// 0: unchanged, 1: the element's own box, 2: the viewport.
    changed: u32,
}
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_element_scroll<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    axis: u32,
    value: f64,
) -> Result<ScrollResult, JsErrorBox> {
    // Bit 4 addresses the viewport through the root (the Window scroll members).
    let target = match axis & 3 {
        1 => [Some(value), None],
        2 => [None, Some(value)],
        _ => [None; 2],
    };
    scroll(scope, receiver, target, false, axis & 4 != 0).map_err(geometry_error)
}
/// Read only the requested scroller's extent. Animated descendants remain
/// unsupported even when their parent's independent border box is available.
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_element_scroll_extent<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Vec<i32>, JsErrorBox> {
    scroll_extent(scope, receiver)
        .map(|extent| extent.to_vec())
        .map_err(geometry_error)
}
fn scroll_extent<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<[i32; 2], String> {
    let Some(current) = scroll_view_with_query(scope, receiver, Some(QueryKind::ScrollExtent))?
    else {
        return Ok([0; 2]);
    };
    let (key, metrics) = scroller(&current.view, &current.viewport, current.id)?;
    let zoom = if key == turbo_dom_layout::cssom_view::scroll::VIEWPORT {
        1.0
    } else {
        current.view.zoom(key)
    };
    let state = scroll_state(current.context);
    let mut values = state.values.borrow_mut();
    values.retain(|source, _| {
        *source == turbo_dom_layout::cssom_view::scroll::VIEWPORT
            || current.view.styles.contains_key(source)
    });
    apply_scroll(
        &mut values,
        key,
        &metrics,
        &current.viewport,
        [None; 2],
        false,
    );
    Ok([unzoom(metrics.width, zoom), unzoom(metrics.height, zoom)])
}

/// Zero is a valid initial offset regardless of layout extent or overflow mode.
/// A nonzero retained position still needs the ordinary layout/clamping path.
#[op2(fast, reentrant)]
pub(crate) fn op_live_element_scroll_offset_is_zero<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    scroll_offset_is_zero(scope, receiver).map_err(geometry_error)
}
fn scroll_offset_is_zero<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<bool, String> {
    use turbo_dom_browser_env::host_internals::{
        current_document_context, enter_document_of, handle_of, is_browsing_context, is_connected,
        with_tree,
    };
    let _document = enter_document_of(scope, receiver);
    let handle = handle_of(scope, receiver).ok_or("Illegal invocation")?;
    let connected =
        with_tree(|tree| (tree.node_type_id(handle) == 1).then(|| is_connected(tree, handle)))
            .ok_or("native layout document is unavailable")?
            .ok_or("Illegal invocation")?;
    if !connected || !is_browsing_context() {
        return Ok(true);
    }
    Ok(current_document_context(scope).is_some_and(zero_scroll_offsets))
}

/// Scroll an element (or, for the root, the viewport) to absolute or relative
/// offsets. NaN keeps the current axis; other values are already finite.
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_element_scroll_to<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
    relative: bool,
    viewport: bool,
) -> Result<ScrollResult, JsErrorBox> {
    let axis = |value: f64| (!value.is_nan()).then_some(value);
    scroll(scope, receiver, [axis(x), axis(y)], relative, viewport).map_err(geometry_error)
}
struct ScrollView<'s> {
    context: v8::Local<'s, v8::Context>,
    viewport: std::rc::Rc<Viewport>,
    view: std::rc::Rc<LayoutView>,
    id: turbo_dom_layout::layout_snapshot::SourceId,
}
fn scroll_view<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<Option<ScrollView<'s>>, String> {
    scroll_view_with_query(scope, receiver, None)
}
fn scroll_view_with_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    query: Option<QueryKind>,
) -> Result<Option<ScrollView<'s>>, String> {
    // A realm still running trusted bootstrap (for example a new frame probing
    // window members) has no layout viewport yet: it observes the initial origin
    // and must not capture another document's layout mid-initialization.
    if scope
        .get_entered_or_microtask_context()
        .get_slot::<Viewport>()
        .is_none()
    {
        return Ok(None);
    }
    let mut input = crate::live_layout_dom::capture(scope, receiver)?;
    if let Some(kind) = query {
        set_resource_query(&mut input, kind);
    }
    if !input.connected || !input.browsing_context {
        return Ok(None);
    }
    let context = input
        .owner_context
        .ok_or("native layout owner realm unavailable")?;
    // An ancestor frame realm can also still be bootstrapping its viewport.
    let viewport = match viewport(scope, context) {
        Err(error) if error == VIEWPORT_PENDING => return Ok(None),
        result => result?,
    };
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
    Ok((!view.omitted.contains(&id)).then_some(ScrollView {
        context,
        viewport,
        view,
        id,
    }))
}
/// The scrolling box an element's scroll APIs address, with its current extent.
fn scroller(
    view: &LayoutView,
    viewport: &Viewport,
    id: turbo_dom_layout::layout_snapshot::SourceId,
) -> Result<
    (
        turbo_dom_layout::layout_snapshot::SourceId,
        turbo_dom_layout::cssom_view::scroll::ScrollMetrics,
    ),
    String,
> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    if view.addresses_viewport(id) {
        return viewport_scroller(view, viewport);
    }
    let mut metrics = scrolling::scroll_metrics(&view.snapshot, &view.styles, id)?;
    // A propagated overflow belongs to the viewport, never the element's own box;
    // a quirks root always propagates its overflow and is reached only as itself.
    if scrolling::propagated_body(&view.styles, id)
        || view.quirks && scrolling::is_root(&view.styles, id)
    {
        metrics.scroll_x = false;
        metrics.scroll_y = false;
    }
    Ok((id, metrics))
}
/// The viewport scrolling box, whose extent is the initial containing block plus
/// the root's non-fixed scrollable overflow.
fn viewport_scroller(
    view: &LayoutView,
    viewport: &Viewport,
) -> Result<
    (
        turbo_dom_layout::layout_snapshot::SourceId,
        turbo_dom_layout::cssom_view::scroll::ScrollMetrics,
    ),
    String,
> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    let root = scroll_root(view).ok_or("native viewport root unavailable")?;
    let size = [viewport.width, viewport.height];
    let metrics = scrolling::viewport_metrics(&view.snapshot, &view.styles, root, size)?;
    Ok((scrolling::VIEWPORT, metrics))
}
fn snap(viewport: &Viewport, value: f64) -> f64 {
    (value * viewport.device_scale + 0.5).floor() / viewport.device_scale
}
/// Clamp retained state to the current extent, then apply requested positions.
fn apply_scroll(
    values: &mut std::collections::BTreeMap<turbo_dom_layout::layout_snapshot::SourceId, [f64; 2]>,
    key: turbo_dom_layout::layout_snapshot::SourceId,
    metrics: &turbo_dom_layout::cssom_view::scroll::ScrollMetrics,
    viewport: &Viewport,
    target: [Option<f64>; 2],
    relative: bool,
) -> ([f64; 2], bool) {
    let offset = values.entry(key).or_insert([0.0; 2]);
    let maximum = [snap(viewport, metrics.max_x), snap(viewport, metrics.max_y)];
    let enabled = [metrics.scroll_x, metrics.scroll_y];
    let mut changed = false;
    for i in 0..2 {
        offset[i] = if enabled[i] {
            offset[i].clamp(0.0, maximum[i])
        } else {
            0.0
        };
        let Some(value) = target[i].filter(|_| enabled[i]) else {
            continue;
        };
        let value = if relative { offset[i] + value } else { value };
        let next = if value.is_finite() {
            snap(viewport, value.clamp(0.0, maximum[i])).clamp(0.0, maximum[i])
        } else {
            0.0
        };
        changed |= next != offset[i];
        offset[i] = next;
    }
    (*offset, changed)
}
fn scroll<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    target: [Option<f64>; 2],
    relative: bool,
    viewport: bool,
) -> Result<ScrollResult, String> {
    let Some(current) = scroll_view(scope, receiver)? else {
        return Ok(ScrollResult {
            width: 0,
            height: 0,
            left: 0.0,
            top: 0.0,
            changed: 0,
        });
    };
    let (key, metrics) = if viewport {
        viewport_scroller(&current.view, &current.viewport)?
    } else {
        scroller(&current.view, &current.viewport, current.id)?
    };
    // Element scroll offsets and extents are in the scroller's own unzoomed CSS
    // pixels; the viewport uses the (unit) page zoom.
    let zoom = if key == turbo_dom_layout::cssom_view::scroll::VIEWPORT {
        1.0
    } else {
        current.view.zoom(key)
    };
    let target = target.map(|value| value.map(|value| value * f64::from(zoom)));
    let state = scroll_state(current.context);
    let mut values = state.values.borrow_mut();
    values.retain(|source, _| {
        *source == turbo_dom_layout::cssom_view::scroll::VIEWPORT
            || current.view.styles.contains_key(source)
    });
    let (offset, changed) = apply_scroll(
        &mut values,
        key,
        &metrics,
        &current.viewport,
        target,
        relative,
    );
    Ok(ScrollResult {
        width: unzoom(metrics.width, zoom),
        height: unzoom(metrics.height, zoom),
        left: offset[0] / f64::from(zoom),
        top: offset[1] / f64::from(zoom),
        changed: match (
            changed,
            key == turbo_dom_layout::cssom_view::scroll::VIEWPORT,
        ) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        },
    })
}

// ===== native wheel default scroll (#535) =====
// A trusted `wheel` default action commits its CSS-pixel (`deltaMode=0`) deltas
// through the one canonical scroll model: [`apply_scroll`] over the shared
// [`ScrollState`], chaining residual movement along the hovered element's inclusive
// scroll-container ancestry with per-axis `overscroll-behavior` containment. No
// parallel geometry model; later reads, hit tests and `:hover` see the same offsets.

/// Whether `overscroll-behavior` on `axis` (0: x, 1: y) contains the scroll chain
/// (`contain`/`none`), so residual wheel movement does not reach the ancestor
/// scroller. The default `auto` chains.
fn overscroll_contains(style: &turbo_dom_layout::ComputedStyle, axis: usize) -> bool {
    let value = overscroll_behavior(style, axis);
    value.eq_ignore_ascii_case("contain") || value.eq_ignore_ascii_case("none")
}
fn overscroll_keyword(value: &str) -> Option<&'static str> {
    ["auto", "contain", "none"]
        .into_iter()
        .find(|keyword| value.eq_ignore_ascii_case(keyword))
}
fn overscroll_behavior(style: &turbo_dom_layout::ComputedStyle, axis: usize) -> &'static str {
    let longhand = if axis == 0 {
        "overscroll-behavior-x"
    } else {
        "overscroll-behavior-y"
    };
    if let Some(value) = style.get(longhand).and_then(overscroll_keyword) {
        return value;
    }
    let mut shorthand = style
        .get("overscroll-behavior")
        .unwrap_or("auto")
        .split_ascii_whitespace();
    let first = shorthand
        .next()
        .and_then(overscroll_keyword)
        .unwrap_or("auto");
    if axis == 1 {
        shorthand
            .next()
            .and_then(overscroll_keyword)
            .unwrap_or(first)
    } else {
        first
    }
}
/// Whether a wheel can scroll `axis` of an element: only `auto`/`scroll` overflow
/// (never `hidden`/`clip`/`visible`, which pass the wheel to the ancestor).
fn wheel_axis(style: &turbo_dom_layout::ComputedStyle, axis: usize) -> bool {
    let name = if axis == 0 {
        "overflow-x"
    } else {
        "overflow-y"
    };
    matches!(
        turbo_dom_layout::cssom_view::scroll::overflow(style, name),
        "scroll" | "auto"
    )
}
/// The inclusive scroll-container chain a wheel over `id` scrolls, innermost first:
/// the hovered element's own scrolling box (when it establishes one) then its
/// ancestor scrollers and the viewport.
fn wheel_chain(
    view: &LayoutView,
    id: turbo_dom_layout::layout_snapshot::SourceId,
) -> Result<Vec<turbo_dom_layout::layout_snapshot::SourceId>, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    let mut chain = Vec::new();
    if !view.addresses_viewport(id) && scrolling::element_scroller(&view.styles, id) {
        chain.push(id);
    }
    chain.extend(into_view_scrollers(view, id, false)?);
    Ok(chain)
}
/// One chain member resolved for the wheel: its canonical metrics key, extents, CSS
/// `zoom`, per-axis wheel scrollability and per-axis overscroll containment.
struct WheelScroller {
    key: turbo_dom_layout::layout_snapshot::SourceId,
    metrics: turbo_dom_layout::cssom_view::scroll::ScrollMetrics,
    zoom: f64,
    scrollable: [bool; 2],
    overscroll: [bool; 2],
}
fn wheel_scroller(
    current: &ScrollView<'_>,
    id: turbo_dom_layout::layout_snapshot::SourceId,
) -> Result<WheelScroller, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    if id == scrolling::VIEWPORT {
        let (key, metrics) = viewport_scroller(&current.view, &current.viewport)?;
        return Ok(WheelScroller {
            key,
            metrics,
            zoom: 1.0,
            scrollable: [true, true],
            overscroll: [false, false],
        });
    }
    let (key, metrics) = scroller(&current.view, &current.viewport, id)?;
    let style = &current
        .view
        .styles
        .get(&key)
        .ok_or("native wheel scroller style missing")?
        .style;
    Ok(WheelScroller {
        key,
        metrics,
        zoom: f64::from(current.view.zoom(key)),
        scrollable: [wheel_axis(style, 0), wheel_axis(style, 1)],
        overscroll: [overscroll_contains(style, 0), overscroll_contains(style, 1)],
    })
}
/// Commit this scroller's share of the residual wheel delta through [`apply_scroll`],
/// reduce the per-axis residual by what it could consume (CSS px) and mark an axis
/// blocked when it was fully consumed or `overscroll-behavior` contains the chain.
/// Returns whether the scroller's offset moved.
fn consume_wheel(
    current: &ScrollView<'_>,
    state: &ScrollState,
    scroller: &WheelScroller,
    residual: &mut [f64; 2],
    blocked: &mut [bool; 2],
) -> bool {
    let mut values = state.values.borrow_mut();
    values.retain(|source, _| {
        *source == turbo_dom_layout::cssom_view::scroll::VIEWPORT
            || current.view.styles.contains_key(source)
    });
    let max = [scroller.metrics.max_x, scroller.metrics.max_y];
    let stored = values.get(&scroller.key).copied().unwrap_or([0.0; 2]);
    let mut target = [None; 2];
    let mut overflow = [0.0; 2];
    for axis in 0..2 {
        if blocked[axis] || !scroller.scrollable[axis] {
            continue;
        }
        let want = residual[axis] * scroller.zoom;
        let base = stored[axis].clamp(0.0, max[axis]);
        let bounded = (base + want).clamp(0.0, max[axis]);
        target[axis] = Some(want);
        overflow[axis] = (base + want - bounded) / scroller.zoom;
    }
    let (_offset, changed) = apply_scroll(
        &mut values,
        scroller.key,
        &scroller.metrics,
        &current.viewport,
        target,
        true,
    );
    for axis in 0..2 {
        if blocked[axis] || !scroller.scrollable[axis] {
            continue;
        }
        residual[axis] = overflow[axis];
        blocked[axis] = overflow[axis] == 0.0 || scroller.overscroll[axis];
    }
    changed
}
fn wheel_scroll<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    delta: [f64; 2],
) -> Result<v8::Local<'s, v8::Value>, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    // Proof: docs/coverage/native-wheel-default-scroll.md (WHEEL-SCROLL-VIEW-NONE).
    // The None outcome is unreachable through op_live_wheel_scroll: the driver only
    // calls it for a hit-tested, still-connected element in an active, laid-out
    // document, so scroll_view returns Some. The guard mirrors the canonical scroll()
    // and stays as honest defensive handling (no native layout -> no default scroll).
    let Some(current) = scroll_view(scope, receiver)? else {
        return wheel_result(scope, receiver, &[], false);
    };
    let state = scroll_state(current.context);
    let mut residual = delta;
    let mut blocked = [delta[0] == 0.0, delta[1] == 0.0];
    let mut moved = Vec::new();
    let mut viewport = false;
    for id in wheel_chain(&current.view, current.id)? {
        if blocked[0] && blocked[1] {
            break;
        }
        let scroller = wheel_scroller(&current, id)?;
        if !consume_wheel(&current, &state, &scroller, &mut residual, &mut blocked) {
            continue;
        }
        if scroller.key == scrolling::VIEWPORT {
            viewport = true;
        } else {
            moved.push(scroller.key);
        }
    }
    wheel_result(scope, receiver, &moved, viewport)
}
fn wheel_result<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    moved: &[turbo_dom_layout::layout_snapshot::SourceId],
    viewport: bool,
) -> Result<v8::Local<'s, v8::Value>, String> {
    let elements = crate::live_layout_dom::wrap_elements(scope, receiver, moved, 1)?;
    let viewport = v8::Boolean::new(scope, viewport);
    Ok(null_record(
        scope,
        [("elements", elements.into()), ("viewport", viewport.into())],
    )?
    .into())
}
/// The wheel default action over the hovered element: commit its CSS-pixel deltas to
/// the eligible scroll-container chain and report the element scrollers (plus the
/// viewport flag) whose offset moved, so the driver schedules their `scroll` events.
#[op2(reentrant)]
pub(crate) fn op_live_wheel_scroll<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    delta_x: f64,
    delta_y: f64,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    wheel_scroll(scope, receiver, [delta_x, delta_y]).map_err(geometry_error)
}

/// The window's retained viewport offset, for reads where the current document
/// cannot be laid out natively. It was clamped and snapped when it was set.
#[op2]
#[serde]
pub(crate) fn op_live_viewport_offset<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
) -> Result<Vec<f64>, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .filter(|context| window.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    let state = scroll_state(context);
    let offset = state
        .values
        .borrow()
        .get(&turbo_dom_layout::cssom_view::scroll::VIEWPORT)
        .copied()
        .unwrap_or([0.0; 2]);
    Ok(offset.to_vec())
}

/// Scroll every ancestor scrolling box, innermost first, to expose an element.
/// Returns the changed element scrollers and whether the viewport moved.
#[op2(reentrant)]
pub(crate) fn op_live_scroll_into_view<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    block: u32,
    inline: u32,
    mode: u32,
    nearest: bool,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    scroll_into_view(scope, receiver, [inline, block], mode, nearest).map_err(geometry_error)
}
fn scroll_into_view<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    alignments: [u32; 2],
    mode: u32,
    nearest: bool,
) -> Result<v8::Local<'s, v8::Value>, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    let behaviors = [
        scrolling::alignment(alignments[0], mode)?,
        scrolling::alignment(alignments[1], mode)?,
    ];
    let moved = match scroll_view(scope, receiver)? {
        Some(current) => expose_in_scrollers(&current, nearest, behaviors)?,
        None => Vec::new(),
    };
    let viewport_changed = moved.contains(&scrolling::VIEWPORT);
    let changed: Vec<_> = moved
        .into_iter()
        .filter(|key| *key != scrolling::VIEWPORT)
        .collect();
    let elements = crate::live_layout_dom::wrap_elements(scope, receiver, &changed, 1)?;
    let viewport = v8::Boolean::new(scope, viewport_changed);
    Ok(null_record(
        scope,
        [("elements", elements.into()), ("viewport", viewport.into())],
    )?
    .into())
}
/// Expose the element in each scrolling box of its into-view chain, innermost
/// first; the boxes (the viewport included) whose offset moved, in that order.
fn expose_in_scrollers(
    current: &ScrollView<'_>,
    nearest: bool,
    behaviors: [[turbo_dom_layout::cssom_view::scroll::Align; 3]; 2],
) -> Result<Vec<turbo_dom_layout::layout_snapshot::SourceId>, String> {
    let view = &current.view;
    let boxed = element_geometry(view, current.id)?;
    if boxed.rects.is_empty() {
        return Ok(Vec::new());
    }
    let state = scroll_state(current.context);
    let mut moved = Vec::new();
    for scroller_id in into_view_scrollers(view, current.id, nearest)? {
        let mut values = state.values.borrow_mut();
        if let Some(key) = expose_in(current, scroller_id, boxed.bounds, &mut values, behaviors)? {
            moved.push(key);
        }
    }
    Ok(moved)
}
/// One into-view step: scroll `scroller_id` so the element's `bounds` show, and
/// report its key when its offset moved.
fn expose_in(
    current: &ScrollView<'_>,
    scroller_id: turbo_dom_layout::layout_snapshot::SourceId,
    bounds: turbo_dom_layout::layout_snapshot::Rect,
    values: &mut std::collections::BTreeMap<turbo_dom_layout::layout_snapshot::SourceId, [f64; 2]>,
    behaviors: [[turbo_dom_layout::cssom_view::scroll::Align; 3]; 2],
) -> Result<Option<turbo_dom_layout::layout_snapshot::SourceId>, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    let view = &current.view;
    let translation =
        scrolling::scroll_translation(&view.snapshot, &view.styles, current.id, values)?;
    let world = [
        f64::from(bounds.x - translation[0]),
        f64::from(bounds.y - translation[1]),
        f64::from(bounds.width),
        f64::from(bounds.height),
    ];
    let (key, metrics, port, local) = if scroller_id == scrolling::VIEWPORT {
        let (key, metrics) = viewport_scroller(view, &current.viewport)?;
        let size = [
            f64::from(current.viewport.width),
            f64::from(current.viewport.height),
        ];
        (key, metrics, [0.0, 0.0, size[0], size[1]], world)
    } else {
        let (key, metrics) = scroller(view, &current.viewport, scroller_id)?;
        let (port, local) = scroller_space(view, scroller_id, world, values)?;
        (key, metrics, port, local)
    };
    let offset = values.get(&key).copied().unwrap_or([0.0; 2]);
    let target: [Option<f64>; 2] = std::array::from_fn(|axis| {
        let start = local[axis] - port[axis] + offset[axis];
        Some(scrolling::expose(
            start,
            local[axis + 2],
            offset[axis],
            port[axis + 2],
            behaviors[axis],
        ))
    });
    let (_, moved) = apply_scroll(values, key, &metrics, &current.viewport, target, false);
    Ok(moved.then_some(key))
}
fn scroll_root(view: &LayoutView) -> Option<turbo_dom_layout::layout_snapshot::SourceId> {
    view.styles
        .iter()
        .find(|(_, entry)| entry.parent.is_none())
        .map(|(id, _)| *id)
}
/// Ancestor scrolling boxes along the containing-block chain, then the viewport.
fn into_view_scrollers(
    view: &LayoutView,
    id: turbo_dom_layout::layout_snapshot::SourceId,
    nearest: bool,
) -> Result<Vec<turbo_dom_layout::layout_snapshot::SourceId>, String> {
    use turbo_dom_layout::cssom_view::scroll as scrolling;
    use turbo_dom_layout::layout::value::Position;
    let source = view
        .snapshot
        .source(id)
        .ok_or("native scroll source missing")?;
    let fragment = source
        .fragment_indices
        .iter()
        .map(|&i| &view.snapshot.fragments()[i])
        .find(|fragment| {
            fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox
        })
        .or_else(|| {
            view.snapshot
                .text_runs()
                .iter()
                .find(|run| run.source_id == Some(id) || run.source_ancestors.contains(&id))
                .map(|run| &view.snapshot.fragments()[run.fragment_index])
        })
        .ok_or("native scroll requires placed source provenance")?;
    let position = fragment.used_box.map(|used| used.position);
    let ancestors = &fragment.source_ancestors;
    let positioned = |ancestor: &turbo_dom_layout::layout_snapshot::SourceId, fixed: bool| {
        view.styles.get(ancestor).is_some_and(|entry| {
            entry.style.get("display") != Some("contents")
                && entry.style.get("position").is_some_and(|value| {
                    if fixed {
                        value.trim() == "fixed"
                    } else {
                        value.trim() != "static"
                    }
                })
        })
    };
    let mut result = Vec::new();
    if position != Some(Position::Fixed) {
        let containing = if position == Some(Position::Absolute) {
            ancestors
                .iter()
                .rposition(|ancestor| *ancestor != id && positioned(ancestor, false))
        } else {
            Some(ancestors.len())
        };
        for (i, ancestor) in ancestors.iter().enumerate().rev() {
            if *ancestor == id || containing.is_none_or(|index| i > index) {
                continue;
            }
            if scrolling::element_scroller(&view.styles, *ancestor) {
                result.push(*ancestor);
            }
        }
        if !ancestors
            .iter()
            .any(|ancestor| *ancestor != id && positioned(ancestor, true))
        {
            result.push(scrolling::VIEWPORT);
        }
    }
    if nearest {
        result.truncate(1);
    }
    Ok(result)
}
/// Map an actual world rectangle into a scroller's local layout space, returning
/// its scrollport (padding box) and the rectangle's local bounding box.
fn scroller_space(
    view: &LayoutView,
    id: turbo_dom_layout::layout_snapshot::SourceId,
    world: [f64; 4],
    offsets: &std::collections::BTreeMap<turbo_dom_layout::layout_snapshot::SourceId, [f64; 2]>,
) -> Result<([f64; 4], [f64; 4]), String> {
    let source = view
        .snapshot
        .source(id)
        .ok_or("native scroll source missing")?;
    let fragment = source
        .fragment_indices
        .iter()
        .map(|&i| &view.snapshot.fragments()[i])
        .find(|fragment| {
            fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox
        })
        .ok_or("native scroll requires inline border provenance")?;
    let used = fragment.used_box.ok_or("native scroll used box missing")?;
    let padding = used.padding_rect(fragment.rect);
    let matrix = view
        .snapshot
        .native_world_transform(fragment.index)
        .ok_or("native scroll transform unavailable")?;
    let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
    if determinant == 0.0 || !determinant.is_finite() {
        return Err(
            "native scroll degenerate-container relative transform provenance pending".into(),
        );
    }
    // The scroller itself moves with its ancestors' offsets; undo that first.
    let shift = turbo_dom_layout::cssom_view::scroll::scroll_translation(
        &view.snapshot,
        &view.styles,
        id,
        offsets,
    )?;
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for (x, y) in [
        (world[0], world[1]),
        (world[0] + world[2], world[1]),
        (world[0], world[1] + world[3]),
        (world[0] + world[2], world[1] + world[3]),
    ] {
        let x = x + f64::from(shift[0]) - matrix[4];
        let y = y + f64::from(shift[1]) - matrix[5];
        let local = [
            (matrix[3] * x - matrix[2] * y) / determinant,
            (-matrix[1] * x + matrix[0] * y) / determinant,
        ];
        bounds = [
            bounds[0].min(local[0]),
            bounds[1].min(local[1]),
            bounds[2].max(local[0]),
            bounds[3].max(local[1]),
        ];
    }
    Ok((
        [
            f64::from(padding.x),
            f64::from(padding.y),
            f64::from(padding.width),
            f64::from(padding.height),
        ],
        [
            bounds[0],
            bounds[1],
            bounds[2] - bounds[0],
            bounds[3] - bounds[1],
        ],
    ))
}

/// Whether an element has a layout box (Blink's layout object): display:none
/// subtrees, display:contents and unassigned slottables have none.
fn has_box(view: &LayoutView, id: turbo_dom_layout::layout_snapshot::SourceId) -> bool {
    view.snapshot
        .source(id)
        .is_some_and(|source| !source.excluded_from_layout)
        && view
            .styles
            .get(&id)
            .is_some_and(|entry| entry.style.get("display") != Some("contents"))
}
/// Whether an element's own box is a scroll container (overflow not propagated
/// to the viewport); a quirks document then has no scrolling element.
#[op2(fast, reentrant)]
pub(crate) fn op_live_scroll_container<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    let Some(current) = scroll_view(scope, receiver).map_err(geometry_error)? else {
        return Ok(false);
    };
    Ok(has_box(&current.view, current.id)
        && turbo_dom_layout::cssom_view::scroll::element_scroller(&current.view.styles, current.id))
}
/// `Element.currentCSSZoom`: the effective zoom of an element with a layout box,
/// otherwise 1.
#[op2(fast, reentrant)]
pub(crate) fn op_live_element_zoom<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<f64, JsErrorBox> {
    let Some(current) = scroll_view(scope, receiver).map_err(geometry_error)? else {
        return Ok(1.0);
    };
    Ok(if has_box(&current.view, current.id) {
        f64::from(current.view.zoom(current.id))
    } else {
        1.0
    })
}
/// A rendered input's content-box width or height in its own unzoomed CSS
/// pixels (Blink's ImageInputType::Width/Height layout path), or null when the
/// element has no layout box.
#[op2(reentrant)]
pub(crate) fn op_live_input_size<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    height: bool,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    Ok(
        match input_size(scope, receiver, height).map_err(geometry_error)? {
            Some(value) => v8::Integer::new(scope, value).into(),
            None => v8::null(scope).into(),
        },
    )
}
fn input_size<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    height: bool,
) -> Result<Option<i32>, String> {
    let Some(current) = scroll_view(scope, receiver)? else {
        return Ok(None);
    };
    let view = &current.view;
    if !has_box(view, current.id) {
        return Ok(None);
    }
    let source = view
        .snapshot
        .source(current.id)
        .ok_or("native input layout source missing")?;
    let used = source
        .fragment_indices
        .iter()
        .find_map(|&index| {
            let fragment = &view.snapshot.fragments()[index];
            (fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox)
                .then_some(fragment.used_box)
                .flatten()
        })
        .ok_or("native input content box unavailable")?;
    let content = if height {
        used.content_height
    } else {
        used.content_width
    };
    // LayoutUnit::ToInt truncates before the zoom adjustment.
    Ok(Some(adjust_int(content as i32, view.zoom(current.id))))
}
/// CSSOM View checkVisibility over the actual box tree and computed styles.
#[op2(fast, reentrant)]
pub(crate) fn op_live_element_visibility<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    flags: u32,
) -> Result<bool, JsErrorBox> {
    visibility(scope, receiver, flags).map_err(geometry_error)
}
fn visibility<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    flags: u32,
) -> Result<bool, String> {
    let Some(current) = scroll_view(scope, receiver)? else {
        return Ok(false);
    };
    let view = &current.view;
    let has_box = view
        .snapshot
        .source(current.id)
        .is_some_and(|source| !source.excluded_from_layout)
        && view
            .styles
            .get(&current.id)
            .is_some_and(|entry| entry.style.get("display") != Some("contents"));
    if !has_box {
        return Ok(false);
    }
    let relevant = |ancestor| -> Result<bool, String> {
        let state = scroll_state(current.context);
        let geometry = element_geometry(view, ancestor)?;
        let translation = turbo_dom_layout::cssom_view::scroll::scroll_translation(
            &view.snapshot,
            &view.styles,
            ancestor,
            &state.values.borrow(),
        )?;
        Ok(turbo_dom_layout::cssom_view::visibility::near_viewport(
            geometry.bounds,
            translation,
            [current.viewport.width, current.viewport.height],
        ))
    };
    turbo_dom_layout::cssom_view::visibility::check(&view.styles, current.id, flags, relevant)
}
// ===== scan_affordances (#560) =====
// Host-only geometry/visibility for a resolved element (no op2 dispatch), used
// by the affordance scan to attach live-layout facts per node.
pub(crate) fn element_border_box<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Option<[f32; 4]> {
    measure(scope, receiver, false, true)
        .ok()
        .map(|box_| box_.bounds)
}
pub(crate) fn element_is_visible<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> bool {
    visibility(scope, receiver, 0).unwrap_or(false)
}
// ===== end scan_affordances (#560) =====

pub(crate) struct InitialViewport(pub Option<[u32; 2]>);

pub(crate) fn set_viewport(
    scope: &mut v8::PinScope,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("native layout viewport must be positive".into());
    }
    let context = scope.get_current_context();
    let current = context.get_slot::<Viewport>().ok_or(VIEWPORT_PENDING)?;
    if current.width == width as f32 && current.height == height as f32 {
        return Ok(());
    }
    let mut updated = *current;
    updated.width = width as f32;
    updated.height = height as f32;
    context.set_slot(std::rc::Rc::new(updated));
    let window = context.global(scope);
    crate::geometry_backend::request_rendering(scope, window);
    Ok(())
}

/// Capture trusted bootstrap values once, before authored page code can replace
/// the Window dimensions. This is not a second arbitrary default viewport.
pub(crate) fn capture_viewport(scope: &mut v8::PinScope) -> Result<(), String> {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let mut values = [0.0; 2];
    for (i, name) in ["innerWidth", "innerHeight"].into_iter().enumerate() {
        let key = v8::String::new(scope, name).ok_or("native layout viewport key interrupted")?;
        let value = global
            .get(scope, key.into())
            .ok_or("native layout viewport unavailable")?;
        if !value.is_number() {
            return Err("native layout viewport must be numeric".into());
        }
        values[i] = value
            .number_value(scope)
            .ok_or("native layout viewport interrupted")? as f32;
    }
    let initial = deno_core::JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<InitialViewport>()
        .0;
    if let Some([width, height]) = initial {
        values = [width as f32, height as f32];
    }
    // Frames can bootstrap while their owner's geometry capability is still
    // being installed. Actual content sizes are resolved by viewport() at every
    // observable read; initialization must not perform the parent's layout.
    if !values.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err("native layout viewport must be finite and positive".into());
    }
    let key =
        v8::String::new(scope, "devicePixelRatio").ok_or("native device scale key interrupted")?;
    let device_scale = global
        .get(scope, key.into())
        .filter(|value| value.is_number())
        .and_then(|value| value.number_value(scope))
        .ok_or("native device scale must be numeric")?;
    if !device_scale.is_finite() || device_scale <= 0.0 {
        return Err("native device scale must be positive and finite".into());
    }
    LAYOUT_CACHE.with(|cache| cache.borrow_mut().clear());
    // Native document counters restart in each isolate world. Cache snapshots
    // contain no V8 roots, so use a separate non-recycled host realm identity.
    static NEXT_REALM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let realm = NEXT_REALM
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |next| next.checked_add(1),
        )
        .map_err(|_| "native layout realm identity exhausted")?;
    let host = HostMedia::capture(crate::runtime::native_pointer_media_capability(context));
    observe_initial_media(scope, context, host);
    context.set_slot(std::rc::Rc::new(Viewport {
        realm,
        width: values[0],
        height: values[1],
        device_scale,
        // Chrome snaps text metrics to the screen's device pixels: the default line box
        // is 18px at scale 1 and 18.5px at 2 (turbo-surf#158). The page's
        // devicePixelRatio is the scale of the screen surf presents.
        layout_scale: device_scale as f32,
        host,
    }));
    Ok(())
}

#[op2(reentrant)]
pub(crate) fn op_live_frame_dimension<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    height: bool,
    read: bool,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    Ok(match frame_dimension(scope, receiver, height, read)? {
        Some(value) => v8::Number::new(scope, value).into(),
        None => v8::null(scope).into(),
    })
}

fn frame_dimension<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
    height: bool,
    read: bool,
) -> Result<Option<f64>, JsErrorBox> {
    let context = receiver
        .get_creation_context(scope)
        .filter(|context| receiver.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    let caller = scope.get_entered_or_microtask_context();
    if !caller
        .get_security_token(scope)
        .strict_equals(context.get_security_token(scope))
    {
        return Ok(None);
    }
    if !read {
        return Ok(Some(0.0));
    }
    let value = viewport(scope, context).map_err(JsErrorBox::generic)?;
    Ok(Some(
        f64::from(if height { value.height } else { value.width }).floor(),
    ))
}

#[op2(reentrant)]
pub(crate) fn op_live_elements_at_point<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
) -> Result<v8::Local<'s, v8::Array>, JsErrorBox> {
    hit(scope, document, [x, y]).map_err(|error| {
        if error == "Illegal invocation" {
            JsErrorBox::type_error(error)
        } else {
            JsErrorBox::generic(error)
        }
    })
}
fn hit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    point: [f64; 2],
) -> Result<v8::Local<'s, v8::Array>, String> {
    let mut input = crate::live_layout_dom::capture_document(scope, document)?;
    if !input.browsing_context {
        return Ok(v8::Array::new(scope, 0));
    }
    let context = input
        .owner_context
        .ok_or("native layout owner realm unavailable")?;
    let viewport = viewport(scope, context)?;
    let snapshot = resolve(scope, &mut input, viewport.as_ref())?;
    let state = scroll_state(context);
    let ids = turbo_dom_layout::cssom_view::hit::elements_at_point(
        &snapshot.snapshot,
        &snapshot.styles,
        &state.values.borrow(),
        point,
    )?;
    let ids = if let Some(graph) = &input.tree.composition {
        let mut result = Vec::new();
        for id in ids {
            let handle = turbo_dom_parser::rtdom::tree::Handle::from_raw(id.0 as u32);
            let target = graph.retarget(handle, input.handle);
            let id = crate::live_layout::source_id(input.tree.document_id(), target);
            if !result.contains(&id) {
                result.push(id);
            }
        }
        result
    } else {
        ids
    };
    crate::live_layout_dom::wrap_elements(scope, document, &ids, 1)
}

#[op2(reentrant)]
pub(crate) fn op_live_element_offset<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, JsErrorBox> {
    offset(scope, receiver).map_err(|error| {
        if error == "Illegal invocation" {
            JsErrorBox::type_error(error)
        } else {
            JsErrorBox::generic(error)
        }
    })
}
fn offset<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Object>, String> {
    let mut input = crate::live_layout_dom::capture(scope, receiver)?;
    set_resource_query(&mut input, QueryKind::LocalBox);
    let position = if !input.connected || !input.browsing_context {
        turbo_dom_layout::cssom_view::metrics::OffsetPosition {
            left: 0,
            top: 0,
            parent: None,
        }
    } else {
        let context = input
            .owner_context
            .ok_or("native layout owner realm unavailable")?;
        let viewport = viewport(scope, context)?;
        let snapshot = resolve(scope, &mut input, viewport.as_ref())?;
        let id = crate::live_layout::source_id(input.tree.document_id(), input.handle);
        if snapshot.omitted.contains(&id) {
            turbo_dom_layout::cssom_view::metrics::OffsetPosition {
                left: 0,
                top: 0,
                parent: None,
            }
        } else {
            let mut position = turbo_dom_layout::cssom_view::metrics::offset_position(
                &snapshot.snapshot,
                &snapshot.styles,
                id,
            )?;
            let zoom = f64::from(snapshot.zoom(id));
            for value in [&mut position.left, &mut position.top] {
                *value = (f64::from(*value) / zoom).round() as i32;
            }
            position
        }
    };
    let parent = if let Some(parent) = position.parent {
        crate::live_layout_dom::wrap_elements(scope, receiver, &[parent], 1)?
            .get_index(scope, 0)
            .ok_or("native offset parent interrupted")?
    } else {
        v8::null(scope).into()
    };
    let values = [
        ("left", v8::Integer::new(scope, position.left).into()),
        ("top", v8::Integer::new(scope, position.top).into()),
        ("parent", parent),
    ];
    null_record(scope, values)
}

/// A null-prototype record of own data properties, created in one step: no guest
/// prototype, setter or proxy can observe or interrupt its construction.
fn null_record<'s, const N: usize>(
    scope: &mut v8::PinScope<'s, '_>,
    fields: [(&str, v8::Local<'s, v8::Value>); N],
) -> Result<v8::Local<'s, v8::Object>, String> {
    let mut names = Vec::with_capacity(N);
    let mut values = Vec::with_capacity(N);
    for (name, value) in fields {
        names.push(
            v8::String::new(scope, name)
                .ok_or("native record key interrupted")?
                .into(),
        );
        values.push(value);
    }
    let null = v8::null(scope).into();
    Ok(v8::Object::with_prototype_and_properties(
        scope, null, &names, &values,
    ))
}

#[derive(Serialize)]
pub(crate) struct RangeGeometry {
    bounds: [f32; 4],
    rects: Vec<[f32; 4]>,
}
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_range_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<RangeGeometry, JsErrorBox> {
    range_geometry(scope, receiver).map_err(geometry_error)
}
fn geometry_error(error: String) -> JsErrorBox {
    if error == "Illegal invocation" {
        JsErrorBox::type_error(error)
    } else {
        JsErrorBox::generic(error)
    }
}
fn range_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    receiver: v8::Local<'s, v8::Object>,
) -> Result<RangeGeometry, String> {
    let mut input = crate::live_layout_dom::capture(scope, receiver)?;
    if input.range.is_none() {
        return Err("Illegal invocation".into());
    }
    let mut rects = Vec::new();
    if input.connected && input.browsing_context {
        let context = input
            .owner_context
            .ok_or("native Range owner realm unavailable")?;
        let viewport = viewport(scope, context)?;
        let view = resolve(scope, &mut input, viewport.as_ref())?;
        // A re-capture selected the Range's boundaries in the current tree.
        let selections = input.range.as_ref().ok_or("Illegal invocation")?;
        let state = scroll_state(context);
        let offsets = state.values.borrow();
        for selection in selections {
            let Some((source, mut boxes)) = selection_boxes(&view, selection)? else {
                continue;
            };
            let translation = turbo_dom_layout::cssom_view::scroll::scroll_translation(
                &view.snapshot,
                &view.styles,
                source,
                &offsets,
            )?;
            for rect in &mut boxes {
                rect.x -= translation[0];
                rect.y -= translation[1];
            }
            rects.extend(boxes);
        }
    }
    let bounds = turbo_dom_layout::cssom_view::metrics::bounding_box(&rects);
    let values =
        |rect: turbo_dom_layout::layout_snapshot::Rect| [rect.x, rect.y, rect.width, rect.height];
    Ok(RangeGeometry {
        bounds: values(bounds),
        rects: rects.into_iter().map(values).collect(),
    })
}
/// One selected piece of a Range: its source and untranslated border / text boxes,
/// or `None` when it lays out no box.
fn selection_boxes(
    view: &LayoutView,
    selection: &turbo_dom_layout::cssom_view::range::Selection,
) -> Result<
    Option<(
        turbo_dom_layout::layout_snapshot::SourceId,
        Vec<turbo_dom_layout::layout_snapshot::Rect>,
    )>,
    String,
> {
    use turbo_dom_layout::cssom_view::range::Selection;
    let (source, boxes) = match *selection {
        Selection::Element(id) if !view.omitted.contains(&id) => {
            (id, element_geometry(view, id)?.rects)
        }
        Selection::Text { source, start, end } if !view.omitted.contains(&source) => {
            (source, text_selection_boxes(view, source, start, end)?)
        }
        _ => return Ok(None),
    };
    Ok((!boxes.is_empty()).then_some((source, boxes)))
}
fn text_selection_boxes(
    view: &LayoutView,
    source: turbo_dom_layout::layout_snapshot::SourceId,
    start: usize,
    end: usize,
) -> Result<Vec<turbo_dom_layout::layout_snapshot::Rect>, String> {
    let source_info = view
        .snapshot
        .source(source)
        .ok_or("native Range source missing")?;
    if source_info.excluded_from_layout {
        return Ok(Vec::new());
    }
    if view.snapshot.unsupported_svg_source_geometry(source) {
        return Err("native SVG text geometry is unsupported".into());
    }
    Ok(view
        .snapshot
        .text_range_boxes(source, start, end)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|cell| cell.transformed_bounds)
        .collect())
}

#[op2(reentrant)]
pub(crate) fn op_live_caret_at_point<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    x: f64,
    y: f64,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    caret_at_point(scope, document, [x, y]).map_err(geometry_error)
}
fn caret_at_point<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    point: [f64; 2],
) -> Result<v8::Local<'s, v8::Value>, String> {
    let mut input = crate::live_layout_dom::capture_document(scope, document)?;
    if !input.browsing_context {
        return Ok(v8::null(scope).into());
    }
    let context = input
        .owner_context
        .ok_or("native caret owner realm unavailable")?;
    let viewport = viewport(scope, context)?;
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let state = scroll_state(context);
    let endpoint = turbo_dom_layout::cssom_view::text::caret(
        &view.snapshot,
        &view.styles,
        &state.values.borrow(),
        point,
    )?;
    let Some((source, offset, rect)) = endpoint else {
        return Ok(v8::null(scope).into());
    };
    let node = crate::live_layout_dom::wrap_elements(scope, document, &[source], 3)?
        .get_index(scope, 0)
        .ok_or("native caret source wrapping interrupted")?;
    let rect = deno_core::serde_v8::to_v8(scope, [rect.x, rect.y, rect.width, rect.height])
        .map_err(|error| error.to_string())?;
    let offset = v8::Integer::new_from_unsigned(scope, offset as u32);
    Ok(null_record(
        scope,
        [("node", node), ("offset", offset.into()), ("rect", rect)],
    )?
    .into())
}

#[derive(Serialize)]
pub(crate) struct CaretGeometry {
    rect: [f32; 4],
}
#[op2(reentrant)]
#[serde]
pub(crate) fn op_live_caret_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node: v8::Local<'s, v8::Object>,
    offset: u32,
) -> Result<CaretGeometry, JsErrorBox> {
    caret_geometry(scope, node, offset as usize)
        .map(|rect| CaretGeometry { rect })
        .map_err(geometry_error)
}
fn caret_geometry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node: v8::Local<'s, v8::Object>,
    offset: usize,
) -> Result<[f32; 4], String> {
    match extract_caret_rect(scope, node, offset)? {
        Some(rect) => Ok(rect),
        None => Ok([0.0; 4]),
    }
}

fn extract_caret_rect<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node: v8::Local<'s, v8::Object>,
    offset: usize,
) -> Result<Option<[f32; 4]>, String> {
    let Some(prep) = prepare_caret(scope, node)? else {
        return Ok(None);
    };
    let units = prep
        .input
        .tree
        .capture
        .original_text
        .get(&prep.source)
        .ok_or("native caret original text is unavailable")?;
    if caret_offset_outside(&prep.view, prep.source, offset, units) {
        return Ok(None);
    }
    let rect = caret_edge_rect(&prep.view, prep.source, offset)?;
    let translation = caret_scroll_translation(prep.context, &prep.view, prep.source)?;
    Ok(Some([
        rect.x - translation[0],
        rect.y - translation[1],
        rect.width,
        rect.height,
    ]))
}

struct CaretPrep<'s> {
    input: crate::live_layout_dom::NativeLayoutInput<'s>,
    view: std::rc::Rc<LayoutView>,
    context: v8::Local<'s, v8::Context>,
    source: turbo_dom_layout::layout_snapshot::SourceId,
}

fn prepare_caret<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node: v8::Local<'s, v8::Object>,
) -> Result<Option<CaretPrep<'s>>, String> {
    let mut input = crate::live_layout_dom::capture(scope, node)?;
    if !input.connected || !input.browsing_context {
        return Ok(None);
    }
    let context = input
        .owner_context
        .ok_or("native caret owner realm unavailable")?;
    let viewport = viewport(scope, context)?;
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let source = crate::live_layout::source_id(input.tree.document_id(), input.handle);
    if !view
        .snapshot
        .text_sources()
        .iter()
        .any(|text| text.source_id == source)
    {
        // Pre-#184 behaviour returned Err here, but round-2 review caught
        // that CaretPosition.getClientRect() is spec'd never to throw — a
        // missing text source for a connected node is observationally a 0×0
        // caret. Keep Ok(None) so the top-level op returns [0.0; 4] and the
        // JS DOMRect is 0×0 at (0,0) rather than propagating an exception
        // that spec-compliant page JS doesn't expect.
        return Ok(None);
    }
    Ok(Some(CaretPrep {
        input,
        view,
        context,
        source,
    }))
}

fn caret_offset_outside(
    view: &LayoutView,
    source: turbo_dom_layout::layout_snapshot::SourceId,
    offset: usize,
    units: &[u16],
) -> bool {
    offset > units.len()
        || units.is_empty()
        || view
            .snapshot
            .source(source)
            .is_some_and(|value| value.excluded_from_layout)
}

fn caret_edge_rect(
    view: &LayoutView,
    source: turbo_dom_layout::layout_snapshot::SourceId,
    offset: usize,
) -> Result<turbo_dom_layout::layout_snapshot::Rect, String> {
    let boxes = view
        .snapshot
        .text_range_boxes(source, offset, offset)
        .map_err(|error| error.to_string())?;
    Ok(boxes
        .first()
        .ok_or("native caret source edge is unplaced")?
        .transformed_bounds)
}

fn caret_scroll_translation(
    context: v8::Local<v8::Context>,
    view: &LayoutView,
    source: turbo_dom_layout::layout_snapshot::SourceId,
) -> Result<[f32; 2], String> {
    let state = scroll_state(context);
    let offsets = state.values.borrow();
    turbo_dom_layout::cssom_view::scroll::scroll_translation(
        &view.snapshot,
        &view.styles,
        source,
        &offsets,
    )
}

#[op2(nofast, reentrant)]
pub(crate) fn op_live_media_match<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    #[string] source: &str,
) -> Result<bool, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .filter(|context| window.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal invocation"))?;
    let viewport = viewport(scope, context).map_err(JsErrorBox::generic)?;
    crate::live_stylesheets::Conditions::media(viewport.as_ref(), source)
        .map_err(JsErrorBox::generic)
}

fn producer_media_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: v8::Local<'s, v8::Function>,
    namespace: v8::Local<'s, v8::Object>,
    window: v8::Local<'s, v8::Object>,
    source: &str,
) -> Result<bool, String> {
    let source = v8::String::new(scope, source).ok_or("Media query allocation failed")?;
    let value = callback
        .call(scope, namespace.into(), &[source.into(), window.into()])
        .ok_or("Producer media evaluation failed")?;
    v8::Local::<v8::Boolean>::try_from(value)
        .map(|value| value.value())
        .map_err(|_| "Producer media provider returned a non-boolean result".into())
}
#[op2(nofast, reentrant)]
pub(crate) fn op_capture_media_defaults<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    callback: v8::Local<'s, v8::Function>,
    namespace: v8::Local<'s, v8::Object>,
) -> Result<bool, JsErrorBox> {
    let context = window
        .get_creation_context(scope)
        .filter(|context| window.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal media owner"))?;
    if context
        .get_slot::<crate::media_defaults::CapturedMedia>()
        .is_some()
    {
        return Ok(false);
    }
    // Bootstrap calls this before guest execution, once per actual document realm.
    v8::tc_scope!(let scope,scope);
    let defaults = crate::media_defaults::CapturedMedia::capture(|source| {
        producer_media_value(scope, callback, namespace, window, source)
    })
    .map_err(JsErrorBox::generic)?;
    context.set_slot(std::rc::Rc::new(defaults));
    Ok(true)
}
#[op2(nofast, reentrant)]
pub(crate) fn op_live_media_provider<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    window: v8::Local<'s, v8::Object>,
    #[string] source: &str,
) -> Result<bool, JsErrorBox> {
    if source.len() > 65536 {
        return Err(JsErrorBox::range_error("Media query exceeds 64 KiB"));
    }
    let context = window
        .get_creation_context(scope)
        .filter(|context| window.strict_equals(context.global(scope).into()))
        .ok_or_else(|| JsErrorBox::type_error("Illegal media owner"))?;
    let view = viewport(scope, context).map_err(JsErrorBox::generic)?;
    let media = ViewportMedia {
        width: view.width,
        height: view.height,
        initial_font_size: 16.0,
        device_scale: view.device_scale as f32,
        host: view.host,
    };
    let defaults = context
        .get_slot::<crate::media_defaults::CapturedMedia>()
        .ok_or_else(|| JsErrorBox::generic("Native media defaults unavailable"))?;
    let result = media.matches_with(source, &mut |feature| match media.host_feature(feature) {
        Some(value) => value,
        None => Ok(defaults.feature(feature)),
    });
    result.map_err(JsErrorBox::generic)
}

/// The admitted child viewport's affine map into its parent's viewport.
pub(crate) fn frame_viewport_transform<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    host: v8::Local<'s, v8::Object>,
) -> Result<[f64; 6], String> {
    let (view, id, rect, used) =
        rendered_box(scope, host)?.ok_or("Frame has no admitted layout box")?;
    if view.zoom(id) != 1.0 {
        return Err("Frame coordinate conversion with CSS zoom is unsupported".into());
    }
    let source = view
        .snapshot
        .source(id)
        .ok_or("Frame layout source is unavailable")?;
    let fragment = source
        .fragment_indices
        .iter()
        .map(|&index| &view.snapshot.fragments()[index])
        .find(|fragment| {
            fragment.kind == turbo_dom_layout::layout_snapshot::GeometryKind::BorderBox
        })
        .ok_or("Frame border geometry is unavailable")?;
    let mut matrix = view
        .snapshot
        .native_world_transform(fragment.index)
        .ok_or("Frame transform is unsupported")?;
    let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
    if determinant == 0.0 || matrix.iter().any(|value| !value.is_finite()) {
        return Err("Frame transform is singular or non-finite".into());
    }
    let context = host
        .get_creation_context(scope)
        .ok_or("Frame layout owner is unavailable")?;
    let state = scroll_state(context);
    let shift = turbo_dom_layout::cssom_view::scroll::scroll_translation(
        &view.snapshot,
        &view.styles,
        id,
        &state.values.borrow(),
    )?;
    let content = used.content_rect(rect);
    matrix[4] +=
        matrix[0] * f64::from(content.x) + matrix[2] * f64::from(content.y) - f64::from(shift[0]);
    matrix[5] +=
        matrix[1] * f64::from(content.x) + matrix[3] * f64::from(content.y) - f64::from(shift[1]);
    Ok(matrix)
}

pub(crate) fn viewport_dimensions<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> Result<[f64; 2], String> {
    let viewport = viewport(scope, context)?;
    Ok([f64::from(viewport.width), f64::from(viewport.height)])
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn release_initializer_after_network_progress(
        listener: tokio::net::TcpListener,
        release: std::sync::mpsc::SyncSender<()>,
    ) {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let address = listener.local_addr().unwrap();
        let client = async {
            let mut socket = tokio::net::TcpStream::connect(address).await?;
            socket.write_all(&[7]).await?;
            let mut reply = [0];
            socket.read_exact(&mut reply).await?;
            assert_eq!(reply, [9]);
            Ok::<_, std::io::Error>(())
        };
        let server = async {
            let (mut socket, _) = listener.accept().await?;
            let mut request = [0];
            socket.read_exact(&mut request).await?;
            assert_eq!(request, [7]);
            socket.write_all(&[9]).await?;
            Ok::<_, std::io::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(1), async {
            tokio::try_join!(client, server)
        })
        .await
        .expect("session startup prevented the network driver from progressing")
        .unwrap();
        release.send(()).unwrap();
    }

    fn cold_session_startup() {
        assert!(
            system_fonts().get().is_none(),
            "subprocess font cache was warm"
        );
        let (started, initialization_started) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        let initializer = std::thread::spawn(move || {
            system_fonts().get_or_init(|| {
                started.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(2)).expect(
                    "PageSession blocked its current-thread network driver during font startup",
                );
                FontRegistry::load_system(SystemFontPolicy::Html)
            });
        });
        initialization_started.recv().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let network = tokio::spawn(release_initializer_after_network_progress(
                    listener, release,
                ));
                let mut page = crate::PageSession::open(
                    "<body>cold startup</body>",
                    "https://startup.invalid/",
                    "",
                    "",
                    5000,
                )
                .await
                .unwrap();
                network.await.unwrap();
                assert_eq!(
                    page.eval("globalThis.__RESULT=document.body.textContent")
                        .await
                        .unwrap(),
                    "cold startup"
                );
                page.close();
            });
        initializer.join().unwrap();
        assert!(system_fonts().get().is_some());
    }

    #[test]
    fn cold_session_startup_keeps_current_thread_network_driven() {
        const CHILD: &str = "TURBO_SURF_FONT_STARTUP_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            cold_session_startup();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "live_layout_backend::startup_tests::cold_session_startup_keeps_current_thread_network_driven",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "cold startup subprocess failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(test)]
mod recapture_tests {
    use super::v8;
    use std::cell::RefCell;

    thread_local! {
        /// A script run between a geometry read's capture and its layout, and how
        /// many more times it runs.
        static AFTER_CAPTURE: RefCell<Option<(String, usize)>> = const { RefCell::new(None) };
    }

    pub(super) fn after_capture<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        owner_context: Option<v8::Local<'s, v8::Context>>,
    ) {
        let source = AFTER_CAPTURE.with(|hook| {
            let mut hook = hook.borrow_mut();
            let (source, runs) = hook.as_mut()?;
            let source = source.clone();
            *runs -= 1;
            if *runs == 0 {
                *hook = None;
            }
            Some(source)
        });
        let Some(source) = source else {
            return;
        };
        // Geometry ops can enter in the private service realm; the fixture
        // mutates the actual document whose capture is being invalidated.
        let context = owner_context.expect("the recapture fixture needs a document owner");
        let scope = &mut v8::ContextScope::new(scope, context);
        let source = v8::String::new(scope, &source).unwrap();
        v8::Script::compile(scope, source, None)
            .and_then(|script| script.run(scope))
            .expect("the after-capture mutation failed");
    }

    fn mutate_after_capture(source: &str, runs: usize) {
        AFTER_CAPTURE.with(|hook| *hook.borrow_mut() = Some((source.to_owned(), runs)));
    }

    fn pending() -> bool {
        AFTER_CAPTURE.with(|hook| hook.borrow().is_some())
    }

    const PAGE: &str =
        "<!doctype html><body style=margin:0><div id=a style=width:10px;height:10px></div>";
    const WIDEN: &str =
        "document.getElementById('a').setAttribute('style','width:50px;height:10px')";
    const WIDTH: &str =
        "globalThis.__RESULT=document.getElementById('a').getBoundingClientRect().width";

    async fn page() -> crate::PageSession {
        crate::PageSession::open(PAGE, "https://recapture.test/", "", "", 5000)
            .await
            .unwrap()
    }

    /// Before S5 this read failed ("native layout tree changed after its capture").
    #[tokio::test(flavor = "current_thread")]
    async fn a_mutation_between_capture_and_layout_is_laid_out_fresh() {
        let mut page = page().await;
        mutate_after_capture(WIDEN, 1);
        assert_eq!(page.eval(WIDTH).await.unwrap(), "50");
        assert!(!pending());
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn document_hit_test_recaptures_a_source_mutated_after_its_capture() {
        let mut page = page().await;
        mutate_after_capture(WIDEN, 1);
        let hit = "globalThis.__RESULT=document.elementFromPoint(30,5).id";
        assert_eq!(page.eval(hit).await.unwrap(), "a");
        assert!(!pending());
        assert_eq!(page.eval(hit).await.unwrap(), "a");
        assert_eq!(page.eval(WIDTH).await.unwrap(), "50");
        page.close();
    }

    /// Before S5 this read returned the cached layout of the outdated capture (10).
    #[tokio::test(flavor = "current_thread")]
    async fn a_stale_capture_is_not_served_from_the_layout_cache() {
        let mut page = page().await;
        assert_eq!(page.eval(WIDTH).await.unwrap(), "10");
        mutate_after_capture(WIDEN, 1);
        assert_eq!(page.eval(WIDTH).await.unwrap(), "50");
        assert!(!pending());
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_tree_that_keeps_changing_under_its_capture_is_reported() {
        let mut page = page().await;
        mutate_after_capture(
            "document.getElementById('a').appendChild(document.createElement('span'))",
            usize::MAX,
        );
        let error = page.eval(WIDTH).await.unwrap_err();
        assert!(
            error.contains("native layout tree kept changing during its capture"),
            "{error}"
        );
        AFTER_CAPTURE.with(|hook| *hook.borrow_mut() = None);
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_source_removed_after_its_capture_is_reported() {
        let mut page = page().await;
        mutate_after_capture("document.getElementById('a').remove()", 1);
        let error = page.eval(WIDTH).await.unwrap_err();
        assert!(
            error.contains("native layout source left its document after its capture"),
            "{error}"
        );
        page.close();
    }
}

#[cfg(test)]
mod zoom_adjust_tests {
    use super::{adjust_int, unzoom};

    #[test]
    fn adjust_int_matches_blink_absolute_zoom_rounding() {
        // Unzoomed values pass through; zooming out truncates the quotient.
        assert_eq!(adjust_int(101, 1.0), 101);
        assert_eq!(adjust_int(101, 0.5), 202);
        assert_eq!(adjust_int(-101, 0.5), -202);
        // Zooming in first moves the value away from zero to undo truncation.
        assert_eq!(adjust_int(200, 2.0), 100);
        assert_eq!(adjust_int(201, 2.0), 101);
        assert_eq!(adjust_int(-200, 2.0), -100);
        assert_eq!(adjust_int(-201, 2.0), -101);
        assert_eq!(adjust_int(10, 3.0), 3);
        assert_eq!(unzoom(15, 2.0), 8);
        assert_eq!(unzoom(-15, 2.0), -8);
    }
}

/// Coordinates from the host-owned viewport scroll state.
pub(crate) fn touch_page_coordinates(
    context: v8::Local<v8::Context>,
    client: [f64; 2],
) -> [f64; 2] {
    let state = scroll_state(context);
    let values = state.values.borrow();
    let offset = values
        .get(&turbo_dom_layout::cssom_view::scroll::VIEWPORT)
        .copied()
        .unwrap_or([0.0, 0.0]);
    [client[0] + offset[0], client[1] + offset[1]]
}

/// Reuse the native hit engine; no guest method participates in touch routing.
pub(crate) fn touch_hit_candidates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    point: [f64; 2],
) -> Result<v8::Local<'s, v8::Array>, String> {
    hit(scope, document, point)
}

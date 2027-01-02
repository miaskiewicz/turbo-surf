//! Numbered synthetic screenshots with cached, document-scoped action references.
use crate::retained::{LiveCommand, ReadCommand};
use crate::set_of_mark_overlay::MarkBox;
use crate::snapshot_views::{Control, Options, Scope};
use crate::{Session, Tree};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use turbo_dom_raster::{ImageAssets, ScreenshotOptions, ScreenshotRect, Viewport};

const MAX_ELEMENTS: usize = 16384;
const MAX_SCENE_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

// Installed before page scripts, with the retained driver's captured handle lookup.
pub(crate) const DRIVER_FACTORY: &str = r#"((doc, controls, resolve) => {
  const apply = Reflect.apply, create = Object.create, plain = Object.setPrototypeOf;
  const all = Document.prototype.querySelectorAll;
  const tag = Object.getOwnPropertyDescriptor(Element.prototype, 'tagName').get;
  const parent = Object.getOwnPropertyDescriptor(Node.prototype, 'parentNode').get;
  const listLength = Object.getOwnPropertyDescriptor(NodeList.prototype, 'length').get;
  const item = NodeList.prototype.item;
  const get = WeakMap.prototype.get, set = WeakMap.prototype.set;
  const MapCtor = WeakMap, LocalError = Error;
  return () => {
    const nodes = apply(all, doc, ['*']);
    const count = apply(listLength, nodes, []);
    if (count > 16384) throw new LocalError('Annotation scene exceeds 16384 elements');
    const positions = new MapCtor(), structure = plain([], null), indices = create(null);
    for (let at = 0; at < count; at++) {
      const node = apply(item, nodes, [at]);
      apply(set, positions, [node, at]);
      const p = apply(get, positions, [apply(parent, node, [])]);
      structure[at] = {__proto__:null,tag:apply(tag,node,[]),parent:p===undefined?null:p};
    }
    const captured = controls(false);
    let units = 0;
    const fields = ['key','role','name','value','form'];
    for (let at = 0; at < captured.controls.length; at++) {
      const control = captured.controls[at];
      for (let field = 0; field < fields.length; field++) {
        const value = control[fields[field]];
        if (typeof value === 'string') units += value.length;
      }
      if (units > 65536) throw new LocalError('Annotation metadata exceeds 65536 UTF-16 units');
      const index = apply(get, positions, [resolve(+control.key)]);
      if (index === undefined) throw new LocalError('Annotation control is outside its serialized document');
      indices[control.key] = index;
    }
    return {__proto__:null,controls:captured.controls,total:captured.total,indices,structure};
  };
})"#;

pub(crate) fn driver(base: &str) -> String {
    format!("__tsNs.annotationCaptureFactory = {DRIVER_FACTORY};\n{base}")
}

#[derive(Debug, Deserialize)]
struct Structure {
    tag: String,
    parent: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct Scene {
    controls: Vec<Control>,
    total: usize,
    indices: BTreeMap<String, usize>,
    structure: Vec<Structure>,
}

pub(super) fn handles(name: &str, args: &Value) -> bool {
    name == "annotated_screenshot"
        || (name == "screenshot" && args.get("annotate").is_some_and(|value| value != false))
}

fn integer(args: &Value, key: &str, default: usize) -> Result<usize, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("{key} must be an unsigned integer")),
    }
}

fn options(args: &Value) -> Result<Options, String> {
    if args.get("snapshot").is_some() {
        return Err(
            "Annotated screenshots require the current document, not a history snapshot".into(),
        );
    }
    if args
        .get("annotate")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err("annotate must be a boolean".into());
    }
    if args.get("format").is_some_and(|value| value != "png") {
        return Err("Annotated screenshots support PNG only".into());
    }
    let max_controls = integer(args, "max_marks", 50)?;
    if !(1..=200).contains(&max_controls) {
        return Err("max_marks must be between 1 and 200".into());
    }
    let options = Options {
        max_controls,
        max_bytes: integer(args, "max_bytes", 32768)?,
        forms_only: false,
        observed_total: None,
    };
    options.validate()?;
    Ok(options)
}

pub(crate) fn capture_scene(
    page: &mut turbo_surf_render::PageSession,
    document: &turbo_surf_render::DocumentHandle,
    snapshot: &mut Value,
) -> Result<(), String> {
    let source = page.read_in_document(document, "return __tsNs.mcp.annotationControls();")?;
    snapshot["_annotations"] = decode_scene(&source)?;
    let pixels = page.read_in_document(document, "return __tsNs.exactCanvasAssetFrames();")?;
    snapshot["_canvas_frames"] = Value::String(exact_canvas_frames(&pixels)?);
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExactCanvases {
    canvases: Vec<ExactCanvas>,
    zero_sized_canvases: Vec<usize>,
}

#[derive(Deserialize)]
struct ExactCanvas {
    index: usize,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn exact_canvas_frames(source: &str) -> Result<String, String> {
    if source.len() > MAX_SCENE_BYTES {
        return Err("Annotation canvas source exceeds 16 MiB".into());
    }
    let source: ExactCanvases = serde_json::from_str(source)
        .map_err(|error| format!("Invalid native annotation canvas source: {error}"))?;
    validate_canvases(&source)?;
    let mut frames = BTreeMap::new();
    for frame in source.canvases {
        let content = turbo_dom_raster::CanvasContent::Rgba {
            width: frame.width,
            height: frame.height,
            pixels: frame.rgba,
        };
        frames.insert(
            frame.index,
            json!({"width":frame.width,"height":frame.height,
            "ops":crate::canvas_seed(&content)?}),
        );
    }
    let encoded = serde_json::to_string(&frames)
        .map_err(|error| format!("Cannot encode annotation canvas pixels: {error}"))?;
    if encoded.len() > MAX_SCENE_BYTES {
        return Err("Annotation canvas frames exceed 16 MiB".into());
    }
    Ok(encoded)
}

fn validate_canvases(source: &ExactCanvases) -> Result<(), String> {
    if source.canvases.len() + source.zero_sized_canvases.len() > 256 {
        return Err("Annotation canvas capture exceeds 256 initialized canvases".into());
    }
    let mut indices = BTreeSet::new();
    for index in &source.zero_sized_canvases {
        if *index >= MAX_ELEMENTS || !indices.insert(*index) {
            return Err("Annotation canvas source has duplicate identities".into());
        }
    }
    for frame in &source.canvases {
        validate_canvas(frame)?;
        if frame.index >= MAX_ELEMENTS || !indices.insert(frame.index) {
            return Err("Annotation canvas source has duplicate identities".into());
        }
    }
    Ok(())
}

fn validate_canvas(frame: &ExactCanvas) -> Result<(), String> {
    let bytes = u64::from(frame.width)
        .checked_mul(u64::from(frame.height))
        .and_then(|pixels| pixels.checked_mul(4));
    if frame.width == 0 || frame.height == 0 || bytes.is_none_or(|bytes| bytes > 4 * 1024 * 1024) {
        return Err("Annotation canvas exceeds the 4 MiB nonzero RGBA source limit".into());
    }
    if Some(frame.rgba.len() as u64) != bytes {
        return Err("Annotation canvas RGBA length differs from its dimensions".into());
    }
    Ok(())
}

fn decode_scene(source: &str) -> Result<Value, String> {
    if source.len() > MAX_SCENE_BYTES {
        return Err("Annotation scene exceeds 16 MiB".into());
    }
    serde_json::from_str(source)
        .map_err(|error| format!("Invalid native annotation scene: {error}"))
}

fn scene(snapshot: &Value) -> Result<Scene, String> {
    let scene: Scene = serde_json::from_value(snapshot["_annotations"].clone())
        .map_err(|error| format!("Invalid annotation scene: {error}"))?;
    let html = snapshot["html"]
        .as_str()
        .ok_or("Annotation scene has no HTML")?;
    validate_structure(html, &scene)?;
    Ok(scene)
}

fn validate_structure(html: &str, scene: &Scene) -> Result<(), String> {
    if scene.structure.len() > MAX_ELEMENTS || scene.controls.len() > 1024 {
        return Err("Annotation scene exceeds its element/control bound".into());
    }
    let tree = Tree::parse(html);
    let elements = tree.query_selector_all("*");
    if elements.len() != scene.structure.len() {
        return Err("Serialized annotation document changed its element structure".into());
    }
    let positions: BTreeMap<_, _> = elements
        .iter()
        .enumerate()
        .map(|(index, node)| (*node, index))
        .collect();
    for (node, expected) in elements.iter().zip(&scene.structure) {
        let parent = tree
            .parent(*node)
            .and_then(|node| positions.get(&node))
            .copied();
        if tree.tag_name(*node).as_deref() != Some(&expected.tag) || parent != expected.parent {
            return Err("Serialized annotation document changed its element structure".into());
        }
    }
    let mut keys = BTreeSet::new();
    for control in &scene.controls {
        if !keys.insert(&control.key)
            || !valid_key(&control.key)
            || scene
                .indices
                .get(&control.key)
                .is_none_or(|index| *index >= elements.len())
        {
            return Err("Annotation controls have invalid or duplicate source identities".into());
        }
    }
    if scene.total < scene.controls.len() {
        return Err("Annotation control count is inconsistent".into());
    }
    Ok(())
}

fn valid_key(key: &str) -> bool {
    key.parse::<u32>()
        .is_ok_and(|id| id > 0 && id.to_string() == key)
}

pub(crate) struct Painted {
    png: Vec<u8>,
    width: u32,
    height: u32,
    rects: Vec<Option<ScreenshotRect>>,
    scale: f64,
}

/// Geometry and pixels use identical immutable HTML, CSS, resources and options.
pub(crate) fn paint(
    html: &str,
    css: &str,
    viewport: Viewport,
    images: &ImageAssets,
    options: &ScreenshotOptions,
    indices: &[usize],
) -> Result<Painted, String> {
    let prepared = turbo_dom_raster::PreparedScreenshot::new(html, css, viewport, images, options);
    let (width, height) = prepared.pixel_size()?;
    admit_pixels(width, height)?;
    let rects =
        turbo_dom_raster::screenshot_element_rects(html, css, viewport, images, options, indices)?;
    let png = prepared.png()?;
    admit_png(&png)?;
    Ok(Painted {
        png,
        width,
        height,
        rects,
        scale: options.device_scale,
    })
}

fn admit_pixels(width: u32, height: u32) -> Result<(), String> {
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("Annotated screenshot exceeds 16 megapixels".into());
    }
    Ok(())
}

fn admit_png(png: &[u8]) -> Result<(), String> {
    if png.len() > MAX_IMAGE_BYTES {
        return Err("Annotated screenshot PNG exceeds 8 MiB".into());
    }
    Ok(())
}

fn clipped(rect: ScreenshotRect, width: f64, height: f64) -> Option<ScreenshotRect> {
    if ![rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    let x = f64::from(rect.x).max(0.0);
    let y = f64::from(rect.y).max(0.0);
    let right = (f64::from(rect.x) + f64::from(rect.width)).min(width);
    let bottom = (f64::from(rect.y) + f64::from(rect.height)).min(height);
    (right > x && bottom > y).then_some(ScreenshotRect {
        x: x as f32,
        y: y as f32,
        width: (right - x) as f32,
        height: (bottom - y) as f32,
    })
}

fn markable(
    controls: Vec<Control>,
    rects: Vec<Option<ScreenshotRect>>,
    width: u32,
    height: u32,
    scale: f64,
) -> Result<Vec<(Control, ScreenshotRect)>, String> {
    if controls.len() != rects.len() {
        return Err("Annotation geometry count differs from controls".into());
    }
    let width = f64::from(width) / scale;
    let height = f64::from(height) / scale;
    Ok(controls
        .into_iter()
        .zip(rects)
        .filter_map(|(control, rect)| {
            rect.and_then(|rect| clipped(rect, width, height))
                .map(|rect| (control, rect))
        })
        .collect())
}

fn boxes(
    snapshot: &crate::snapshot_views::Snapshot,
    marked: &[(Control, ScreenshotRect)],
    scale: f64,
) -> (Vec<MarkBox>, Vec<Value>) {
    let rects: BTreeMap<_, _> = marked
        .iter()
        .map(|(control, rect)| (&control.key, rect))
        .collect();
    let mut boxes = Vec::new();
    let mut legend = Vec::new();
    for (index, entry) in snapshot.controls.iter().enumerate() {
        let rect = rects[&entry.control.key];
        let mark = index as u32 + 1;
        boxes.push(MarkBox {
            number: mark,
            x: f64::from(rect.x) * scale,
            y: f64::from(rect.y) * scale,
            width: f64::from(rect.width) * scale,
            height: f64::from(rect.height) * scale,
        });
        legend.push(json!({"mark":mark,"ref":entry.reference,"role":entry.control.role,"name":entry.control.name,
            "bbox":{"x":rect.x,"y":rect.y,"width":rect.width,"height":rect.height}}));
    }
    (boxes, legend)
}

struct Projection<'a> {
    session: &'a mut Session,
    previous: Option<crate::retained_tools::ProjectedFrame>,
}

impl<'a> Projection<'a> {
    fn enter(session: &'a mut Session, snapshot: &Value) -> Result<Self, String> {
        let previous = crate::retained_tools::ProjectedFrame::enter(session, snapshot)?;
        Ok(Self {
            session,
            previous: Some(previous),
        })
    }
}

impl Drop for Projection<'_> {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            previous.restore(self.session);
        }
    }
}

fn budget(args: &Value) -> Result<Duration, String> {
    let milliseconds = integer(args, "timeout_ms", 5000)?;
    if !(1..=30000).contains(&milliseconds) {
        return Err("timeout_ms must be between 1 and 30000".into());
    }
    Ok(Duration::from_millis(milliseconds as u64))
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let options = options(args)?;
    let deadline = Instant::now() + budget(args)?;
    let snapshot = session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::AnnotatedSnapshot),
        )
        .await?;
    let scene = scene(&snapshot)?;
    let indices: Vec<_> = scene
        .controls
        .iter()
        .map(|control| scene.indices[&control.key])
        .collect();
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or("Annotated screenshot timed out")?;
    let painted = {
        let projection = Projection::enter(session, &snapshot)?;
        tokio::time::timeout(
            remaining,
            projection
                .session
                .screenshot_capture(args, |html, css, viewport, images, opts| {
                    paint(html, css, viewport, images, opts, &indices)
                }),
        )
        .await
        .map_err(|_| "Annotated screenshot timed out".to_owned())??
    };
    ensure_deadline(deadline)?;
    finish(session, &snapshot, scene, painted, options, deadline)
}

fn ensure_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("Annotated screenshot timed out".into());
    }
    Ok(())
}

fn finish(
    session: &mut Session,
    snapshot: &Value,
    scene: Scene,
    painted: Painted,
    mut options: Options,
    deadline: Instant,
) -> Result<Value, String> {
    let scope: Scope = serde_json::from_value(snapshot.clone())
        .map_err(|error| format!("Invalid annotation scope: {error}"))?;
    let marked = markable(
        scene.controls,
        painted.rects,
        painted.width,
        painted.height,
        painted.scale,
    )?;
    let controls: Vec<_> = marked.iter().map(|(control, _)| control.clone()).collect();
    options.observed_total = Some(scene.total);
    let mut snapshots = session.snapshots.clone();
    let captured = snapshots.capture(
        scope,
        snapshot["url"]
            .as_str()
            .ok_or("Annotation scene has no URL")?,
        &crate::title_of(&Tree::parse(
            snapshot["html"]
                .as_str()
                .ok_or("Annotation scene has no HTML")?,
        )),
        &controls,
        options,
    )?;
    let (boxes, legend) = boxes(&captured, &marked, painted.scale);
    let png = crate::set_of_mark_overlay::overlay_marks(&painted.png, &boxes)?;
    admit_png(&png)?;
    let result = json!({"format":"png","mimeType":"image/png","width":painted.width,"height":painted.height,
        "base64":STANDARD.encode(png),"snapshot_id":captured.id,"scope":captured.scope,"legend":legend,
        "count":captured.controls.len(),"total":captured.total,"truncated":captured.truncated});
    ensure_deadline(deadline)?;
    session.snapshots = snapshots;
    Ok(result)
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "screenshot") {
        tool["inputSchema"]["properties"]["annotate"] = json!({"type":"boolean","default":false});
        tool["inputSchema"]["properties"]["max_marks"] =
            json!({"type":"integer","minimum":1,"maximum":200,"default":50});
        tool["inputSchema"]["properties"]["max_bytes"] =
            json!({"type":"integer","minimum":512,"maximum":65536,"default":32768});
    }
    let mut properties = json!({"session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},
        "document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},
        "max_marks":{"type":"integer","minimum":1,"maximum":200,"default":50},"max_bytes":{"type":"integer","minimum":512,"maximum":65536,"default":32768},
        "deviceScale":{"type":"number","exclusiveMinimum":0,"default":1}});
    for key in ["external_css", "images", "fonts", "full_page"] {
        properties[key] = json!({"type":"boolean"});
    }
    for key in ["width", "height"] {
        properties[key] = json!({"type":"integer","minimum":1,"maximum":16384});
    }
    list.push(json!({"name":"annotated_screenshot","description":"Numbered PNG of the current serialized document with cached opaque snapshot refs. Geometry uses the same synthetic paint inputs; 16 megapixels/8 MiB PNG limit. Canvas uses native exact RGBA; unproved/tainted state rejects. Refs retain frame scope. History images and SVG reject.",
        "inputSchema":{"type":"object","properties":properties,"additionalProperties":false}}));
}

#[cfg(test)]
#[path = "annotated_screenshot_tests.rs"]
mod tests;

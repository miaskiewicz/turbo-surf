//! set_of_mark_screenshot (#561): the canonical set-of-mark input for multimodal
//! agents. A synthetic screenshot (native layout + paint, no browser — the same
//! raster path the `screenshot` tool uses) with NUMBERED boxes drawn over the
//! actionable elements, plus a legend mapping each mark number to the element's
//! stable `ref`, role, name and bbox so the agent can then invoke a ref.
//!
//! The tool is deliberately thin: it reuses `scan_affordances` (#560) for the
//! element set + each element's live-layout geometry and ref, reuses the
//! `screenshot` raster path for the base image, and hands the boxes to
//! [`crate::set_of_mark_overlay`] for the pure pixel overlay. It marks only what
//! `scan_affordances` returns, and only elements it has a usable box for; bboxes
//! are the live-layout rects, never invented. Geometry is viewport-relative, so
//! the boxes land on a page scrolled to the top (`scrollY == 0`), the state a
//! fresh retained Page is in.
use crate::set_of_mark_overlay::MarkBox;
use crate::Session;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};

// Default and hard cap on how many elements get a numbered box (#547-style
// bounding): too many boxes make the overlay unreadable, so the default stays
// small and `truncated` reports when the markable set was larger.
const MAX_MARKS_DEFAULT: usize = 50;
const MAX_MARKS_CAP: usize = 200;

// The affordance groups that carry a geometry rect, in a fixed walk order so the
// mark numbering is deterministic. `overlays` is excluded: those entries (consent
// banners, modals surfaced by heuristics) carry no geometry.
const GROUP_ORDER: &[&str] = &[
    "links",
    "buttons",
    "form_controls",
    "submission_points",
    "aria_widgets",
    "load_more",
];

// One resolved mark: a stable identity plus the box to draw.
struct Mark {
    number: u32,
    reference: String,
    role: String,
    name: String,
    rect: Rect,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Mark {
    fn to_box(&self) -> MarkBox {
        MarkBox {
            number: self.number,
            x: self.rect.x,
            y: self.rect.y,
            width: self.rect.width,
            height: self.rect.height,
        }
    }

    fn legend(&self) -> Value {
        json!({
            "mark": self.number,
            "ref": self.reference,
            "role": self.role,
            "name": self.name,
            "bbox": {
                "x": self.rect.x,
                "y": self.rect.y,
                "width": self.rect.width,
                "height": self.rect.height,
            },
        })
    }
}

/// Live-tier entry point (the static tier has no live-layout geometry).
pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let cap = max_marks(args)?;
    let report = crate::scan_affordances::run(session, &affordance_args(args)?).await?;
    let (marks, mark_truncated) = collect_marks(&report, cap);
    let (png, width, height) = base_screenshot(session, args).await?;
    let boxes: Vec<MarkBox> = marks.iter().map(Mark::to_box).collect();
    let overlaid = crate::set_of_mark_overlay::overlay_marks(&png, &boxes)?;
    let legend: Vec<Value> = marks.iter().map(Mark::legend).collect();
    let descriptor = session.artifact_create(overlaid, "set-of-mark.png", "image/png")?;
    let truncated = mark_truncated || report["truncated"].as_bool().unwrap_or(false);
    Ok(json!({
        "artifact_id": descriptor.id,
        "legend": legend,
        "count": marks.len(),
        "truncated": truncated,
        "view": report["view"],
        "image": { "width": width, "height": height, "mimeType": "image/png" },
    }))
}

/// Static/no-JS tier: geometry needs the live layout, so the capability is honest
/// about requiring a retained Page rather than drawing boxes it cannot place.
pub(super) fn static_unsupported() -> Result<Value, String> {
    Err("set_of_mark_screenshot needs live-layout geometry; open a retained Page with create_page first".into())
}

// Build the `scan_affordances` arguments: force live-layout geometry, drop the
// listener work the overlay never uses, raise the item cap so the mark cap (not
// the scan cap) governs, and map the set-of-mark `view` onto the scan's views.
fn affordance_args(args: &Value) -> Result<Value, String> {
    let mut scan = passthrough(args);
    scan["include_geometry"] = json!(true);
    scan["include_handlers"] = json!(false);
    scan["max_items"] = json!(MAX_MARKS_CAP * 4);
    scan["view"] = json!(scan_view(args)?);
    Ok(scan)
}

// Map the tool's `view` (affordances | forms | all) onto a scan view. `affordances`
// and `all` both mean the full actionable set; `forms` narrows to form controls
// and submission points.
fn scan_view(args: &Value) -> Result<&'static str, String> {
    match args.get("view").and_then(Value::as_str) {
        None | Some("affordances") | Some("all") => Ok("all"),
        Some("forms") => Ok("forms"),
        Some(other) => Err(format!(
            "set_of_mark_screenshot: view must be affordances, forms, or all (got '{other}')"
        )),
    }
}

// Screenshot arguments: the same address + `full_page` the caller passed, forced
// to PNG (the overlay decodes and re-encodes PNG). Tool-specific keys are left
// out so the raster path sees only what it understands.
fn screenshot_args(args: &Value) -> Value {
    let mut shot = passthrough(args);
    if let Some(full_page) = args.get("full_page") {
        shot["full_page"] = full_page.clone();
    }
    shot["format"] = json!("png");
    shot
}

// Carry only the live-addressing keys forward to a reused tool. `session_name`
// is deliberately dropped: by the time this runs the session is already the
// selected one, and re-forwarding it would re-resolve against an inner table.
fn passthrough(args: &Value) -> Value {
    let mut out = json!({});
    for key in ["target", "frame", "document_generation", "timeout_ms"] {
        if let Some(value) = args.get(key) {
            out[key] = value.clone();
        }
    }
    out
}

// Resolve the `max_marks` bound (1..=200, default 50).
fn max_marks(args: &Value) -> Result<usize, String> {
    match args.get("max_marks") {
        None => Ok(MAX_MARKS_DEFAULT),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or("max_marks must be an unsigned integer")?;
            if number == 0 || number as usize > MAX_MARKS_CAP {
                Err(format!("max_marks must be between 1 and {MAX_MARKS_CAP}"))
            } else {
                Ok(number as usize)
            }
        }
    }
}

// Capture the base screenshot over the same address and decode its PNG bytes.
// Routing through `call_tool` reuses the `screenshot` tool whole, including its
// address-scoped live snapshot refresh (tree/paint/canvas state), so the base
// image matches the geometry the affordance scan read.
async fn base_screenshot(
    session: &mut Session,
    args: &Value,
) -> Result<(Vec<u8>, u32, u32), String> {
    let shot = crate::call_tool(session, "screenshot", &screenshot_args(args)).await?;
    let base64 = shot["base64"]
        .as_str()
        .ok_or("set_of_mark_screenshot: the base screenshot produced no PNG")?;
    let bytes = BASE64
        .decode(base64)
        .map_err(|error| format!("set_of_mark_screenshot: bad screenshot base64: {error}"))?;
    let width = shot["width"].as_u64().unwrap_or(0) as u32;
    let height = shot["height"].as_u64().unwrap_or(0) as u32;
    Ok((bytes, width, height))
}

// Flatten the grouped affordance report into ordered marks, keeping only entries
// with a usable (positive-area) box and capping the count.
fn collect_marks(report: &Value, cap: usize) -> (Vec<Mark>, bool) {
    let groups = &report["groups"];
    let mut entries: Vec<&Value> = Vec::new();
    for key in GROUP_ORDER {
        let Some(array) = groups.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in array {
            match item.get("controls").and_then(Value::as_array) {
                Some(controls) => entries.extend(controls.iter()),
                None => entries.push(item),
            }
        }
    }
    let markable: Vec<(&Value, Rect)> = entries
        .into_iter()
        .filter_map(|entry| rect_of(entry).map(|rect| (entry, rect)))
        .collect();
    let truncated = markable.len() > cap;
    let marks = markable
        .iter()
        .take(cap)
        .enumerate()
        .map(|(index, (entry, rect))| mark_from(index as u32 + 1, entry, *rect))
        .collect();
    (marks, truncated)
}

// A positive-area live-layout rect for one entry, or `None` when geometry is
// absent (static tier, hidden element) or the box is empty.
fn rect_of(entry: &Value) -> Option<Rect> {
    let rect = entry.get("geometry")?.get("rect")?;
    let width = rect.get("width")?.as_f64()?;
    let height = rect.get("height")?.as_f64()?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(Rect {
        x: rect.get("x")?.as_f64()?,
        y: rect.get("y")?.as_f64()?,
        width,
        height,
    })
}

// Build a mark from an entry and its already-resolved rect.
fn mark_from(number: u32, entry: &Value, rect: Rect) -> Mark {
    Mark {
        number,
        reference: entry["ref"].as_str().unwrap_or_default().to_string(),
        role: entry["role"].as_str().unwrap_or_default().to_string(),
        name: entry["name"].as_str().unwrap_or_default().to_string(),
        rect,
    }
}

#[cfg(test)]
#[path = "set_of_mark_tests.rs"]
mod tests;

//! Bounded visual projections over the published raster comparison API.
use crate::{
    retained::{LiveCommand, ReadCommand},
    Session,
};
use serde_json::{json, Value};
use std::time::Duration;
use turbo_dom_raster::{DecodedScreenshot, ScreenshotRect, TransparentRgb};

const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_PNG: usize = 16 * 1024 * 1024;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "screenshot_diff" | "url_diff")
}

fn number(args: &Value, key: &str, default: f64) -> Result<f64, String> {
    args.get(key).map_or(Ok(default), |v| {
        v.as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| format!("{key} must be a finite number"))
    })
}
fn flag(args: &Value, key: &str) -> Result<bool, String> {
    args.get(key).map_or(Ok(false), |v| {
        v.as_bool()
            .ok_or_else(|| format!("{key} must be a boolean"))
    })
}
fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{key} must be a nonempty string"))
}
fn threshold(args: &Value) -> Result<f64, String> {
    let n = number(args, "threshold", 0.0)?;
    if !(0.0..=1.0).contains(&n) {
        return Err("threshold must be between 0 and 1".into());
    }
    Ok(n)
}
fn budget(args: &Value) -> Result<u64, String> {
    match args.get("timeout_ms") {
        None => Ok(30000),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=30000).contains(n))
            .ok_or_else(|| "timeout_ms must be an integer from 1 to 30000".into()),
    }
}
fn decode(bytes: &[u8]) -> Result<DecodedScreenshot, String> {
    if bytes.len() > MAX_PNG {
        return Err("Diff PNG exceeds 16 MiB".into());
    }
    let (w, h) = crate::png_dims(bytes).ok_or("Diff input is not PNG")?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS || w == 0 || h == 0 {
        return Err("Diff PNG exceeds pixel bound or is empty".into());
    }
    let image = turbo_dom_layout::image::decode_png_rgba(bytes).ok_or("Invalid diff PNG")?;
    DecodedScreenshot::new(image.width, image.height, image.rgba)
}

struct Compared {
    report: Value,
    png: Option<Vec<u8>>,
}
fn compare(
    a: &DecodedScreenshot,
    b: &DecodedScreenshot,
    tolerance: f64,
) -> Result<Compared, String> {
    let dimensions = json!({"before":[a.width(),a.height()],"after":[b.width(),b.height()]});
    if (a.width(), a.height()) != (b.width(), b.height()) {
        return Ok(Compared {
            report: json!({"comparable":false,"reason":"dimensions differ","dimensions":dimensions}),
            png: None,
        });
    }
    let exact = turbo_dom_raster::compare_screenshots(a, b, TransparentRgb::Compare)?;
    let mut changed = 0u64;
    let mut pixels = Vec::with_capacity(a.rgba().len());
    for (delta, current) in exact
        .image
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba().as_chunks::<4>().0.iter())
    {
        if f64::from(delta[0]) / 255.0 > tolerance {
            changed += 1;
            pixels.extend_from_slice(&[255, 0, 255, 255]);
        } else {
            pixels.extend_from_slice(&[current[0] / 3, current[1] / 3, current[2] / 3, 255]);
        }
    }
    let png = DecodedScreenshot::new(b.width(), b.height(), pixels)?.png()?;
    if png.len() > MAX_PNG {
        return Err("Diff output PNG exceeds 16 MiB".into());
    }
    Ok(Compared {
        report: json!({"comparable":true,"dimensions":dimensions,"threshold":tolerance,"changed_pixels":changed,"compared_pixels":exact.compared_pixels,"mismatch_percent":100.0*changed as f64/exact.compared_pixels as f64,"metric":"maximum absolute stored RGBA channel difference / 255; strictly greater than threshold","kind":"same-engine-synthetic-pixels"}),
        png: Some(png),
    })
}
fn publish(session: &mut Session, mut result: Compared) -> Result<Value, String> {
    if let Some(png) = result.png {
        let artifact = session.artifact_create(png, "visual-diff.png", "image/png")?;
        result.report["diff_image"] =
            json!({"id":artifact.id,"mime":artifact.mime,"size":artifact.size});
    }
    Ok(result.report)
}

fn region(args: &Value, snapshot: &Value) -> Result<Option<ScreenshotRect>, String> {
    if args.get("selector").is_none() {
        return Ok(None);
    }
    let b = &snapshot["_diff_box"];
    let n = |k| {
        b[k].as_f64()
            .filter(|n| n.is_finite() && n.abs() <= f64::from(f32::MAX))
            .map(|n| n as f32)
            .ok_or_else(|| format!("Missing finite selector {k}"))
    };
    let rect = ScreenshotRect {
        x: n("x")?,
        y: n("y")?,
        width: n("width")?,
        height: n("height")?,
    };
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return Err("Selector has no visible area".into());
    }
    Ok(Some(rect))
}
pub(crate) fn capture_native(
    page: &mut turbo_surf_render::PageSession,
    document: &turbo_surf_render::DocumentHandle,
    snapshot: &Value,
    args: &Value,
) -> Result<Vec<u8>, String> {
    let clip = region(args, snapshot)?;
    let mut owned = Session::new();
    owned.accept_live_snapshot(snapshot)?;
    let width = args["width"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("Missing diff viewport width")?;
    let height = args["height"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("Missing diff viewport height")?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("Diff viewport exceeds 16 megapixels or is empty".into());
    }
    let html = owned
        .live_paint_html
        .as_deref()
        .ok_or("Missing captured diff HTML")?;
    let idl = turbo_dom_raster::IdlStates {
        indeterminate_inputs: owned.indeterminate_input_indices.iter().copied().collect(),
    };
    page.diff_capture_in_document(
        document,
        html,
        &owned.canvases,
        &idl,
        (
            turbo_dom_raster::Viewport { width, height },
            flag(args, "full_page")?,
            clip,
        ),
    )
}
async fn capture(session: &mut Session, args: &Value) -> Result<DecodedScreenshot, String> {
    use base64::Engine;
    let mut query = args.clone();
    query["width"] = json!(session.viewport.width);
    query["height"] = json!(session.viewport.height);
    let snapshot = session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::DiffCapture(query)),
        )
        .await?;
    let encoded = snapshot["_diff_png"]
        .as_str()
        .ok_or("Missing resident diff PNG")?;
    if encoded.len() > MAX_PNG.div_ceil(3) * 4 {
        return Err("Diff encoded PNG exceeds 16 MiB".into());
    }
    let png = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "Invalid resident diff PNG encoding")?;
    decode(&png)
}

async fn live(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    crate::retained_tools::call(session, name, args)
        .await
        .ok_or_else(|| format!("Unsupported diff capture operation {name}"))?
}
struct UrlCapture {
    snapshot: Value,
    image: Option<DecodedScreenshot>,
}
fn validate_url(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|_| "Invalid diff URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("URL diff supports HTTP(S) only".into());
    }
    Ok(())
}
async fn url_capture(
    url: &str,
    args: &Value,
    viewport: turbo_dom_raster::Viewport,
) -> Result<UrlCapture, String> {
    validate_url(url)?;
    let mut page = Session::new();
    page.viewport = viewport;
    live(
        &mut page,
        "create_page",
        &json!({"url":url,"timeout_ms":budget(args)?}),
    )
    .await?;
    let wait = args
        .get("wait_until")
        .and_then(Value::as_str)
        .unwrap_or("load");
    live(
        &mut page,
        "wait_for_load_state",
        &json!({"state":wait,"timeout_ms":budget(args)?}),
    )
    .await?;
    let snapshot = crate::snapshot_tools::call(
        &mut page,
        "snapshot",
        &json!({"view":"interactive","max_controls":256,"max_bytes":65536}),
    )
    .await
    .ok_or("Snapshot capture unavailable")??;
    let image = if flag(args, "screenshot")? {
        Some(capture(&mut page, args).await?)
    } else {
        None
    };
    live(&mut page, "close_session", &json!({})).await?;
    Ok(UrlCapture { snapshot, image })
}
fn semantic(before: &Value, after: &Value) -> Result<Value, String> {
    let mut store = crate::snapshot_views::SnapshotStore::default();
    let mut ids = Vec::new();
    for snapshot in [before, after] {
        let mut scope: crate::snapshot_views::Scope =
            serde_json::from_value(snapshot["scope"].clone())
                .map_err(|e| format!("Invalid diff scope: {e}"))?;
        // Independent native documents are matched by control position, not by
        // frame or target. Clear the frame so the diff keys on position alone
        // across two unrelated pages.
        scope.frame = None;
        let entries = snapshot["controls"]
            .as_array()
            .ok_or("Missing diff controls")?;
        let mut controls = Vec::new();
        for (position, entry) in entries.iter().enumerate() {
            let mut control: crate::snapshot_views::Control = serde_json::from_value(entry.clone())
                .map_err(|e| format!("Invalid diff control: {e}"))?;
            // Independent native documents do not share handle identities.
            control.key = position.to_string();
            controls.push(control);
        }
        let result = store.capture(
            scope,
            snapshot["url"].as_str().unwrap_or(""),
            snapshot["title"].as_str().unwrap_or(""),
            &controls,
            crate::snapshot_views::Options {
                max_controls: 256,
                max_bytes: 65536,
                forms_only: false,
                observed_total: Some(
                    snapshot["total"].as_u64().ok_or("Missing control total")? as usize
                ),
            },
        )?;
        ids.push(result.id);
    }
    Ok(json!(store.diff(&ids[0], &ids[1], 65536)?))
}
async fn urls(
    session: &mut Session,
    args: &Value,
    tolerance: f64,
    deadline: tokio::time::Instant,
) -> Result<Value, String> {
    let before = url_capture(text(args, "before_url")?, args, session.viewport).await?;
    let after = url_capture(text(args, "after_url")?, args, session.viewport).await?;
    let mut result = json!({"semantic":semantic(&before.snapshot,&after.snapshot)?,"semantic_identity":"control position within independent document; no cross-document native identity","before_url":before.snapshot["url"],"after_url":after.snapshot["url"]});
    if let (Some(a), Some(b)) = (before.image, after.image) {
        let compared = compare(&a, &b, tolerance)?;
        if tokio::time::Instant::now() >= deadline {
            return Err("Visual diff deadline exceeded".into());
        }
        result["visual"] = publish(session, compared)?;
    }
    if tokio::time::Instant::now() >= deadline {
        return Err("Visual diff deadline exceeded".into());
    }
    Ok(result)
}
fn validate(args: &Value) -> Result<(), String> {
    flag(args, "full_page")?;
    flag(args, "screenshot")?;
    if args.get("selector").is_some() {
        text(args, "selector")?;
    }
    if let Some(wait) = args.get("wait_until") {
        if !matches!(
            wait.as_str(),
            Some("load" | "domcontentloaded" | "networkidle")
        ) {
            return Err("wait_until must be load, domcontentloaded, or networkidle".into());
        }
    }
    Ok(())
}
fn validate_call(name: &str, args: &Value) -> Result<(), String> {
    if name == "url_diff" {
        validate_url(text(args, "before_url")?)?;
        validate_url(text(args, "after_url")?)?;
        if ["target", "frame", "document_generation"]
            .iter()
            .any(|k| args.get(k).is_some())
        {
            return Err(
                "URL diff uses isolated pages; target/frame/generation do not apply".into(),
            );
        }
    }
    Ok(())
}
async fn current_diff(
    session: &mut Session,
    args: &Value,
    tolerance: f64,
    deadline: tokio::time::Instant,
) -> Result<Value, String> {
    let baseline = session.artifact_read(text(args, "baseline")?)?;
    if baseline.mime != "image/png" {
        return Err("baseline must be image/png".into());
    }
    let before = decode(&baseline.bytes)?;
    let after = capture(session, args).await?;
    let compared = compare(&before, &after, tolerance)?;
    if tokio::time::Instant::now() >= deadline {
        return Err("Visual diff deadline exceeded".into());
    }
    publish(session, compared)
}
pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let tolerance = threshold(args)?;
    validate(args)?;
    validate_call(name, args)?;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(budget(args)?);
    tokio::time::timeout_at(deadline, async {
        if name == "url_diff" {
            return urls(session, args, tolerance, deadline).await;
        }
        current_diff(session, args, tolerance, deadline).await
    })
    .await
    .map_err(|_| "Visual diff deadline exceeded".to_string())?
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for name in ["screenshot_diff", "url_diff"] {
        list.push(json!({"name":name,"description":"Bounded same-engine visual diff using published Turbo-DOM RGBA comparison. screenshot_diff compares baseline PNG artifact with current retained page; url_diff uses fresh isolated HTTP(S) pages and always returns semantic controls. Threshold is max stored RGBA delta/255; changed magenta, unchanged dimmed. Unequal dimensions are not compared.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"baseline":{"type":"string"},"before_url":{"type":"string"},"after_url":{"type":"string"},"threshold":{"type":"number","minimum":0,"maximum":1,"default":0},"selector":{"type":"string","minLength":1},"full_page":{"type":"boolean"},"screenshot":{"type":"boolean"},"wait_until":{"enum":["load","domcontentloaded","networkidle"]},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1}}}}));
    }
}
#[cfg(test)]
#[path = "visual_diff_tests.rs"]
mod tests;

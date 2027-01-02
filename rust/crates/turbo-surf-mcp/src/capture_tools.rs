//! Bounded capture and document-content exposure for retained Pages.
use crate::{retained::LiveCommand, Session};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use turbo_surf_render::{DocumentHandle, PageSession};

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const IMAGE_METADATA_BYTES: usize = ",\"imageEncoding\":\"base64-original-resource\"".len();

pub(crate) struct AssetRequest {
    pub refs: Vec<String>,
    pub canvases: bool,
    pub decoded: bool,
}

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "set_content" | "capture_assets")
}

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let command = match name {
        "set_content" => {
            let (html, wait_until) = content(args)?;
            LiveCommand::SetContent { html, wait_until }
        }
        _ => LiveCommand::CaptureAssets(asset_request(args)?),
    };
    let result = session.live_command(args, command).await?;
    if name == "set_content" {
        session.accept_live_snapshot(&result)?;
        return Ok(crate::retained_tools::public_snapshot(result));
    }
    Ok(result)
}

fn content(args: &Value) -> Result<(String, String), String> {
    let html = args["html"]
        .as_str()
        .ok_or("set_content: html must be a string")?;
    if html.len() > crate::retained::MAX_HTML {
        return Err("set_content: HTML exceeds 16 MiB".into());
    }
    let wait = match args.get("wait_until") {
        None => "load",
        Some(value) => value.as_str().ok_or("wait_until must be a string")?,
    };
    if !matches!(wait, "load" | "domcontentloaded" | "networkidle") {
        return Err("wait_until must be load, domcontentloaded, or networkidle".into());
    }
    Ok((html.into(), wait.into()))
}

fn asset_request(args: &Value) -> Result<AssetRequest, String> {
    let refs = match args.get("refs") {
        None => Vec::new(),
        Some(value) => {
            let refs = value.as_array().ok_or("refs must be an array")?;
            if refs.len() > 60 {
                return Err("capture_assets accepts at most 60 image references".into());
            }
            refs.iter()
                .map(|value| {
                    let reference = value.as_str().ok_or("Image references must be strings")?;
                    if reference.is_empty() || reference.len() > 8192 {
                        return Err("Image references must contain 1 to 8192 bytes".into());
                    }
                    Ok(reference.to_owned())
                })
                .collect::<Result<Vec<_>, String>>()?
        }
    };
    let canvases = match args.get("canvases") {
        None => true,
        Some(value) => value.as_bool().ok_or("canvases must be a boolean")?,
    };
    let decoded = match args.get("decoded") {
        None => false,
        Some(value) => value.as_bool().ok_or("decoded must be a boolean")?,
    };
    Ok(AssetRequest {
        refs,
        canvases,
        decoded,
    })
}

pub(super) fn device_scale(args: &Value) -> Result<f64, String> {
    let scale = match args.get("deviceScale") {
        None => 1.0,
        Some(value) => value.as_f64().ok_or("deviceScale must be a number")?,
    };
    if !scale.is_finite() || scale <= 0.0 || !(scale as f32).is_finite() || scale as f32 == 0.0 {
        return Err("deviceScale must be positive and within the native painter range".into());
    }
    Ok(scale)
}

pub(super) fn pixel_size(width: u32, height: u32, scale: f64) -> Result<[u32; 2], String> {
    let width = (f64::from(width) * scale).round();
    let height = (f64::from(height) * scale).round();
    if !width.is_finite()
        || !height.is_finite()
        || width < 1.0
        || height < 1.0
        || width > u32::MAX as f64
        || height > u32::MAX as f64
    {
        return Err("screenshot: scaled dimensions exceed the pixel range".into());
    }
    let size = [width as u32, height as u32];
    if u64::from(size[0]) * u64::from(size[1]) > crate::MAX_SCREENSHOT_PIXELS {
        return Err("screenshot: scaled surface exceeds the 16384x16384 pixel budget".into());
    }
    Ok(size)
}

fn image_query(request: &AssetRequest) -> String {
    let budget = MAX_RESPONSE_BYTES - IMAGE_METADATA_BYTES - usize::from(request.canvases) * 64;
    json!({"refs":&request.refs,"maxBytes":budget,"decoded":request.decoded}).to_string()
}

pub(crate) fn capture(
    page: &mut PageSession,
    document: &DocumentHandle,
    request: AssetRequest,
) -> Result<Value, String> {
    let encoded =
        page.screenshot_target_image_assets(document.page_id(), &image_query(&request))?;
    let mut result = bounded_json(&encoded)?;
    result["imageEncoding"] = json!(if request.decoded {
        "base64-decoded-png"
    } else {
        "base64-original-resource"
    });
    ensure_response_size(&result)?;
    if request.canvases {
        let source = page.read_in_document(document, "return __tsNs.exactCanvasAssetFrames();")?;
        let remaining = MAX_RESPONSE_BYTES.saturating_sub(result.to_string().len());
        let (canvases, zero_sized) = encode_canvases_with_budget(&source, remaining)?;
        result["canvases"] = canvases;
        result["zeroSizedCanvases"] = zero_sized;
    }
    ensure_response_size(&result)?;
    Ok(result)
}

fn bounded_json(source: &str) -> Result<Value, String> {
    if source.len() > MAX_RESPONSE_BYTES {
        return Err("capture_assets response exceeds 16 MiB; select fewer image references".into());
    }
    serde_json::from_str(source).map_err(|error| format!("Invalid native capture result: {error}"))
}

fn ensure_response_size(value: &Value) -> Result<(), String> {
    if value.to_string().len() > MAX_RESPONSE_BYTES {
        return Err(
            "capture_assets response exceeds 16 MiB; disable canvases or select fewer images"
                .into(),
        );
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExactCanvases {
    canvases: Vec<ExactCanvas>,
    zero_sized_canvases: Vec<usize>,
}

#[derive(serde::Deserialize)]
struct ExactCanvas {
    index: usize,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn encode_canvases_with_budget(source: &str, budget: usize) -> Result<(Value, Value), String> {
    if source.len() > MAX_RESPONSE_BYTES {
        return Err("Canvas asset source exceeds 16 MiB before parsing".into());
    }
    let frames: ExactCanvases = serde_json::from_str(source)
        .map_err(|error| format!("Invalid native exact canvas frames: {error}"))?;
    if frames.canvases.len() + frames.zero_sized_canvases.len() > 256 {
        return Err("Exact canvas asset capture exceeds 256 initialized canvases".into());
    }
    let mut bytes = 0u64;
    for frame in &frames.canvases {
        let count = validate_exact_frame(frame)?;
        bytes = bytes.saturating_add(count);
        if bytes > crate::MAX_RETAINED_CANVAS_BYTES {
            return Err("Canvas asset capture exceeds the 64 MiB RGBA budget".into());
        }
    }
    let mut canvases = Vec::new();
    // Reserve delimiters and the two response field names before accumulating.
    let mut remaining = budget
        .checked_sub(64)
        .ok_or("Canvas asset response exceeds its remaining byte budget")?;
    for index in &frames.zero_sized_canvases {
        charge_bytes(&mut remaining, index.to_string().len() + 1)?;
    }
    for frame in frames.canvases {
        let png = encode_exact_png(&frame)?;
        let encoded_size = png.len().div_ceil(3) * 4;
        if encoded_size > remaining {
            return Err("Canvas asset response exceeds its remaining byte budget".into());
        }
        let record = json!({"index":frame.index,"width":frame.width,"height":frame.height,
            "mimeType":"image/png","base64":STANDARD.encode(png)});
        charge_bytes(&mut remaining, record.to_string().len() + 1)?;
        canvases.push(record);
    }
    Ok((json!(canvases), json!(frames.zero_sized_canvases)))
}

fn validate_exact_frame(frame: &ExactCanvas) -> Result<u64, String> {
    let bytes = u64::from(frame.width)
        .checked_mul(u64::from(frame.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or("Exact canvas dimensions overflow the RGBA budget")?;
    if frame.width == 0 || frame.height == 0 || bytes > 4 * 1024 * 1024 {
        return Err(
            "Exact canvas asset readback exceeds the 4 MiB per-source limit or has zero dimensions"
                .into(),
        );
    }
    if bytes != frame.rgba.len() as u64 {
        return Err("Exact native canvas RGBA length does not match its dimensions".into());
    }
    Ok(bytes)
}

fn encode_exact_png(frame: &ExactCanvas) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("Cannot encode exact canvas PNG header: {error}"))?;
        writer
            .write_image_data(&frame.rgba)
            .map_err(|error| format!("Cannot encode exact canvas PNG pixels: {error}"))?;
    }
    Ok(bytes)
}

fn charge_bytes(remaining: &mut usize, bytes: usize) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or("Canvas asset response exceeds its remaining byte budget")?;
    Ok(())
}

#[cfg(test)]
fn encode_canvases(source: &str) -> Result<(Value, Value), String> {
    encode_canvases_with_budget(source, MAX_RESPONSE_BYTES)
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "screenshot") {
        tool["inputSchema"]["properties"]["deviceScale"] = json!({"type":"number","exclusiveMinimum":0,"default":1,"description":"Output pixels per CSS pixel; CSS layout viewport is unchanged."});
    }
    for (name, description, extra, required) in [
        ("set_content", "Replace a retained Page's HTML through its native parser/resource lifecycle. Existing Window state remains. Page targets/popups only; child-frame addressing is unsupported.", json!({"html":{"type":"string","maxLength":16777216},"wait_until":{"enum":["load","domcontentloaded","networkidle"],"default":"load"}}), json!(["html"])),
        ("capture_assets", "Read resident images without refetching, plus native exact 2D canvas PNGs (4 MiB RGBA/source). Images keep original bytes by default; decoded:true exports real EXIF-oriented PNGs with a conservative pre-decode response budget. Bad/unsupported image decode and tainted/unproved canvas states reject. Missing/evicted refs are absent. Zero-sized canvases are listed separately. Page targets only; response limit 16 MiB.", json!({"refs":{"type":"array","maxItems":60,"items":{"type":"string","minLength":1,"maxLength":8192}},"canvases":{"type":"boolean","default":true},"decoded":{"type":"boolean","default":false}}), json!([])),
    ] {
        let mut properties = json!({"session_name":{"type":"string"},"target":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}});
        properties.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    }
}

#[cfg(test)]
#[path = "capture_tools_tests.rs"]
mod tests;

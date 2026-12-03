//! Snapshot canvas state enters every native screenshot path as owned op logs.
use super::*;
use turbo_dom_raster::{capture_resources, PreparedScreenshot};

fn upload(color: [u8; 4]) -> String {
    serde_json::json!([["putImageData", [{"width": 1, "height": 1, "data": color}, 0, 0]]])
        .to_string()
}

fn options(entries: &[(usize, String)]) -> CaptureOptions {
    let ops: HashMap<_, _> = entries.iter().cloned().collect();
    CaptureOptions::from_json(&serde_json::json!({"canvasOps": ops}).to_string()).unwrap()
}

fn prepare(html: &str, config: &CaptureOptions) -> PreparedScreenshot {
    let viewport = Viewport {
        width: 4,
        height: 3,
    };
    let assets = ImageAssets::new();
    config
        .with_options(html, "", viewport, &assets, None, |opts| {
            Ok(PreparedScreenshot::new(html, "", viewport, &assets, opts))
        })
        .unwrap()
}

fn pixel(scene: &PreparedScreenshot, x: u32, y: u32) -> [u8; 4] {
    image::load_from_memory(&scene.png().unwrap())
        .unwrap()
        .to_rgba8()
        .get_pixel(x, y)
        .0
}

#[test]
fn uploaded_pixels_replace_prior_pixels_and_dirty_transparency() {
    let log = serde_json::json!([
        ["fillRect", [0, 0, 2, 1], "red"],
        ["translate", [100, 100]],
        ["putImageData", [{"width": 2, "height": 1, "data": [0,0,255,255,255,0,0,0]}, 0,0,1,0,1,1]]
    ])
    .to_string();
    let mut config = options(&[(0, log)]);
    config.omit_background = true;
    let scene = prepare(
        "<style>html,body{margin:0}canvas{display:block}</style><canvas width=2 height=1></canvas>",
        &config,
    );
    assert_eq!(pixel(&scene, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&scene, 1, 0), [0, 0, 0, 0]);
}

#[test]
fn canvas_indices_skip_templates_and_keep_each_document_canvas() {
    let config = options(&[(0, upload([255, 0, 0, 255])), (1, upload([0, 0, 255, 255]))]);
    let html = "<style>html,body{margin:0}canvas{display:block}</style><template><canvas></canvas></template><canvas width=1 height=1></canvas><canvas width=1 height=1></canvas>";
    let scene = prepare(html, &config);
    assert_eq!(pixel(&scene, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&scene, 0, 1), [0, 0, 255, 255]);
    assert!(scene.svg().unwrap().contains("image/png;base64,"));
}

#[test]
fn prepared_scene_owns_pixels_after_snapshot_options_are_dropped() {
    let html =
        "<style>html,body{margin:0}canvas{display:block}</style><canvas width=1 height=1></canvas>";
    let original = prepare(html, &options(&[(0, upload([255, 0, 0, 255]))]));
    let changed = prepare(html, &options(&[(0, upload([0, 0, 255, 255]))]));
    assert_eq!(pixel(&original, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&changed, 0, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&original, 0, 0), [255, 0, 0, 255]);
}

#[test]
fn canvas_payloads_preserve_resource_admission_and_intrinsic_metadata() {
    let config = options(&[(0, upload([255, 0, 0, 255]))]);
    let metadata =
        crate::image_metadata::parse_metadata(r#"{"needed.png":{"width":2,"height":2}}"#).unwrap();
    let viewport = Viewport {
        width: 4,
        height: 3,
    };
    let html = "<style>html,body{margin:0}canvas,img{display:block}</style><canvas width=1 height=1></canvas><img src=needed.png>";
    let native = config.base_options(Some(&metadata));
    assert_eq!(native.canvases.unwrap().len(), 1);
    assert_eq!(native.image_metadata.unwrap()["needed.png"].width, 2);
    let plan = capture_resources(html, "", viewport, &metadata, &native);
    assert_eq!(plan.pixel_urls, ["needed.png"]);
}

#[test]
fn malformed_canvas_maps_error_and_unparseable_logs_remain_blank() {
    for value in [
        serde_json::json!({"canvasOps": {"not-an-index": "[]"}}),
        serde_json::json!({"canvasOps": {"0": []}}),
    ] {
        assert!(CaptureOptions::from_json(&value.to_string()).is_err());
    }
    let mut config = options(&[(0, "not json".into())]);
    config.omit_background = true;
    let scene = prepare(
        "<style>html,body{margin:0}</style><canvas width=1 height=1></canvas>",
        &config,
    );
    assert_eq!(pixel(&scene, 0, 0), [0, 0, 0, 0]);
    assert!(CaptureOptions::default()
        .base_options(None)
        .canvases
        .is_none());
}

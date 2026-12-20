use super::*;

#[test]
fn exact_canvas_pixels_seed_once_without_drawing_log_replay() {
    let pixels = [255, 0, 0, 255, 0, 0, 0, 0];
    let encoded = exact_canvas_frames(
        &json!({"canvases":[{
        "index":3,"width":2,"height":1,"rgba":pixels}],"zeroSizedCanvases":[1]})
        .to_string(),
    )
    .unwrap();
    let frames: BTreeMap<usize, crate::CapturedCanvasFrame> =
        serde_json::from_str(&encoded).unwrap();
    assert_eq!(frames.len(), 1);
    let frame = &frames[&3];
    let ops: Value = serde_json::from_str(&frame.ops).unwrap();
    assert_eq!(ops.as_array().unwrap().len(), 1);
    assert_eq!(ops[0][0], "putImageData");
    assert_eq!(
        turbo_dom_raster::canvas_ops_rgba(frame.width, frame.height, &frame.ops).unwrap(),
        pixels
    );
    assert_eq!(
        exact_canvas_frames(r#"{"canvases":[],"zeroSizedCanvases":[]}"#).unwrap(),
        "{}"
    );
    assert_eq!(
        exact_canvas_frames(r#"{"canvases":[],"zeroSizedCanvases":[0]}"#).unwrap(),
        "{}"
    );
}

#[test]
fn exact_canvas_source_rejects_bad_sizes_identities_and_budget() {
    assert!(exact_canvas_frames(&" ".repeat(MAX_SCENE_BYTES + 1))
        .unwrap_err()
        .contains("16 MiB"));
    for source in [
        "no JSON",
        "{}",
        r#"{"canvases":[],"zeroSizedCanvases":[-1]}"#,
    ] {
        assert!(exact_canvas_frames(source)
            .unwrap_err()
            .contains("Invalid native"));
    }
    let frame =
        |width, height, rgba: Value| json!({"index":0,"width":width,"height":height,"rgba":rgba});
    for item in [
        frame(0, 1, json!([])),
        frame(1, 0, json!([])),
        frame(u32::MAX, u32::MAX, json!([])),
        frame(1024, 1025, json!([])),
        frame(1, 1, json!([0, 0, 0])),
    ] {
        assert!(exact_canvas_frames(
            &json!({"canvases":[item],"zeroSizedCanvases":[]}).to_string()
        )
        .is_err());
    }
    let valid = frame(1, 1, json!([0, 0, 0, 0]));
    for source in [
        json!({"canvases":[],"zeroSizedCanvases":[0,0]}),
        json!({"canvases":[],"zeroSizedCanvases":[MAX_ELEMENTS]}),
        json!({"canvases":[],"zeroSizedCanvases":vec![0;257]}),
        json!({"canvases":[valid.clone()],"zeroSizedCanvases":[0]}),
        json!({"canvases":[valid.clone(),valid.clone()],"zeroSizedCanvases":[]}),
        json!({"canvases":[{"index":MAX_ELEMENTS,"width":1,"height":1,"rgba":[0,0,0,0]}],"zeroSizedCanvases":[]}),
    ] {
        assert!(exact_canvas_frames(&source.to_string()).is_err());
    }
    validate_canvas(&ExactCanvas {
        index: 0,
        width: 1024,
        height: 1024,
        rgba: vec![0; 4 * 1024 * 1024],
    })
    .unwrap();
}

fn control(key: &str, name: &str) -> Control {
    Control {
        key: key.into(),
        role: "button".into(),
        name: name.into(),
        hint: None,
        value: None,
        checked: None,
        disabled: false,
        form: None,
    }
}

fn native_scene(html: &str) -> Value {
    let tree = Tree::parse(html);
    let elements = tree.query_selector_all("*");
    let positions: BTreeMap<_, _> = elements
        .iter()
        .enumerate()
        .map(|(index, node)| (*node, index))
        .collect();
    let structure: Vec<_> = elements
        .iter()
        .map(|node| {
            json!({"tag":tree.tag_name(*node),
        "parent":tree.parent(*node).and_then(|node|positions.get(&node)).copied()})
        })
        .collect();
    let index = elements
        .iter()
        .position(|node| tree.tag_name(*node).as_deref() == Some("BUTTON"))
        .unwrap();
    json!({"html":html,"_annotations":{"controls":[control("1","One")],"total":1,
        "indices":{"1":index},"structure":structure}})
}

#[test]
fn options_are_bounded_and_keep_ordinary_screenshots_unrouted() {
    assert!(driver("base-script").ends_with(";\nbase-script"));
    assert!(handles("annotated_screenshot", &json!({})));
    assert!(handles("screenshot", &json!({"annotate":true})));
    assert!(handles("screenshot", &json!({"annotate":"yes"})));
    assert!(!handles("screenshot", &json!({"annotate":false})));
    assert!(!handles("screenshot", &json!({})));
    assert!(!handles("text", &json!({"annotate":true})));
    assert!(ensure_deadline(Instant::now() - Duration::from_millis(1)).is_err());
    assert!(ensure_deadline(Instant::now() + Duration::from_secs(1)).is_ok());
    let defaults = options(&json!({})).unwrap();
    assert_eq!(defaults.max_controls, 50);
    assert_eq!(defaults.max_bytes, 32768);
    assert_eq!(
        options(&json!({"max_marks":200,"max_bytes":65536,"format":"png"}))
            .unwrap()
            .max_controls,
        200
    );
    for args in [
        json!({"snapshot":null}),
        json!({"annotate":1}),
        json!({"format":"svg"}),
        json!({"max_marks":0}),
        json!({"max_marks":201}),
        json!({"max_marks":false}),
        json!({"max_bytes":1}),
        json!({"max_bytes":65537}),
    ] {
        assert!(options(&args).is_err(), "{args}");
    }
    assert_eq!(budget(&json!({})).unwrap(), Duration::from_secs(5));
    for timeout in [1, 30000] {
        assert!(budget(&json!({"timeout_ms":timeout})).is_ok());
    }
    for timeout in [json!(0), json!(30001), json!(-1), json!("2")] {
        assert!(budget(&json!({"timeout_ms":timeout})).is_err());
    }
}

#[test]
fn source_join_rejects_repaired_foreign_or_inconsistent_structures() {
    let html = "<html><head></head><body><button>One</button></body></html>";
    let source = native_scene(html);
    assert!(scene(&source).is_ok());
    assert!(scene(&json!({})).is_err());
    for key in ["0", "01", "x", "4294967296"] {
        assert!(!valid_key(key));
    }
    assert!(valid_key("1"));
    assert!(valid_key(&u32::MAX.to_string()));
    assert_eq!(decode_scene("{}").unwrap(), json!({}));
    assert!(decode_scene("invalid").is_err());
    assert!(decode_scene(&" ".repeat(MAX_SCENE_BYTES + 1)).is_err());
    let mut missing = source.clone();
    missing.as_object_mut().unwrap().remove("html");
    assert!(scene(&missing).is_err());
    let mut count = source.clone();
    count["_annotations"]["structure"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(scene(&count).unwrap_err().contains("structure"));
    let mut tag = source.clone();
    tag["_annotations"]["structure"][0]["tag"] = json!("BODY");
    assert!(scene(&tag).is_err());
    let mut parent = source.clone();
    parent["_annotations"]["structure"][3]["parent"] = json!(0);
    assert!(scene(&parent).is_err());
    let mut index = source.clone();
    index["_annotations"]["indices"]["1"] = json!(999);
    assert!(scene(&index).is_err());
    let mut missing_index = source.clone();
    missing_index["_annotations"]["indices"] = json!({});
    assert!(scene(&missing_index).is_err());
    let mut duplicates = source.clone();
    duplicates["_annotations"]["controls"] = json!([control("1", "One"), control("1", "Two")]);
    assert!(scene(&duplicates).is_err());
    let mut total = source.clone();
    total["_annotations"]["total"] = json!(0);
    assert!(scene(&total).is_err());
    let mut excessive = source.clone();
    excessive["_annotations"]["structure"] =
        json!(vec![json!({"tag":"X","parent":null}); MAX_ELEMENTS + 1]);
    assert!(scene(&excessive).is_err());
    let mut controls = source;
    controls["_annotations"]["controls"] = json!(vec![control("1", "One"); 1025]);
    assert!(scene(&controls).is_err());
}

#[test]
fn painting_and_marks_share_synthetic_geometry_and_device_scale() {
    let html="<style>body{margin:0}button{position:absolute;left:20px;top:30px;width:40px;height:20px;padding:0;border:0;background:blue;font:10px/10px Arial}</style><button>One</button>";
    let tree = Tree::parse(html);
    let index = tree
        .query_selector_all("*")
        .iter()
        .position(|node| tree.tag_name(*node).as_deref() == Some("BUTTON"))
        .unwrap();
    let mut opts = ScreenshotOptions::default();
    opts.device_scale = 2.0;
    let painted = paint(
        html,
        "",
        Viewport {
            width: 100,
            height: 80,
        },
        &ImageAssets::new(),
        &opts,
        &[index, usize::MAX],
    )
    .unwrap();
    assert_eq!((painted.width, painted.height), (200, 160));
    let rect = painted.rects[0].unwrap();
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (20.0, 30.0, 40.0, 20.0)
    );
    assert!(painted.rects[1].is_none());
    let marked = markable(
        vec![control("1", "One"), control("2", "Two")],
        painted.rects,
        painted.width,
        painted.height,
        painted.scale,
    )
    .unwrap();
    assert_eq!(marked.len(), 1);
    assert!(markable(vec![], vec![None], 1, 1, 1.0).is_err());
    let mut store = crate::snapshot_views::SnapshotStore::default();
    let controls = vec![marked[0].0.clone()];
    let scope = Scope {
        target: "target".into(),
        frame: None,
        document_generation: 1,
    };
    let captured = store
        .capture(
            scope.clone(),
            "https://example.test/",
            "",
            &controls,
            Options::default(),
        )
        .unwrap();
    let (pixel_boxes, legend) = boxes(&captured, &marked, 2.0);
    assert_eq!(pixel_boxes[0].x, 40.0);
    assert_eq!(pixel_boxes[0].y, 60.0);
    assert_eq!(pixel_boxes[0].width, 80.0);
    assert_eq!(legend[0]["mark"], 1);
    assert_eq!(
        store
            .resolve(legend[0]["ref"].as_str().unwrap(), &scope, &controls)
            .unwrap(),
        "1"
    );
    let overlaid = crate::set_of_mark_overlay::overlay_marks(&painted.png, &pixel_boxes).unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&overlaid).unwrap();
    let start = ((60 * image.width + 40) * 4) as usize;
    assert_eq!(&image.rgba[start..start + 4], &[255, 36, 36, 255]);
    let (empty_boxes, empty_legend) = boxes(
        &store
            .capture(scope, "https://example.test/", "", &[], Options::default())
            .unwrap(),
        &[],
        1.0,
    );
    assert!(empty_boxes.is_empty() && empty_legend.is_empty());
    assert!(admit_pixels(4096, 4096).is_ok());
    assert!(admit_pixels(4096, 4097).is_err());
    assert!(admit_png(&vec![0; MAX_IMAGE_BYTES]).is_ok());
    assert!(admit_png(&vec![0; MAX_IMAGE_BYTES + 1]).is_err());
    opts.device_scale = 0.0;
    assert!(paint(
        html,
        "",
        Viewport {
            width: 1,
            height: 1
        },
        &ImageAssets::new(),
        &opts,
        &[]
    )
    .is_err());
}

#[test]
fn labels_clip_to_the_captured_surface_and_skip_offscreen_controls() {
    let rect = ScreenshotRect {
        x: -3.0,
        y: -4.0,
        width: 10.0,
        height: 10.0,
    };
    assert_eq!(
        clipped(rect, 5.0, 5.0),
        Some(ScreenshotRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0
        })
    );
    for rect in [
        ScreenshotRect {
            x: 10.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        },
        ScreenshotRect {
            x: 0.0,
            y: 10.0,
            width: 2.0,
            height: 2.0,
        },
        ScreenshotRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 2.0,
        },
        ScreenshotRect {
            x: f32::NAN,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        },
    ] {
        assert!(clipped(rect, 5.0, 5.0).is_none());
    }
    let marked = markable(
        vec![control("1", "outside")],
        vec![Some(ScreenshotRect {
            x: 6.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        })],
        10,
        10,
        2.0,
    )
    .unwrap();
    assert!(marked.is_empty());
}

#[test]
fn schema_adds_annotate_and_a_standalone_tool() {
    let mut tools = vec![json!({"name":"screenshot","inputSchema":{"properties":{}}})];
    schemas(&mut tools);
    assert_eq!(tools.len(), 2);
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["annotate"]["type"],
        "boolean"
    );
    assert_eq!(tools[1]["name"], "annotated_screenshot");
    assert_eq!(tools[1]["inputSchema"]["additionalProperties"], false);
}

#[test]
fn projection_restores_after_normal_drop_and_error() {
    let mut session = Session::new();
    session.load("https://root.test/", "<p>Root</p>");
    let before = crate::serialize_doc(session.tree().unwrap());
    let snapshot = json!({"url":"https://child.test/","html":"<p>Child</p>","_canvas_frames":"{}","_paint_controls":[]});
    {
        let projected = Projection::enter(&mut session, &snapshot).unwrap();
        assert_eq!(projected.session.url, "https://child.test/");
    }
    assert_eq!(session.url, "https://root.test/");
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), before);
    assert!(Projection::enter(&mut session, &json!({})).is_err());
    assert_eq!(session.url, "https://root.test/");
}

#[tokio::test]
async fn projection_restores_when_its_pending_paint_is_canceled() {
    let mut session = Session::new();
    session.load("https://root.test/", "<p>Root</p>");
    let snapshot = json!({"url":"https://child.test/","html":"<p>Child</p>","_canvas_frames":"{}","_paint_controls":[]});
    let pending = async {
        let projected = Projection::enter(&mut session, &snapshot).unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
        drop(projected);
    };
    assert!(tokio::time::timeout(Duration::from_millis(1), pending)
        .await
        .is_err());
    assert_eq!(session.url, "https://root.test/");
    assert!(crate::serialize_doc(session.tree().unwrap()).contains("Root"));
}

#[tokio::test]
async fn pending_resource_capture_cancellation_restores_projection_and_cached_refs() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/held.css", listener.local_addr().unwrap());
    let (admitted, received) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
            let mut chunk = [0; 1024];
            let size = socket.read(&mut chunk).await.unwrap();
            assert!(size > 0);
            request.extend_from_slice(&chunk[..size]);
        }
        assert!(request.starts_with(b"GET /held.css HTTP/1.1"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: 50\r\n\r\n")
            .await
            .unwrap();
        admitted.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let mut session = Session::new();
    session.load("https://root.test/", "<p>Root</p>");
    let before = crate::serialize_doc(session.tree().unwrap());
    let (snapshot, scene, painted) = finished_fixture();
    let prior = finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let prior_ref = prior["legend"][0]["ref"].as_str().unwrap().to_owned();
    let prior_entry = session.snapshots.entry_for_ref(&prior_ref).unwrap();
    let snapshot = json!({"url":"https://child.test/","html":format!("<link rel=stylesheet href='{url}'><button>Child</button>"),"_canvas_frames":"{}","_paint_controls":[]});
    {
        let args = json!({"images":false,"fonts":false});
        let mut capture = Box::pin(async {
            let projection = Projection::enter(&mut session, &snapshot).unwrap();
            projection
                .session
                .screenshot_capture(&args, |html, css, viewport, images, opts| {
                    paint(html, css, viewport, images, opts, &[])
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                result = received => result.unwrap(),
                result = &mut capture => panic!("capture completed before cancellation: {:?}", result.err()),
            }
        }).await.expect("local stylesheet request was not admitted");
        // Drop the actual resource-waiting future, as request cancellation does.
    }
    assert_eq!(session.url, "https://root.test/");
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), before);
    assert_eq!(
        session.snapshots.entry_for_ref(&prior_ref).unwrap(),
        prior_entry
    );
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[test]
fn full_page_bounds_include_lower_controls_without_inventing_viewport_marks() {
    let html="<style>html,body{margin:0;height:200px}button{position:absolute;left:2px;top:170px;width:30px;height:20px;padding:0;border:0}</style><button>Bottom</button>";
    let tree = Tree::parse(html);
    let index = tree
        .query_selector_all("*")
        .iter()
        .position(|node| tree.tag_name(*node).as_deref() == Some("BUTTON"))
        .unwrap();
    let mut opts = ScreenshotOptions::default();
    opts.device_scale = 2.0;
    opts.full_page = true;
    let full = paint(
        html,
        "",
        Viewport {
            width: 100,
            height: 50,
        },
        &ImageAssets::new(),
        &opts,
        &[index],
    )
    .unwrap();
    assert!(full.height >= 400);
    assert_eq!(
        markable(
            vec![control("1", "Bottom")],
            full.rects,
            full.width,
            full.height,
            full.scale
        )
        .unwrap()
        .len(),
        1
    );
    opts.full_page = false;
    let viewport = paint(
        html,
        "",
        Viewport {
            width: 100,
            height: 50,
        },
        &ImageAssets::new(),
        &opts,
        &[index],
    )
    .unwrap();
    assert_eq!(viewport.height, 100);
    assert!(markable(
        vec![control("1", "Bottom")],
        viewport.rects,
        viewport.width,
        viewport.height,
        viewport.scale
    )
    .unwrap()
    .is_empty());
}

fn finished_fixture() -> (Value, Scene, Painted) {
    let html="<html><head></head><body style='margin:0'><button style='width:20px;height:20px'>One</button></body></html>";
    let mut snapshot = native_scene(html);
    snapshot["target"] = json!("page-test");
    snapshot["frame"] = Value::Null;
    snapshot["document_generation"] = json!(1);
    snapshot["url"] = json!("https://example.test/");
    let scene = scene(&snapshot).unwrap();
    let indices = vec![scene.indices["1"]];
    let painted = paint(
        html,
        "",
        Viewport {
            width: 80,
            height: 60,
        },
        &ImageAssets::new(),
        &ScreenshotOptions::default(),
        &indices,
    )
    .unwrap();
    (snapshot, scene, painted)
}

#[test]
fn final_output_caches_refs_and_rejects_bad_metadata_or_geometry() {
    let mut session = Session::new();
    let (snapshot, scene, painted) = finished_fixture();
    let result = finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(result["count"], 1);
    assert_eq!(result["format"], "png");
    assert!(STANDARD
        .decode(result["base64"].as_str().unwrap())
        .unwrap()
        .starts_with(b"\x89PNG"));
    for key in ["target", "url", "html"] {
        let (mut snapshot, scene, painted) = finished_fixture();
        snapshot.as_object_mut().unwrap().remove(key);
        assert!(finish(
            &mut session,
            &snapshot,
            scene,
            painted,
            Options::default(),
            Instant::now() + Duration::from_secs(5)
        )
        .is_err());
    }
    let (snapshot, scene, mut painted) = finished_fixture();
    painted.rects.clear();
    assert!(finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5)
    )
    .is_err());
    let (snapshot, scene, mut painted) = finished_fixture();
    painted.png.clear();
    assert!(finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5)
    )
    .is_err());
    let (snapshot, scene, painted) = finished_fixture();
    assert!(finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options {
            max_bytes: 1,
            ..Options::default()
        },
        Instant::now() + Duration::from_secs(5),
    )
    .is_err());
}

#[test]
fn expired_finalization_keeps_prior_snapshot_refs() {
    let mut session = Session::new();
    let (snapshot, scene, painted) = finished_fixture();
    let first = finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let id = first["snapshot_id"].as_str().unwrap().to_string();
    let first_ref = first["legend"][0]["ref"].as_str().unwrap().to_owned();
    for _ in 1..8 {
        let (snapshot, scene, painted) = finished_fixture();
        finish(
            &mut session,
            &snapshot,
            scene,
            painted,
            Options::default(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
    }
    let before = session.snapshots.entry_for_ref(&first_ref).unwrap();
    let (snapshot, scene, painted) = finished_fixture();
    assert!(finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() - Duration::from_millis(1)
    )
    .is_err());
    assert_eq!(session.snapshots.get(&id).unwrap().id, id);
    assert_eq!(session.snapshots.entry_for_ref(&first_ref).unwrap(), before);
    let (snapshot, scene, painted) = finished_fixture();
    finish(
        &mut session,
        &snapshot,
        scene,
        painted,
        Options::default(),
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    assert!(session.snapshots.entry_for_ref(&first_ref).is_err());
}

async fn call(session: &mut Session, name: &str, args: Value) -> Result<Value, String> {
    crate::call_tool(session, name, &args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_annotations_reject_unproved_canvas_paint_and_keep_exact_uploaded_pixels() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<style>html,body{margin:0;background:blue}canvas{position:absolute;left:0;top:0}button{position:absolute;left:20px;top:20px;width:30px;height:20px}</style><canvas width=2 height=1></canvas><button>Keep</button>"})).await.unwrap();
    let args = json!({"width":80,"height":60,"external_css":false,"images":false,"fonts":false});
    let first = call(&mut session, "annotated_screenshot", args.clone())
        .await
        .unwrap();
    let previous = first["snapshot_id"].as_str().unwrap().to_string();
    for source in [
        "(()=>{const c=document.querySelector('canvas').getContext('2d');c.rect(0,0,1,1);c.clip();c.fillStyle='red';c.fillRect(0,0,2,1);return 0})()",
        "(()=>{const node=document.querySelector('canvas');node.width=2;const c=node.getContext('2d');c.shadowColor='red';c.shadowBlur=1;c.fillRect(0,0,1,1);return 0})()",
    ] {
        call(&mut session,"evaluate",json!({"script":source})).await.unwrap();
        let error = call(&mut session,"annotated_screenshot",args.clone()).await.unwrap_err();
        assert!(error.contains("Unsupported exact canvas asset readback"),"{error}");
        assert_eq!(session.snapshots.get(&previous).unwrap().id, previous);
    }
    call(&mut session,"evaluate",json!({"script":"(()=>{const node=document.querySelector('canvas');node.width=2;const c=node.getContext('2d');c.putImageData(new ImageData(new Uint8ClampedArray([255,0,0,255,0,0,0,0]),2),0,0);return 0})()"})).await.unwrap();
    let captured = call(&mut session, "annotated_screenshot", args.clone())
        .await
        .unwrap();
    let bytes = STANDARD
        .decode(captured["base64"].as_str().unwrap())
        .unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&bytes).unwrap();
    assert_eq!(&image.rgba[..8], &[255, 0, 0, 255, 0, 0, 255, 255]);
    call(&mut session,"evaluate",json!({"script":"(()=>{const c=document.querySelector('canvas');c.width=1024;c.height=1025;c.getContext('2d');return 0})()"})).await.unwrap();
    assert!(call(&mut session, "annotated_screenshot", args.clone())
        .await
        .unwrap_err()
        .contains("4 MiB"));
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('canvas').width=0;0"}),
    )
    .await
    .unwrap();
    assert_eq!(
        call(&mut session, "annotated_screenshot", args)
            .await
            .unwrap()["count"],
        1
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_annotations_return_actionable_refs_and_reject_retired_scope() {
    let mut session = Session::new();
    assert!(call(&mut session, "annotated_screenshot", json!({}))
        .await
        .unwrap_err()
        .contains("create_page"));
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<style>body{margin:0}button{position:absolute;left:20px;top:30px;width:40px;height:20px;padding:0;border:0;font:10px/10px Arial}</style><button id=x onclick='window.clicks=(window.clicks||0)+1'>One</button><button id=gone style='left:70px'>Two</button>"})).await.unwrap();
    let annotated=call(&mut session,"screenshot",json!({"annotate":true,"deviceScale":2,"width":120,"height":100,"external_css":false,"images":false,"fonts":false})).await.unwrap();
    assert_eq!(
        (
            annotated["width"].as_u64().unwrap(),
            annotated["height"].as_u64().unwrap()
        ),
        (240, 200)
    );
    assert_eq!(annotated["count"], 2);
    assert_eq!(annotated["truncated"], false);
    let reference = &annotated["legend"][0]["ref"];
    call(&mut session, "click", json!({"ref":reference}))
        .await
        .unwrap();
    assert_eq!(
        call(&mut session, "evaluate", json!({"script":"window.clicks"}))
            .await
            .unwrap(),
        1
    );
    let limited = call(
        &mut session,
        "annotated_screenshot",
        json!({"max_marks":1,"external_css":false,"images":false,"fonts":false}),
    )
    .await
    .unwrap();
    assert_eq!(limited["count"], 1);
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["total"], 2);
    let refs = annotated["legend"][1]["ref"].clone();
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('#gone').remove();true"}),
    )
    .await
    .unwrap();
    assert!(call(&mut session, "click", json!({"ref":refs}))
        .await
        .unwrap_err()
        .contains("stale"));
    assert!(call(
        &mut session,
        "annotated_screenshot",
        json!({"document_generation":opened["document_generation"].as_u64().unwrap()+1})
    )
    .await
    .is_err());
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
    assert!(call(&mut session, "annotated_screenshot", json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_annotations_use_addressed_frame_restore_projection_and_resist_guest_hooks() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/root","html":r#"<p>Root</p><iframe srcdoc="<style>body{margin:0}button{width:44px;height:20px;padding:0;border:0}</style><button>Child</button>"></iframe>"#})).await.unwrap();
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let before_url = session.url.clone();
    let before = crate::serialize_doc(session.tree().unwrap());
    call(&mut session,"evaluate",json!({"frame":frame,"script":"Document.prototype.querySelectorAll=()=>{throw 'guest query'};Element.prototype.getBoundingClientRect=()=>{throw 'guest rect'};NodeList.prototype.item=()=>{throw 'guest item'};Object.defineProperty(NodeList.prototype,'length',{get(){throw 'guest length'}});Object.prototype.selector='#decoy';true"})).await.unwrap();
    let annotated = call(
        &mut session,
        "annotated_screenshot",
        json!({"frame":frame,"external_css":false,"images":false,"fonts":false}),
    )
    .await
    .unwrap();
    assert_eq!(annotated["legend"][0]["name"], "Child");
    assert_eq!(annotated["scope"]["frame"], frame);
    assert_eq!(
        call(
            &mut session,
            "get_box",
            json!({"ref":annotated["legend"][0]["ref"]})
        )
        .await
        .unwrap()["width"],
        44
    );
    assert!(call(
        &mut session,
        "get_box",
        json!({"ref":annotated["legend"][0]["ref"],"frame":opened["frame"]})
    )
    .await
    .is_err());
    assert_eq!(session.url, before_url);
    assert_eq!(crate::serialize_doc(session.tree().unwrap()), before);
    assert!(call(
        &mut session,
        "annotated_screenshot",
        json!({"frame":"foreign"})
    )
    .await
    .is_err());
    assert!(call(
        &mut session,
        "annotated_screenshot",
        json!({"frame":frame,"deviceScale":10000})
    )
    .await
    .is_err());
    assert_eq!(session.url, before_url);
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

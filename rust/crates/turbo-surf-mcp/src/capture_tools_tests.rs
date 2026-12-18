use super::*;

#[test]
fn content_parser_covers_types_limits_and_wait_modes() {
    assert_eq!(
        content(&json!({"html":""})).unwrap(),
        ("".into(), "load".into())
    );
    for wait in ["load", "domcontentloaded", "networkidle"] {
        assert_eq!(
            content(&json!({"html":"<p>x</p>","wait_until":wait}))
                .unwrap()
                .1,
            wait
        );
    }
    for args in [
        json!({}),
        json!({"html":null}),
        json!({"html":"x","wait_until":false}),
        json!({"html":"x","wait_until":"commit"}),
        json!({"html":"x".repeat(crate::retained::MAX_HTML+1)}),
    ] {
        assert!(content(&args).is_err(), "{args:?}");
    }
    assert!(content(&json!({"html":"x".repeat(crate::retained::MAX_HTML)})).is_ok());
}

#[test]
fn asset_inputs_cover_defaults_types_and_boundaries() {
    let default = asset_request(&json!({})).unwrap();
    assert!(default.refs.is_empty());
    assert!(default.canvases);
    assert!(!default.decoded);
    assert!(asset_request(&json!({"decoded":true})).unwrap().decoded);
    let supplied = asset_request(&json!({"refs":["/x"],"canvases":false})).unwrap();
    assert_eq!(supplied.refs, ["/x"]);
    assert!(!supplied.canvases);
    assert!(asset_request(&json!({"refs":vec!["x";60]})).is_ok());
    assert!(asset_request(&json!({"refs":["x".repeat(8192)]})).is_ok());
    for args in [
        json!({"refs":null}),
        json!({"refs":vec!["x";61]}),
        json!({"refs":[false]}),
        json!({"refs":[""]}),
        json!({"refs":["x".repeat(8193)]}),
        json!({"canvases":1}),
        json!({"decoded":"true"}),
    ] {
        assert!(asset_request(&args).is_err(), "{args:?}");
    }
    assert!(handles("set_content"));
    assert!(handles("capture_assets"));
    assert!(!handles("screenshot"));
}

#[test]
fn scale_matches_native_rounding_and_enforces_physical_budget() {
    assert_eq!(device_scale(&json!({})).unwrap(), 1.0);
    for scale in [0.25, 1.0, 1.5, 2.0] {
        assert_eq!(device_scale(&json!({"deviceScale":scale})).unwrap(), scale);
    }
    for scale in [
        json!(null),
        json!("2"),
        json!(0),
        json!(-1),
        json!(f64::MAX),
        json!(1e-300),
    ] {
        assert!(device_scale(&json!({"deviceScale":scale})).is_err());
    }
    assert_eq!(pixel_size(3, 5, 1.5).unwrap(), [5, 8]);
    assert_eq!(pixel_size(16384, 16384, 1.0).unwrap(), [16384, 16384]);
    for (width, height, scale) in [
        (0, 1, 1.0),
        (1, 0, 1.0),
        (1, 1, 0.1),
        (u32::MAX, 1, 2.0),
        (1, u32::MAX, 2.0),
        (1, 1, f64::INFINITY),
        (1, u32::MAX, f64::MAX / 2.0),
        (1, 1, f64::NAN),
        (16385, 16384, 1.0),
    ] {
        assert!(
            pixel_size(width, height, scale).is_err(),
            "{width}x{height}@{scale}"
        );
    }
}

#[test]
fn native_response_and_exact_canvas_limits_are_real_errors() {
    assert_eq!(bounded_json("{}").unwrap(), json!({}));
    assert!(bounded_json("invalid").is_err());
    assert!(bounded_json(&" ".repeat(MAX_RESPONSE_BYTES + 1)).is_err());
    assert!(ensure_response_size(&json!("x".repeat(MAX_RESPONSE_BYTES - 2))).is_ok());
    assert!(ensure_response_size(&json!("x".repeat(MAX_RESPONSE_BYTES - 1))).is_err());
    assert!(encode_canvases("invalid").is_err());
    assert!(encode_canvases("{}").is_err());
    for (width, height, rgba) in [
        (0, 1, Vec::<u8>::new()),
        (1, 0, Vec::<u8>::new()),
        (1024, 1025, Vec::<u8>::new()),
        (1, 1, Vec::<u8>::new()),
        (u32::MAX, u32::MAX, Vec::<u8>::new()),
    ] {
        let source = json!({"canvases":[{"index":0,"width":width,"height":height,"rgba":rgba}],"zeroSizedCanvases":[]});
        assert!(encode_canvases(&source.to_string()).is_err());
    }
    let source = json!({"canvases":[{"index":0,"width":1,"height":1,"rgba":[0,0,0,256]}],"zeroSizedCanvases":[]});
    assert!(encode_canvases(&source.to_string()).is_err());
    assert!(
        encode_canvases(&json!({"canvases":[],"zeroSizedCanvases":vec![0;257]}).to_string())
            .is_err()
    );
    assert!(
        encode_canvases(&json!({"canvases":[],"zeroSizedCanvases":vec![0;256]}).to_string())
            .is_ok()
    );
}

#[test]
fn exact_rgba_assets_encode_pixels_and_zero_sizes_without_replay() {
    let source = json!({"canvases":[{"index":0,"width":2,"height":1,"rgba":[255,0,0,255,255,0,0,255]},{"index":3,"width":1,"height":1,"rgba":[0,0,0,0]}],"zeroSizedCanvases":[1,2]});
    let (canvases, zero_sized) = encode_canvases(&source.to_string()).unwrap();
    assert_eq!(zero_sized, json!([1, 2]));
    assert_eq!(canvases.as_array().unwrap().len(), 2);
    let bytes = STANDARD
        .decode(canvases[0]["base64"].as_str().unwrap())
        .unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&bytes).unwrap();
    assert_eq!((image.width, image.height), (2, 1));
    assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
    let blank = STANDARD
        .decode(canvases[1]["base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        turbo_dom_layout::image::decode_png_rgba(&blank)
            .unwrap()
            .rgba[3],
        0
    );
    assert_eq!(
        encode_canvases("{\"canvases\":[],\"zeroSizedCanvases\":[]}").unwrap(),
        (json!([]), json!([]))
    );
    assert!(encode_exact_png(&ExactCanvas {
        index: 0,
        width: 0,
        height: 1,
        rgba: vec![]
    })
    .is_err());
    assert!(encode_exact_png(&ExactCanvas {
        index: 0,
        width: 1,
        height: 1,
        rgba: vec![]
    })
    .is_err());
}

#[test]
fn capture_schemas_publish_bounds_and_scale() {
    let mut list = vec![
        json!({"name":"unrelated"}),
        json!({"name":"screenshot","inputSchema":{"properties":{}}}),
    ];
    schemas(&mut list);
    assert_eq!(list.len(), 4);
    assert_eq!(
        list[1]["inputSchema"]["properties"]["deviceScale"]["default"],
        1
    );
    assert_eq!(list[2]["name"], "set_content");
    assert_eq!(list[2]["inputSchema"]["required"], json!(["html"]));
    assert_eq!(list[3]["name"], "capture_assets");
    assert_eq!(list[3]["inputSchema"]["properties"]["refs"]["maxItems"], 60);
    assert_eq!(list[3]["inputSchema"]["additionalProperties"], false);
}

async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_content_lifecycle_uses_real_native_pixels_and_preserves_window() {
    let mut session = Session::new();
    for name in ["set_content", "capture_assets"] {
        assert!(crate::call_tool(&mut session, name, &json!({"html":""}))
            .await
            .unwrap_err()
            .contains("retained Page"));
    }
    let opened=tool(&mut session,"create_page",json!({"url":"https://capture.test/","html":"<button id=old>Old</button><script>window.kept=41</script>"})).await;
    let snapshot = tool(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = snapshot["controls"][0]["ref"].clone();
    let changed=tool(&mut session,"set_content",json!({"html":"<style>html,body{margin:0}</style><canvas width=2 height=1></canvas><script>window.kept++;let c=document.querySelector('canvas').getContext('2d');c.putImageData(new ImageData(new Uint8ClampedArray([255,0,0,255,255,0,0,255]),2),0,0)</script>"})).await;
    assert_eq!(changed["target"], opened["target"]);
    assert!(changed.get("cookies").is_none());
    assert!(changed.get("_canvas_frames").is_none());
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.kept"})).await,
        42
    );
    assert!(
        crate::call_tool(&mut session, "click", &json!({"ref":reference}))
            .await
            .is_err()
    );
    let assets = tool(
        &mut session,
        "capture_assets",
        json!({"refs":["/not-loaded"]}),
    )
    .await;
    assert_eq!(assets["images"], json!({}));
    assert_eq!(assets["imageEncoding"], "base64-original-resource");
    let bytes = STANDARD
        .decode(assets["canvases"][0]["base64"].as_str().unwrap())
        .unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&bytes).unwrap();
    assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
    let no_canvas = tool(&mut session, "capture_assets", json!({"canvases":false})).await;
    assert!(no_canvas.get("canvases").is_none());
    tool(&mut session,"evaluate",json!({"script":"Document.prototype.querySelectorAll=()=>{throw Error('guest query')};HTMLCanvasElement.prototype.getContext=()=>{throw Error('guest canvas')};JSON.stringify=()=>{throw Error('guest JSON')};0"})).await;
    assert_eq!(
        tool(&mut session, "capture_assets", json!({})).await["canvases"],
        assets["canvases"]
    );
    tool(&mut session, "close_session", json!({})).await;
    assert!(crate::call_tool(&mut session, "capture_assets", &json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scaled_png_and_svg_report_actual_dimensions_and_keep_css_geometry() {
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"html":"<style>html,body{margin:0;background:red}</style><div style='height:5px;width:3px'></div>"})).await;
    for format in ["png", "svg"] {
        let shot=tool(&mut session,"screenshot",json!({"format":format,"width":3,"height":5,"deviceScale":1.5,"external_css":false,"images":false,"fonts":false})).await;
        assert_eq!(shot["width"], 5);
        assert_eq!(shot["height"], 8);
        if format == "png" {
            let bytes = STANDARD.decode(shot["base64"].as_str().unwrap()).unwrap();
            let image = turbo_dom_layout::image::decode_png_rgba(&bytes).unwrap();
            assert_eq!((image.width, image.height), (5, 8));
            assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        } else {
            let svg = shot["svg"].as_str().unwrap();
            assert!(svg.contains("width=\"5\""));
            assert!(svg.contains("height=\"8\""));
        }
    }
    let full=tool(&mut session,"screenshot",json!({"width":3,"height":2,"deviceScale":2,"full_page":true,"external_css":false,"images":false,"fonts":false})).await;
    assert_eq!(full["width"], 6);
    assert!(full["height"].as_u64().unwrap() >= 10);
    assert!(crate::call_tool(
        &mut session,
        "screenshot",
        &json!({"width":10000,"height":10000,"deviceScale":2})
    )
    .await
    .unwrap_err()
    .contains("scaled surface"));
    assert!(
        crate::call_tool(&mut session, "screenshot", &json!({"deviceScale":"2"}))
            .await
            .is_err()
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn asset_capture_returns_resident_bytes_without_fetch_and_retires_on_content_change() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const PNG: &str="iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=";
    // Header-admitted resident with valid PNG framing but invalid zlib pixels.
    const BROKEN_PNG: &str="iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVQAnGP4z8DwH4YZkDkAm34L9fAUONEAAAAASUVORK5CYII=";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            observed.fetch_add(1, Ordering::Relaxed);
            let mut input = vec![0; 8192];
            let read = socket.read(&mut input).await.unwrap();
            let png = if String::from_utf8_lossy(&input[..read]).contains("/bad.png") {
                STANDARD.decode(BROKEN_PNG).unwrap()
            } else {
                STANDARD.decode(PNG).unwrap()
            };
            let head=format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",png.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&png).await.unwrap();
        }
    });
    let mut session = Session::new();
    tool(
        &mut session,
        "create_page",
        json!({"url":base,"html":"<img src=/image.png>"}),
    )
    .await;
    let count = requests.load(Ordering::Relaxed);
    assert!(count >= 1);
    let result = tool(
        &mut session,
        "capture_assets",
        json!({"refs":["/image.png"],"canvases":false}),
    )
    .await;
    assert_eq!(result["images"]["/image.png"], PNG);
    assert_eq!(requests.load(Ordering::Relaxed), count);
    let decoded = tool(&mut session,"capture_assets",json!({"refs":["/image.png","/image.png",format!("{base}/image.png")],"canvases":false,"decoded":true})).await;
    assert_eq!(decoded["imageEncoding"], "base64-decoded-png");
    assert_eq!(decoded["images"].as_object().unwrap().len(), 2);
    assert_ne!(decoded["generation"], result["generation"]);
    let pixels = STANDARD
        .decode(decoded["images"]["/image.png"].as_str().unwrap())
        .unwrap();
    let pixels = turbo_dom_layout::image::decode_png_rgba(&pixels).unwrap();
    assert_eq!((pixels.width, pixels.height), (3, 2));
    assert_eq!(&pixels.rgba[..4], &[255, 0, 0, 255]);
    assert_eq!(requests.load(Ordering::Relaxed), count);
    tool(
        &mut session,
        "set_content",
        json!({"html":"<p>New content</p>","wait_until":"domcontentloaded"}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "capture_assets",
            json!({"refs":["/image.png"],"canvases":false})
        )
        .await["images"],
        json!({})
    );
    assert_eq!(requests.load(Ordering::Relaxed), count);
    tool(
        &mut session,
        "set_content",
        json!({"html":"<img src=/bad.png>"}),
    )
    .await;
    let after_bad = requests.load(Ordering::Relaxed);
    let raw = tool(
        &mut session,
        "capture_assets",
        json!({"refs":["/bad.png"],"canvases":false}),
    )
    .await;
    assert_eq!(
        STANDARD
            .decode(raw["images"]["/bad.png"].as_str().unwrap())
            .unwrap(),
        STANDARD.decode(BROKEN_PNG).unwrap()
    );
    let error = crate::call_tool(
        &mut session,
        "capture_assets",
        &json!({"refs":["/bad.png"],"canvases":false,"decoded":true}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("cannot be decoded into real RGBA pixels"),
        "{error}"
    );
    assert_eq!(requests.load(Ordering::Relaxed), after_bad);
    tool(&mut session, "close_session", json!({})).await;
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_capture_honors_target_frame_generation_errors_and_timeout() {
    let mut session = Session::new();
    let root=tool(&mut session,"create_page",json!({"url":"https://capture.test/","html":"<p>Root</p><iframe srcdoc='<p>Child</p>'></iframe>"})).await;
    let targets = tool(&mut session, "list_targets", json!({})).await;
    let frame = targets["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    for name in ["set_content", "capture_assets"] {
        for args in [
            json!({"html":"wrong","target":"unknown"}),
            json!({"html":"wrong","frame":frame}),
            json!({"html":"wrong","document_generation":u64::MAX}),
        ] {
            assert!(
                crate::call_tool(&mut session, name, &args).await.is_err(),
                "{name} {args}"
            );
        }
    }
    tool(
        &mut session,
        "evaluate",
        json!({"script":"window.open('about:blank');0"}),
    )
    .await;
    let targets = tool(&mut session, "list_targets", json!({})).await;
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["id"] != root["target"])
        .unwrap()["id"]
        .clone();
    tool(
        &mut session,
        "set_content",
        json!({"target":popup,"html":"<p>Popup</p>","wait_until":"networkidle"}),
    )
    .await;
    assert_eq!(
        tool(&mut session, "text_content", json!({"selector":"p"})).await,
        "Root"
    );
    assert_eq!(
        tool(
            &mut session,
            "text_content",
            json!({"target":popup,"selector":"p"})
        )
        .await,
        "Popup"
    );
    let error = crate::call_tool(
        &mut session,
        "set_content",
        &json!({"target":popup,"html":"<script>while(true){}</script>","timeout_ms":30}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("timeout") || error.contains("budget"),
        "{error}"
    );
    tool(
        &mut session,
        "set_content",
        json!({"target":popup,"html":"<p>Recovered</p>"}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "text_content",
            json!({"target":popup,"selector":"p"})
        )
        .await,
        "Recovered"
    );
    tool(&mut session, "close_target", json!({"id":popup})).await;
    assert!(
        crate::call_tool(&mut session, "capture_assets", &json!({"target":popup}))
            .await
            .is_err()
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[test]
fn canvas_source_and_incremental_encoded_output_are_bounded() {
    let source = " ".repeat(MAX_RESPONSE_BYTES + 1);
    assert!(encode_canvases(&source)
        .unwrap_err()
        .contains("before parsing"));
    assert!(encode_canvases_with_budget("{\"canvases\":[],\"zeroSizedCanvases\":[]}", 63).is_err());
    let mut budget = 4;
    charge_bytes(&mut budget, 4).unwrap();
    assert_eq!(budget, 0);
    assert!(charge_bytes(&mut budget, 1).is_err());
    let frame = json!({"index":0,"width":1,"height":1,"rgba":[0,0,0,0]});
    let source = json!({"canvases":[frame],"zeroSizedCanvases":[]}).to_string();
    assert!(encode_canvases_with_budget(&source, 65).is_err());
    let (one, _) = encode_canvases(&source).unwrap();
    let cost = one[0].to_string().len() + 1;
    assert!(encode_canvases_with_budget(&source, 64 + cost).is_ok());
    assert!(encode_canvases_with_budget(&source, 64 + cost - 1).is_err());
    let two = json!({"canvases":[frame,frame],"zeroSizedCanvases":[]}).to_string();
    assert!(encode_canvases_with_budget(&two, 64 + cost).is_err());
    let zero = json!({"canvases":[],"zeroSizedCanvases":[0]}).to_string();
    assert!(encode_canvases_with_budget(&zero, 64).is_err());
    assert!(encode_canvases_with_budget(&zero, 66).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_clip_and_shadow_draws_reject_exact_asset_export_then_upload_recovers() {
    let mut session = Session::new();
    tool(
        &mut session,
        "create_page",
        json!({"html":"<canvas width=2 height=1></canvas>"}),
    )
    .await;
    assert_eq!(
        tool(&mut session, "capture_assets", json!({})).await["canvases"],
        json!([])
    );
    tool(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('canvas').getContext('2d');0"}),
    )
    .await;
    let blank = tool(&mut session, "capture_assets", json!({})).await;
    let bytes = STANDARD
        .decode(blank["canvases"][0]["base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        turbo_dom_layout::image::decode_png_rgba(&bytes)
            .unwrap()
            .rgba,
        vec![0; 8]
    );
    tool(&mut session,"evaluate",json!({"script":"(()=>{const c=document.querySelector('canvas').getContext('2d');c.fillStyle='red';c.fillRect(0,0,2,1);return 0})()"})).await;
    let filled = tool(&mut session, "capture_assets", json!({})).await;
    let bytes = STANDARD
        .decode(filled["canvases"][0]["base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        turbo_dom_layout::image::decode_png_rgba(&bytes)
            .unwrap()
            .rgba,
        [255, 0, 0, 255, 255, 0, 0, 255]
    );
    for source in [
        "(()=>{const c=document.querySelector('canvas').getContext('2d');c.rect(0,0,1,1);c.clip();c.fillStyle='red';c.fillRect(0,0,2,1);return 0})()",
        "(()=>{const c=document.querySelector('canvas').getContext('2d');c.shadowColor='red';c.shadowBlur=1;c.fillRect(0,0,1,1);return 0})()",
    ] {
        tool(&mut session,"set_content",json!({"html":"<canvas width=2 height=1></canvas>"})).await;
        tool(&mut session,"evaluate",json!({"script":source})).await;
        let error=crate::call_tool(&mut session,"capture_assets",&json!({})).await.unwrap_err();
        assert!(error.contains("Unsupported exact canvas asset readback"),"{error}");
    }
    tool(
        &mut session,
        "set_content",
        json!({"html":"<canvas width=2 height=1></canvas>"}),
    )
    .await;
    tool(&mut session,"evaluate",json!({"script":"(()=>{const c=document.querySelector('canvas').getContext('2d');c.putImageData(new ImageData(new Uint8ClampedArray([255,0,0,255,0,0,0,0]),2),0,0);return 0})()"})).await;
    let result = tool(&mut session, "capture_assets", json!({})).await;
    let bytes = STANDARD
        .decode(result["canvases"][0]["base64"].as_str().unwrap())
        .unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&bytes).unwrap();
    assert_eq!(image.rgba, [255, 0, 0, 255, 0, 0, 0, 0]);
    tool(&mut session,"set_content",json!({"html":"<canvas width=1024 height=1025></canvas><script>document.querySelector('canvas').getContext('2d')</script>"})).await;
    assert!(crate::call_tool(&mut session, "capture_assets", &json!({}))
        .await
        .unwrap_err()
        .contains("4 MiB"));
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_canvas_asset_readback_refuses_tainted_image_and_recovers_after_replacement() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const PNG: &str="iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut input = vec![0; 8192];
            let _ = socket.read(&mut input).await;
            let png = STANDARD.decode(PNG).unwrap();
            let head=format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",png.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&png).await.unwrap();
        }
    });
    let mut session = Session::new();
    let html = format!("<img src='http://{address}/image.png'><canvas width=3 height=2></canvas>");
    tool(
        &mut session,
        "create_page",
        json!({"url":format!("http://localhost:{}/",address.port()),"html":html}),
    )
    .await;
    tool(&mut session,"evaluate",json!({"script":"document.querySelector('canvas').getContext('2d').drawImage(document.querySelector('img'),0,0);0"})).await;
    let error = crate::call_tool(&mut session, "capture_assets", &json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("tainted or unproved"), "{error}");
    tool(&mut session,"set_content",json!({"html":"<canvas width=1 height=1></canvas><script>document.querySelector('canvas').getContext('2d')</script>"})).await;
    assert_eq!(
        tool(&mut session, "capture_assets", json!({})).await["canvases"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    tool(&mut session, "close_session", json!({})).await;
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_queued_asset_capture_leaves_no_retained_pixels_or_poisoned_command_flag() {
    use crate::retained::{Address, LiveCommand};
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"html":"<canvas width=1 height=1></canvas><script>document.querySelector('canvas').getContext('2d').fillRect(0,0,1,1)</script>"})).await;
    let before = tool(&mut session, "capture_assets", json!({})).await["canvases"].clone();
    {
        let actor = session.live.as_ref().unwrap();
        let busy = actor.command(
            Address::default(),
            LiveCommand::Eval("new Promise(resolve=>setTimeout(()=>resolve(1),100))".into()),
            1000,
        );
        let cancel = async {
            let pending = actor.command(
                Address::default(),
                LiveCommand::CaptureAssets(AssetRequest {
                    refs: Vec::new(),
                    canvases: true,
                    decoded: false,
                }),
                1000,
            );
            tokio::select! {
                _=pending=>panic!("queued capture ran before cancellation"),
                _=tokio::time::sleep(std::time::Duration::from_millis(5))=>{},
            }
        };
        let (result, ()) = tokio::join!(busy, cancel);
        assert_eq!(result.unwrap(), json!(1));
    }
    assert_eq!(
        tool(&mut session, "capture_assets", json!({})).await["canvases"],
        before
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[test]
fn native_image_queries_reserve_response_metadata_before_payload_encoding() {
    let mut native = json!({"generation":"1:2","images":{}});
    let native_size = native.to_string().len();
    native["imageEncoding"] = json!("base64-original-resource");
    assert_eq!(native.to_string().len() - native_size, IMAGE_METADATA_BYTES);
    let request = asset_request(&json!({"refs":["/same","/same"],"canvases":false})).unwrap();
    let query: Value = serde_json::from_str(&image_query(&request)).unwrap();
    assert_eq!(query["refs"], json!(["/same", "/same"]));
    assert_eq!(query["maxBytes"], MAX_RESPONSE_BYTES - IMAGE_METADATA_BYTES);
    let request = asset_request(&json!({})).unwrap();
    let query: Value = serde_json::from_str(&image_query(&request)).unwrap();
    native["canvases"] = json!([]);
    native["zeroSizedCanvases"] = json!([]);
    assert!(
        query["maxBytes"].as_u64().unwrap() as usize + native.to_string().len() - native_size
            <= MAX_RESPONSE_BYTES
    );
}
fn large_resident_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("padding".into(), "x".repeat(6 * 1024 * 1024))
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 0, 0, 255]).unwrap();
        writer.finish().unwrap();
    }
    assert!(bytes.len() > 6 * 1024 * 1024);
    assert!(bytes.len() < 8 * 1024 * 1024);
    bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_resident_images_dedupe_refs_and_preflight_redirect_aliases() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let payload = Arc::new(large_resident_png());
    let served = payload.clone();
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = Vec::new();
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let mut chunk = [0; 1024];
                let size = socket.read(&mut chunk).await.unwrap();
                if size == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..size]);
                assert!(request.len() <= 8192);
            }
            observed.fetch_add(1, Ordering::Relaxed);
            if request.starts_with(b"GET /alias ") {
                socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /image.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            } else if request.starts_with(b"GET /image.png ") {
                let header=format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",served.len());
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&served).await.unwrap();
            } else {
                socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
            }
        }
    });
    let mut session = Session::new();
    tool(
        &mut session,
        "create_page",
        json!({"url":base,"html":"<img src='/alias'>","timeout_ms":30000}),
    )
    .await;
    tool(
        &mut session,
        "wait_for_load_state",
        json!({"state":"networkidle","timeout_ms":30000}),
    )
    .await;
    let before = requests.load(Ordering::Relaxed);
    let first = tool(
        &mut session,
        "capture_assets",
        json!({"refs":["/alias"],"canvases":false,"timeout_ms":30000}),
    )
    .await;
    let original = STANDARD
        .decode(first["images"]["/alias"].as_str().unwrap())
        .unwrap();
    assert_eq!(original.as_slice(), payload.as_slice());
    let duplicate = tool(
        &mut session,
        "capture_assets",
        json!({"refs":vec!["/alias";60],"canvases":false,"timeout_ms":30000}),
    )
    .await;
    assert_eq!(duplicate["images"].as_object().unwrap().len(), 1);
    assert_eq!(duplicate["images"], first["images"]);
    let final_url = format!("{base}/image.png");
    let error = crate::call_tool(
        &mut session,
        "capture_assets",
        &json!({"refs":["/alias",final_url],"canvases":false,"timeout_ms":30000}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("maxBytes before base64 encoding"), "{error}");
    assert_eq!(requests.load(Ordering::Relaxed), before);
    let recovered = tool(
        &mut session,
        "capture_assets",
        json!({"refs":[final_url],"canvases":false,"timeout_ms":30000}),
    )
    .await;
    assert_eq!(recovered["images"][&final_url], first["images"]["/alias"]);
    assert_eq!(requests.load(Ordering::Relaxed), before);
    tool(&mut session, "close_session", json!({})).await;
    server.abort();
}

#[test]
fn nonfinite_scale_cannot_cross_the_json_number_boundary() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(serde_json::Number::from_f64(value).is_none());
        let args = json!({"deviceScale":value});
        assert_eq!(args["deviceScale"], Value::Null);
        assert_eq!(
            device_scale(&args).unwrap_err(),
            "deviceScale must be a number"
        );
    }
    for source in [
        r#"{"deviceScale":NaN}"#,
        r#"{"deviceScale":Infinity}"#,
        r#"{"deviceScale":-Infinity}"#,
    ] {
        assert!(serde_json::from_str::<Value>(source).is_err());
    }
}

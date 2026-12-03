//! MCP retains owned native canvas pixels after its one-shot live session closes.
use super::*;

const HTML: &str = "<!doctype html><style>html,body{margin:0;background:blue}canvas{display:block}</style><canvas width=2 height=1></canvas>";

fn loaded() -> Session {
    let mut session = Session::new();
    session.load("https://canvas.test/", HTML);
    session
}

async fn capture(session: &mut Session, snapshot: Option<usize>) -> Value {
    capture_at_width(session, snapshot, 4).await
}

async fn capture_at_width(session: &mut Session, snapshot: Option<usize>, width: u32) -> Value {
    let mut args =
        json!({"width":width,"height":3,"images":false,"external_css":false,"fonts":false});
    if let Some(index) = snapshot {
        args["snapshot"] = json!(index);
    }
    session.screenshot(&args).await.unwrap()
}

fn pixel(shot: &Value, x: u32) -> [u8; 3] {
    let png = BASE64.decode(shot["base64"].as_str().unwrap()).unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&png).unwrap();
    let at = (x * 4) as usize;
    [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
}

async fn paint_red(session: &mut Session) {
    session.inject_js("document.querySelector('canvas').getContext('2d').putImageData(new ImageData(new Uint8ClampedArray([255,0,0,255,255,0,0,255]),2),0,0);").await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_retains_uploads_across_captures_and_partial_live_updates() {
    let mut session = loaded();
    paint_red(&mut session).await;
    let first = capture(&mut session, None).await;
    assert_eq!(pixel(&first, 0), [255, 0, 0]);
    assert_eq!(pixel(&first, 1), [255, 0, 0]);
    assert_eq!(capture(&mut session, None).await["base64"], first["base64"]);
    session.inject_js("const c=document.querySelector('canvas').getContext('2d');const previous=c.getImageData(0,0,2,1).data;if(previous[0]!==255||previous[3]!==255)throw Error('previous pixels were lost');c.putImageData(new ImageData(new Uint8ClampedArray([0,255,0,255]),1),1,0);").await.unwrap();
    let changed = capture(&mut session, None).await;
    assert_eq!(pixel(&changed, 0), [255, 0, 0]);
    assert_eq!(pixel(&changed, 1), [0, 255, 0]);
    let old = capture(&mut session, Some(0)).await;
    assert_eq!(pixel(&old, 1), [255, 0, 0], "history owns its prior pixels");
    let svg = session.screenshot(&json!({"format":"svg","width":4,"height":3,"images":false,"external_css":false,"fonts":false})).await.unwrap();
    assert!(svg["svg"].as_str().unwrap().contains("image/png;base64,"));
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_new_documents_and_failed_renders_never_reuse_old_canvas_indexes() {
    let mut session = loaded();
    paint_red(&mut session).await;
    session.load("https://canvas.test/next", HTML);
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
    paint_red(&mut session).await;
    let error = session
        .inject_js("throw new Error('authored render failure')")
        .await
        .unwrap_err();
    assert!(error.contains("authored render failure"), "{error}");
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
    paint_red(&mut session).await;
    session.mode = "no-js".into();
    assert!(session
        .fetch_into("http://127.0.0.1:1/", None, None)
        .await
        .is_err());
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_canvas_snapshot_ignores_authored_query_context_and_json_hooks() {
    let mut session = loaded();
    session.inject_js("const canvas=document.querySelector('canvas');canvas.getContext('2d').fillStyle='red';canvas.getContext('2d').fillRect(0,0,2,1);canvas.getContext=()=>{throw Error('authored getContext');};Document.prototype.querySelectorAll=()=>{throw Error('authored query');};Array.prototype.toJSON=()=>{throw Error('authored JSON hook');};Object.prototype.toJSON=()=>{throw Error('authored JSON hook');};").await.unwrap();
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [255, 0, 0]);
    assert_eq!(pixel(&capture(&mut session, None).await, 1), [255, 0, 0]);
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_restores_only_bitmap_pixels_into_a_fresh_default_context() {
    let mut session = Session::new();
    session.load(
        "https://canvas.test/state",
        &HTML.replace("width=2", "width=8"),
    );
    session.inject_js("const c=document.querySelector('canvas').getContext('2d');c.translate(5,0);c.fillStyle='red';c.fillRect(0,0,1,1);").await.unwrap();
    assert_eq!(
        pixel(&capture_at_width(&mut session, None, 10).await, 5),
        [255, 0, 0]
    );
    session
        .inject_js("document.querySelector('canvas').getContext('2d').fillRect(0,0,1,1);")
        .await
        .unwrap();
    let changed = capture_at_width(&mut session, None, 10).await;
    assert_eq!(
        pixel(&changed, 0),
        [0, 0, 0],
        "new context has default black paint and identity transform"
    );
    assert_eq!(
        pixel(&changed, 5),
        [255, 0, 0],
        "old translated pixels survive without their drawing state"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_translucent_bitmap_round_trips_are_stable_and_share_retained_storage() {
    let mut session = loaded();
    session.inject_js("const c=document.querySelector('canvas').getContext('2d');c.fillStyle='rgba(128,64,32,0.3)';c.fillRect(0,0,1,1);").await.unwrap();
    let before = capture(&mut session, None).await;
    let first = Arc::clone(&session.canvases);
    let raster::CanvasContent::Rgba { pixels, .. } = &first[&0] else {
        panic!("expected flattened pixels");
    };
    assert_eq!(pixels[3], 77);
    for _ in 0..4 {
        session.inject_js("const image=document.querySelector('canvas').getContext('2d').getImageData(0,0,2,1);if(image.data[3]!==77)throw Error('translucent pixels were lost');").await.unwrap();
        assert!(
            Arc::ptr_eq(&first, &session.canvases),
            "unchanged maps share their owned pixel buffers"
        );
        assert_eq!(
            capture(&mut session, None).await["base64"],
            before["base64"]
        );
    }
    assert_eq!(session.retained_canvas_bytes(&first).unwrap(), 8);
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_rejects_aggregate_offscreen_canvas_bytes_before_rasterization() {
    let mut session = Session::new();
    session.load("https://canvas.test/budget", "<style>canvas{position:absolute;left:10000px}</style><canvas width=4096 height=2049></canvas><canvas width=4096 height=2049></canvas>");
    let error = session.inject_js("for(const canvas of document.querySelectorAll('canvas'))canvas.getContext('2d').fillRect(0,0,1,1);").await.unwrap_err();
    assert!(
        error.contains("64 MiB RGBA budget before rasterization"),
        "{error}"
    );
    assert!(session.canvases.is_empty());
    assert!(session.canvas_history.is_empty());
}

#[test]
fn mcp_history_budget_counts_shared_buffers_once_and_rejects_new_pixels() {
    let mut full = raster::CanvasContents::new();
    full.insert(
        0,
        raster::CanvasContent::Rgba {
            width: 4096,
            height: 4096,
            pixels: vec![0; MAX_RETAINED_CANVAS_BYTES as usize],
        },
    );
    let full = Arc::new(full);
    let session = Session {
        canvases: Arc::clone(&full),
        canvas_history: vec![Arc::clone(&full); 3],
        ..Session::default()
    };
    assert_eq!(
        session.retained_canvas_bytes(&full).unwrap(),
        MAX_RETAINED_CANVAS_BYTES
    );
    let empty = session
        .retain_canvases(raster::CanvasContents::new(), &Arc::default())
        .unwrap();
    assert!(empty.is_empty());
    let mut next = raster::CanvasContents::new();
    next.insert(
        0,
        raster::CanvasContent::Rgba {
            width: 1,
            height: 1,
            pixels: vec![255, 0, 0, 255],
        },
    );
    let error = session.retain_canvases(next, &full).unwrap_err();
    assert!(error.contains("64 MiB retained RGBA budget"), "{error}");
    assert!(
        Arc::ptr_eq(&session.canvases, &full),
        "rejection does not evict existing snapshots"
    );
}

#[test]
fn mcp_rejects_dimension_overflow_before_any_raster_allocation() {
    let frames = BTreeMap::from([(
        0,
        CapturedCanvasFrame {
            width: u32::MAX,
            height: u32::MAX,
            ops: "[[\"fillRect\",[0,0,1,1]]]".to_owned(),
        },
    )]);
    assert!(check_canvas_frame_budget(&frames)
        .unwrap_err()
        .contains("overflow"));
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_zero_area_canvas_round_trips_without_invalid_image_data_seeds() {
    for (width, height) in [(0, 2), (2, 0)] {
        let mut session = Session::new();
        session.load("https://canvas.test/empty", &format!("<style>html,body{{margin:0;background:blue}}</style><canvas width={width} height={height}></canvas>"));
        session
            .inject_js("document.querySelector('canvas').getContext('2d').fillRect(0,0,1,1);")
            .await
            .unwrap();
        assert!(session.canvases.is_empty());
        session.inject_js("if(document.querySelector('canvas').toDataURL()!=='data:,')throw Error('zero-area bitmap changed');").await.unwrap();
        assert!(session.canvases.is_empty());
        assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn retained_canvas_screenshots_read_the_same_live_bitmap() {
    let mut session = Session::new();
    call_tool(&mut session,"create_page",&json!({"url":"https://canvas.test/live","html":"<style>html,body{margin:0;background:blue}canvas{display:block}</style><canvas width='2' height='1'></canvas><script>window.boots=(window.boots||0)+1;const ctx=document.querySelector('canvas').getContext('2d');ctx.fillStyle='red';ctx.fillRect(0,0,2,1)</script>"})).await.unwrap();
    let first = call_tool(
        &mut session,
        "screenshot",
        &json!({"width":4,"height":3,"images":false,"external_css":false,"fonts":false}),
    )
    .await
    .unwrap();
    assert_eq!(pixel(&first, 0), [255, 0, 0]);
    call_tool(
        &mut session,
        "eval_js",
        &json!({"script":"ctx.fillStyle='lime';ctx.fillRect(1,0,1,1);boots"}),
    )
    .await
    .unwrap();
    let second = call_tool(
        &mut session,
        "screenshot",
        &json!({"width":4,"height":3,"images":false,"external_css":false,"fonts":false}),
    )
    .await
    .unwrap();
    assert_eq!(pixel(&second, 0), [255, 0, 0]);
    assert_eq!(pixel(&second, 1), [0, 255, 0]);
    assert_eq!(pixel(&first, 1), [255, 0, 0]);
    assert_eq!(
        call_tool(&mut session, "eval_js", &json!({"script":"boots"}))
            .await
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "current_thread")]
async fn retained_canvas_popups_keep_owned_pixels_after_opener_close() {
    let mut session = Session::new();
    let root = call_tool(&mut session, "create_page", &json!({"html":HTML}))
        .await
        .unwrap();
    call_tool(&mut session,"eval_js",&json!({"script":"const ctx=document.querySelector('canvas').getContext('2d');ctx.fillStyle='red';ctx.fillRect(0,0,2,1);window.open('about:blank','paint');true"})).await.unwrap();
    let pages = call_tool(&mut session, "list_targets", &json!({}))
        .await
        .unwrap();
    let child = pages["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != root["target"])
        .unwrap()["id"]
        .clone();
    call_tool(&mut session,"eval_js",&json!({"target":child,"script":format!("document.documentElement.innerHTML={};const ctx=document.querySelector('canvas').getContext('2d');ctx.fillStyle='lime';ctx.fillRect(0,0,2,1);true",json!(HTML))})).await.unwrap();
    let args = json!({"width":4,"height":3,"images":false,"external_css":false,"fonts":false});
    let red = call_tool(&mut session, "screenshot", &args).await.unwrap();
    let mut green_args = args.clone();
    green_args["target"] = child.clone();
    let green = call_tool(&mut session, "screenshot", &green_args)
        .await
        .unwrap();
    assert_eq!(pixel(&red, 0), [255, 0, 0]);
    assert_eq!(pixel(&green, 0), [0, 255, 0]);
    call_tool(&mut session, "close_target", &json!({"id":root["target"]}))
        .await
        .unwrap();
    let retained = call_tool(&mut session, "screenshot", &green_args)
        .await
        .unwrap();
    assert_eq!(pixel(&retained, 1), [0, 255, 0]);
    assert!(!retained.to_string().contains("_canvas_frames"));
}

#[tokio::test(flavor = "current_thread")]
async fn retained_live_checked_state_paints_without_rewriting_guest_markup() {
    let mut session = Session::new();
    call_tool(&mut session,"create_page",&json!({"html":"<style>html,body{margin:0;background:white}</style><input type='checkbox' id='box'>"})).await.unwrap();
    let args = json!({"width":32,"height":32,"images":false,"external_css":false,"fonts":false});
    let before = call_tool(&mut session, "screenshot", &args).await.unwrap();
    call_tool(&mut session, "check", &json!({"selector":"#box"}))
        .await
        .unwrap();
    let after = call_tool(&mut session, "screenshot", &args).await.unwrap();
    assert_ne!(before["base64"], after["base64"]);
    assert_eq!(
        call_tool(&mut session, "is_checked", &json!({"selector":"#box"}))
            .await
            .unwrap(),
        true
    );
    assert_eq!(
        call_tool(
            &mut session,
            "eval_js",
            &json!({"script":"document.querySelector('input').hasAttribute('checked')"})
        )
        .await
        .unwrap(),
        false
    );
}

fn loaded_canvas_controls() -> Session {
    let mut session = Session::new();
    session.load(
        "https://canvas.test/controls",
        &format!("{HTML}<input id=field value=initial>"),
    );
    session
}

async fn semantic_snapshot(session: &mut Session) -> Value {
    call_tool(session, "snapshot", &json!({"view":"forms"}))
        .await
        .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_history_reads_keep_current_refs_and_never_restore_old_document_scope() {
    let mut session = loaded_canvas_controls();
    let initial = semantic_snapshot(&mut session).await;
    session.inject_js("const c=document.querySelector('canvas').getContext('2d');c.fillStyle='red';c.fillRect(0,0,2,1);document.querySelector('#field').setAttribute('value','red');").await.unwrap();
    let red = semantic_snapshot(&mut session).await;
    assert_eq!(
        red["scope"]["document_generation"].as_u64().unwrap(),
        initial["scope"]["document_generation"].as_u64().unwrap() + 1
    );
    assert_eq!(red["controls"][0]["value"], "red");
    let stale = call_tool(
        &mut session,
        "fill",
        &json!({"ref":initial["controls"][0]["ref"],"value":"wrong"}),
    )
    .await
    .unwrap_err();
    assert_eq!(stale, "stale snapshot reference: document scope changed");
    session.inject_js("const c=document.querySelector('canvas').getContext('2d');c.fillStyle='lime';c.fillRect(0,0,2,1);document.querySelector('#field').setAttribute('value','green');").await.unwrap();
    let green = semantic_snapshot(&mut session).await;
    assert_eq!(
        green["scope"]["document_generation"].as_u64().unwrap(),
        red["scope"]["document_generation"].as_u64().unwrap() + 1
    );
    assert_eq!(session.dom_history.len(), 2);
    assert_eq!(session.canvas_history.len(), 2);
    assert_eq!(pixel(&capture(&mut session, Some(0)).await, 0), [255, 0, 0]);
    assert_eq!(pixel(&capture(&mut session, Some(1)).await, 0), [0, 255, 0]);
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 255, 0]);
    let after_history_read = semantic_snapshot(&mut session).await;
    assert_eq!(after_history_read["scope"], green["scope"]);
    assert_eq!(after_history_read["controls"][0]["value"], "green");
    let diff = call_tool(
        &mut session,
        "snapshot_diff",
        &json!({"baseline":red["id"],"current":green["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(diff["changed"][0]["before"]["value"], "red");
    assert_eq!(diff["changed"][0]["after"]["value"], "green");
    call_tool(
        &mut session,
        "fill",
        &json!({"ref":green["controls"][0]["ref"],"value":"current ref works"}),
    )
    .await
    .unwrap();
    assert_eq!(
        call_tool(&mut session, "input_value", &json!({"selector":"#field"}))
            .await
            .unwrap(),
        "current ref works"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn failed_canvas_render_keeps_existing_semantic_refs_but_not_partial_pixels() {
    let mut session = loaded_canvas_controls();
    paint_red(&mut session).await;
    let before = semantic_snapshot(&mut session).await;
    let error = session.inject_js("document.querySelector('#field').setAttribute('value','discarded');document.querySelector('canvas').getContext('2d').fillRect(0,0,2,1);throw Error('discard this render');").await.unwrap_err();
    assert!(error.contains("discard this render"), "{error}");
    let after = semantic_snapshot(&mut session).await;
    assert_eq!(after["scope"], before["scope"]);
    assert_eq!(after["controls"][0]["value"], "initial");
    assert_eq!(session.dom_history.len(), 1);
    assert_eq!(session.canvas_history.len(), 1);
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
    assert_eq!(pixel(&capture(&mut session, Some(0)).await, 0), [255, 0, 0]);
    call_tool(
        &mut session,
        "fill",
        &json!({"ref":before["controls"][0]["ref"],"value":"accepted"}),
    )
    .await
    .unwrap();
    assert_eq!(
        call_tool(&mut session, "input_value", &json!({"selector":"#field"}))
            .await
            .unwrap(),
        "accepted"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn named_canvas_histories_and_semantic_generations_stay_with_their_owner() {
    let mut root = loaded_canvas_controls();
    let initial = semantic_snapshot(&mut root).await;
    for (name, color) in [("red", "red"), ("green", "lime")] {
        call_tool(&mut root, "session_create", &json!({"name":name}))
            .await
            .unwrap();
        root.named_sessions.get_mut(name).unwrap().load(
            "https://canvas.test/controls",
            &format!("{HTML}<input id=field value=initial>"),
        );
        call_tool(&mut root, "inject_js", &json!({"session_name":name,"script":format!("const c=document.querySelector('canvas').getContext('2d');c.fillStyle='{color}';c.fillRect(0,0,2,1);document.querySelector('#field').setAttribute('value','{name}');")})).await.unwrap();
    }
    let screenshot_args = json!({"snapshot":0,"width":4,"height":3,"images":false,"external_css":false,"fonts":false});
    for (name, expected) in [("red", [255, 0, 0]), ("green", [0, 255, 0])] {
        let mut args = screenshot_args.clone();
        args["session_name"] = json!(name);
        let shot = call_tool(&mut root, "screenshot", &args).await.unwrap();
        assert_eq!(pixel(&shot, 0), expected);
        let snapshot = call_tool(
            &mut root,
            "snapshot",
            &json!({"session_name":name,"view":"forms"}),
        )
        .await
        .unwrap();
        assert_eq!(snapshot["scope"]["document_generation"], 2);
        assert_eq!(snapshot["controls"][0]["value"], name);
    }
    assert_eq!(
        semantic_snapshot(&mut root).await["scope"],
        initial["scope"]
    );
    assert_eq!(pixel(&capture(&mut root, None).await, 0), [0, 0, 255]);
    assert!(root.dom_history.is_empty());
    assert!(root.canvas_history.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn failed_render_with_committed_navigation_retires_refs_and_records_empty_new_pixels() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/start", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
            let mut chunk = [0; 1024];
            let size = socket.read(&mut chunk).await.unwrap();
            assert!(size > 0);
            request.extend_from_slice(&chunk[..size]);
        }
        let html = format!("{HTML}<input id=field value=replaced>");
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        assert!(request.starts_with(b"GET /next?q=initial HTTP/1.1"));
    });
    let mut session = Session::new();
    session.load(
        &base,
        &format!("{HTML}<form action='/next'><input id=field name=q value=initial></form>"),
    );
    paint_red(&mut session).await;
    let before = semantic_snapshot(&mut session).await;
    let error = session.inject_js("document.querySelector('form').requestSubmit();throw Error('failed after native submission');").await.unwrap_err();
    assert!(error.contains("failed after native submission"), "{error}");
    tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    let after = semantic_snapshot(&mut session).await;
    assert_eq!(after["controls"][0]["value"], "replaced");
    assert_eq!(
        after["scope"]["document_generation"].as_u64().unwrap(),
        before["scope"]["document_generation"].as_u64().unwrap() + 1
    );
    assert!(session.url.ends_with("/next?q=initial"));
    assert_eq!(session.dom_history.len(), 2);
    assert_eq!(session.canvas_history.len(), 2);
    let stale = call_tool(
        &mut session,
        "fill",
        &json!({"ref":before["controls"][0]["ref"],"value":"wrong"}),
    )
    .await
    .unwrap_err();
    assert_eq!(stale, "stale snapshot reference: document scope changed");
    assert_eq!(pixel(&capture(&mut session, Some(0)).await, 0), [255, 0, 0]);
    assert_eq!(pixel(&capture(&mut session, Some(1)).await, 0), [0, 0, 255]);
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [0, 0, 255]);
}

#[tokio::test(flavor = "current_thread")]
async fn non_flattened_canvas_state_rejects_restore_before_guest_action() {
    let invalid = raster::CanvasContent::Ops("[]".into());
    assert!(canvas_seed(&invalid).unwrap_err().contains("flattened"));
    let canvases = raster::CanvasContents::from([(0, invalid)]);
    assert!(canvas_pixel_bytes(&canvases)
        .unwrap_err()
        .contains("flattened"));
    let mut session = loaded();
    session.canvases = Arc::new(canvases);
    let error = session
        .inject_js("document.cookie='shouldNotRun=1';")
        .await
        .unwrap_err();
    assert!(error.contains("flattened"), "{error}");
    assert!(!session.jar.storage_state().contains("shouldNotRun"));
    assert!(session.canvases.is_empty());
    paint_red(&mut session).await;
    assert_eq!(pixel(&capture(&mut session, None).await, 0), [255, 0, 0]);
}

#[tokio::test(flavor = "current_thread")]
async fn restore_never_seeds_an_already_navigated_native_document() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    initialize_render_hooks();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes[..count]).starts_with("GET /next "));
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{HTML}",HTML.len()).as_bytes()).await.unwrap();
    });
    let mut page = turbo_surf_render::PageSession::open(HTML, &base, "", "", 5000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.navigate_target(root, &format!("{base}next"), "push")
        .await
        .unwrap();
    assert!(page.navigation_snapshot().0 > 0);
    let old = raster::CanvasContents::from([(
        0,
        raster::CanvasContent::Rgba {
            width: 1,
            height: 1,
            pixels: vec![255, 0, 0, 255],
        },
    )]);
    Session::restore_canvases(&mut page, &old).unwrap();
    let alpha=page.read_target_engine(root,"return document.querySelector('canvas').getContext('2d').getImageData(0,0,1,1).data[3];").unwrap();
    assert_eq!(alpha, "0");
    page.close();
    server.await.unwrap();
}

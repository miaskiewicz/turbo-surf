use super::*;

fn image(pixel: [u8; 4]) -> DecodedScreenshot {
    DecodedScreenshot::new(1, 1, pixel.to_vec()).unwrap()
}
#[test]
fn published_delta_threshold_and_presentation_are_real_pixels() {
    let a = image([120, 90, 60, 255]);
    let b = image([121, 90, 60, 255]);
    let changed = compare(&a, &b, 0.0).unwrap();
    assert_eq!(changed.report["changed_pixels"], 1);
    assert_eq!(changed.report["mismatch_percent"], 100.0);
    assert_eq!(
        decode(&changed.png.unwrap()).unwrap().rgba(),
        [255, 0, 255, 255]
    );
    let same = compare(&a, &b, 1.0 / 255.0).unwrap();
    assert_eq!(same.report["changed_pixels"], 0);
    assert_eq!(
        decode(&same.png.unwrap()).unwrap().rgba(),
        [40, 30, 20, 255]
    );
    assert_eq!(
        compare(&a, &image([0, 0, 0, 0]), 1.0).unwrap().report["changed_pixels"],
        0
    );
    let wide = DecodedScreenshot::new(2, 1, vec![0; 8]).unwrap();
    let mismatched = compare(&a, &wide, 0.0).unwrap();
    assert_eq!(mismatched.report["comparable"], false);
    assert!(mismatched.png.is_none());
}
#[test]
fn parser_errors_and_bounds_have_no_fake_success() {
    assert_eq!(MAX_PIXELS, 16 * 1024 * 1024);
    assert_eq!(MAX_PNG, 16 * 1024 * 1024);
    let mut just_above = include_bytes!("fixtures/snapshot-red.png").to_vec();
    just_above[16..20].copy_from_slice(&4097u32.to_be_bytes());
    just_above[20..24].copy_from_slice(&4096u32.to_be_bytes());
    assert!(decode(&just_above).err().unwrap().contains("pixel bound"));

    assert!(handles("screenshot_diff"));
    assert!(handles("url_diff"));
    assert!(!handles("other"));
    assert_eq!(threshold(&json!({})).unwrap(), 0.0);
    assert_eq!(budget(&json!({})).unwrap(), 30000);
    for v in [json!(-0.1), json!(1.1), json!("0"), Value::Null] {
        assert!(threshold(&json!({"threshold":v})).is_err());
    }
    for v in [json!(0), json!(30001), json!(1.5), Value::Null] {
        assert!(budget(&json!({"timeout_ms":v})).is_err());
    }
    assert_eq!(budget(&json!({"timeout_ms":1})).unwrap(), 1);
    assert!(flag(&json!({"full_page":"no"}), "full_page").is_err());
    assert!(text(&json!({"selector":""}), "selector").is_err());
    assert!(validate(&json!({"wait_until":"bogus"})).is_err());
    assert!(validate(&json!({"selector":false})).is_err());
    assert!(validate(&json!({"wait_until":"networkidle","full_page":true})).is_ok());
    assert!(decode(b"bad").is_err());
    assert!(decode(&vec![0; MAX_PNG + 1]).is_err());
    let mut png = include_bytes!("fixtures/snapshot-red.png").to_vec();
    png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode(&png).is_err());
    assert!(region(&json!({"selector":"p"}), &json!({})).is_err());
    assert!(region(
        &json!({"selector":"p"}),
        &json!({"_diff_box":{"x":0,"y":0,"width":0,"height":1}})
    )
    .is_err());
    assert!(region(&json!({}), &json!({})).unwrap().is_none());
    let mut schemas_out = vec![];
    schemas(&mut schemas_out);
    assert_eq!(schemas_out.len(), 2);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_current_diff_preserves_owner_and_uses_selector_and_extent() {
    let mut s = Session::new();
    s.viewport = turbo_dom_raster::Viewport {
        width: 32,
        height: 32,
    };
    live(&mut s,"create_page",&json!({"html":"<style>body{margin:0}#tile{width:8px;height:8px;background:red}</style><div id=tile></div>"})).await.unwrap();
    let baseline = capture(&mut s, &json!({"selector":"#tile"})).await.unwrap();
    assert_eq!(baseline.width(), 8);
    let artifact = s
        .artifact_create(baseline.png().unwrap(), "baseline.png", "image/png")
        .unwrap();
    let old = s.url.clone();
    let result = run(
        &mut s,
        "screenshot_diff",
        &json!({"baseline":artifact.id,"selector":"#tile"}),
    )
    .await
    .unwrap();
    assert_eq!(result["changed_pixels"], 0);
    assert!(result["diff_image"]["id"].is_string());
    assert_eq!(s.url, old);
    assert!(run(
        &mut s,
        "screenshot_diff",
        &json!({"baseline":artifact.id,"selector":"#absent"})
    )
    .await
    .is_err());
    assert!(
        run(&mut s, "screenshot_diff", &json!({"baseline":"foreign"}))
            .await
            .is_err()
    );
    let wrong = s.artifact_create(vec![0], "bad.txt", "text/plain").unwrap();
    assert!(
        run(&mut s, "screenshot_diff", &json!({"baseline":wrong.id}))
            .await
            .is_err()
    );
    live(&mut s, "close_session", &json!({})).await.unwrap();
    assert!(
        run(&mut s, "screenshot_diff", &json!({"baseline":artifact.id}))
            .await
            .is_err()
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn url_pair_isolated_real_semantics_pixels_and_failures() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                let (name, color) = if request.starts_with("GET /b ") {
                    ("Beta", "blue")
                } else {
                    ("Alpha", "red")
                };
                let html = format!(
                    "<style>body{{margin:0;background:{color}}}</style><button>{name}</button>"
                );
                let reply=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",html.len());
                stream.write_all(reply.as_bytes()).await.unwrap();
            });
        }
    });
    let mut session = Session::new();
    session.load("https://untouched.test/", "<p>Keep</p>");
    session.viewport = turbo_dom_raster::Viewport {
        width: 32,
        height: 32,
    };
    let args = json!({"before_url":format!("http://{addr}/a"),"after_url":format!("http://{addr}/b"),"screenshot":true});
    let result = run(&mut session, "url_diff", &args).await.unwrap();
    assert!(!result["semantic"]["changed"].as_array().unwrap().is_empty());
    assert!(result["visual"]["changed_pixels"].as_u64().unwrap() > 0);
    assert_eq!(session.url, "https://untouched.test/");
    assert_eq!(session.back.len(), 0);
    assert!(session.live.is_none());
    let mut semantic = args.clone();
    semantic["screenshot"] = json!(false);
    assert!(run(&mut session, "url_diff", &semantic)
        .await
        .unwrap()
        .get("visual")
        .is_none());
    assert!(run(
        &mut session,
        "url_diff",
        &json!({"before_url":"file:///etc/passwd","after_url":"https://invalid.test"})
    )
    .await
    .is_err());
    assert!(run(
        &mut session,
        "url_diff",
        &json!({"before_url":"broken","after_url":"https://invalid.test"})
    )
    .await
    .is_err());
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deadlines_and_bad_projection_leave_no_artifacts_or_caller_state() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    let mut session = Session::new();
    session.load("https://keep.test/", "<p>Keep</p>");
    let args = json!({"before_url":format!("http://{addr}/pending"),"after_url":format!("http://{addr}/later"),"timeout_ms":50});
    assert!(run(&mut session, "url_diff", &args)
        .await
        .unwrap_err()
        .contains("deadline"));
    assert_eq!(session.url, "https://keep.test/");
    assert!(session.artifact_list().is_empty());
    assert!(session.live.is_none());
    let mut scoped = args.clone();
    scoped["target"] = json!("foreign");
    assert!(run(&mut session, "url_diff", &scoped)
        .await
        .unwrap_err()
        .contains("isolated"));
    let empty = Compared {
        report: json!({"comparable":false}),
        png: None,
    };
    assert_eq!(publish(&mut session, empty).unwrap()["comparable"], false);
    assert!(semantic(&json!({}), &json!({})).is_err());
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutable_linked_stylesheet_is_resident_not_refetched() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let served = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut bytes = [0; 8192];
            let _ = stream.read(&mut bytes).await;
            let body = if served.fetch_add(1, Ordering::SeqCst) == 0 {
                "body{margin:0;background:red}"
            } else {
                "body{margin:0;background:blue}"
            };
            let reply=format!("HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    let mut session = Session::new();
    session.viewport = turbo_dom_raster::Viewport {
        width: 8,
        height: 8,
    };
    live(
        &mut session,
        "create_page",
        &json!({"url":base,"html":"<link rel=stylesheet href='/mutable.css'><p>fixture</p>"}),
    )
    .await
    .unwrap();
    let first = capture(&mut session, &json!({})).await.unwrap();
    assert_eq!(&first.rgba()[..4], [255, 0, 0, 255]);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let baseline = session
        .artifact_create(first.png().unwrap(), "red.png", "image/png")
        .unwrap();
    let diff = run(
        &mut session,
        "screenshot_diff",
        &json!({"baseline":baseline.id}),
    )
    .await
    .unwrap();
    assert_eq!(diff["changed_pixels"], 0);
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "capture must never refetch mutable linked CSS"
    );
    live(&mut session,"evaluate",&json!({"script":"document.styleSheets[0].insertRule('body { background: blue }', 1);true"})).await.unwrap();
    let changed = run(
        &mut session,
        "screenshot_diff",
        &json!({"baseline":baseline.id}),
    )
    .await
    .unwrap();
    assert!(changed["changed_pixels"].as_u64().unwrap() > 0);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    live(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_images_and_web_fonts_are_not_refetched() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let registry = turbo_dom_layout::FontRegistry::new();
    let bytes = registry
        .select(&["sans-serif"], 400, false)
        .unwrap()
        .data()
        .to_vec();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let served = counts.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut req = [0; 8192];
            let n = stream.read(&mut req).await.unwrap();
            let request = String::from_utf8_lossy(&req[..n]);
            let (body, mime) = if request.starts_with("GET /font.ttf ") {
                served[1].fetch_add(1, Ordering::SeqCst);
                (bytes.as_slice(), "font/ttf")
            } else {
                let index = served[0].fetch_add(1, Ordering::SeqCst);
                (
                    if index == 0 {
                        &include_bytes!("fixtures/snapshot-red.png")[..]
                    } else {
                        &include_bytes!("fixtures/snapshot-blue.png")[..]
                    },
                    "image/png",
                )
            };
            let header=format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(body).await;
        }
    });
    let mut session = Session::new();
    session.viewport = turbo_dom_raster::Viewport {
        width: 64,
        height: 32,
    };
    let html="<style>@font-face{font-family:CaptureFace;src:url('/font.ttf')}body{margin:0}img{display:block;width:8px;height:8px}span{font-family:CaptureFace;font-size:16px}</style><img src='/image.png'><span>Test</span>";
    live(
        &mut session,
        "create_page",
        &json!({"url":base,"html":html}),
    )
    .await
    .unwrap();
    live(
        &mut session,
        "evaluate",
        &json!({"script":"document.fonts.load('16px CaptureFace').then(()=>true)"}),
    )
    .await
    .unwrap();
    let first = capture(&mut session, &json!({})).await.unwrap();
    assert_eq!(&first.rgba()[..4], [255, 0, 0, 255]);
    assert_eq!(counts[0].load(Ordering::SeqCst), 1);
    assert_eq!(counts[1].load(Ordering::SeqCst), 1);
    let second = capture(&mut session, &json!({})).await.unwrap();
    assert_eq!(first.rgba(), second.rgba());
    assert_eq!(counts[0].load(Ordering::SeqCst), 1);
    assert_eq!(counts[1].load(Ordering::SeqCst), 1);
    live(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_capture_and_request_limits_preserve_the_live_owner() {
    for (html, expected) in [
        ("<div style='container-type:inline-size'><p>Ready</p></div><style>@container (min-width:1px){p{color:red}}</style>", "container-scoped"),
        ("<div id=host></div><script>host.attachShadow({mode:'open'}).innerHTML='<p>Shadow</p>'</script>", "shadow-scoped"),
    ] {
        let mut session = Session::new();
        live(&mut session,"create_page",&json!({"html":html})).await.unwrap();
        let error = capture(&mut session,&json!({})).await.unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(session.live.is_some());
        live(&mut session,"close_session",&json!({})).await.unwrap();
    }
    let mut session = Session::new();
    let opened = live(
        &mut session,
        "create_page",
        &json!({"html":"<p>Root</p><iframe srcdoc='<p>Child</p>'></iframe>"}),
    )
    .await
    .unwrap();
    let baseline = session
        .artifact_create(
            image([255, 0, 0, 255]).png().unwrap(),
            "baseline.png",
            "image/png",
        )
        .unwrap();
    for (args, expected) in [
        (
            json!({"baseline":baseline.id,"extra":"x".repeat(65537)}),
            "64 KiB",
        ),
        (
            json!({"baseline":baseline.id,"selector":"x".repeat(8193)}),
            "8192",
        ),
    ] {
        assert!(run(&mut session, "screenshot_diff", &args)
            .await
            .unwrap_err()
            .contains(expected));
    }
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    assert!(run(
        &mut session,
        "screenshot_diff",
        &json!({"baseline":baseline.id,"frame":frame})
    )
    .await
    .unwrap_err()
    .contains("main document"));
    assert!(session.live.is_some());
    live(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

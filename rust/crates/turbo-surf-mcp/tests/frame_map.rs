//! frame_map (#563): the live iframe tree over real multi-frame documents,
//! including nested same-origin descent and honest cross-origin handling.
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_mcp::{call_tool, Session};

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}; args={args}"))
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut request = Vec::new();
    loop {
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        if count == 0 {
            return String::from_utf8_lossy(&request).into_owned();
        }
        request.extend_from_slice(&bytes[..count]);
        if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            return String::from_utf8_lossy(&request).into_owned();
        }
    }
}

fn path_of(request: &str) -> String {
    request.split_whitespace().nth(1).unwrap_or("/").to_owned()
}

async fn respond(socket: &mut tokio::net::TcpStream, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
}

/// Serve every requested path from `routes` until the client falls idle for a
/// short grace period; unknown paths return an empty document.
fn serve(listener: tokio::net::TcpListener, routes: Vec<(&'static str, String)>) {
    tokio::spawn(async move {
        loop {
            let accepted =
                tokio::time::timeout(std::time::Duration::from_secs(20), listener.accept()).await;
            let Ok(Ok((mut socket, _))) = accepted else {
                break;
            };
            let request = read_request(&mut socket).await;
            let path = path_of(&request);
            let body = routes
                .iter()
                .find(|(route, _)| *route == path)
                .map(|(_, body)| body.clone())
                .unwrap_or_default();
            respond(&mut socket, &body).await;
        }
    });
}

fn frame_by_name<'a>(frames: &'a Value, name: &str) -> &'a Value {
    frames
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["name"] == name)
        .unwrap_or_else(|| panic!("no frame named {name}"))
}

/// Drive the live network until a boolean probe in the main document is true,
/// so same-origin subframe content is established before the tree is read.
async fn wait_until(session: &mut Session, script: &str) {
    for _ in 0..120 {
        if call(session, "evaluate", json!({ "script": script })).await == Value::Bool(true) {
            return;
        }
        // networkidle pumps pending subframe fetches to completion.
        let _ = call_tool(
            session,
            "wait_for_load_state",
            &json!({"state":"networkidle","timeout_ms":1000}),
        )
        .await;
    }
    panic!("probe never became true: {script}");
}

#[tokio::test]
async fn frame_map_builds_the_live_tree_with_honest_origins_and_geometry() {
    let same = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cross = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let same_base = format!("http://{}", same.local_addr().unwrap());
    let cross_base = format!("http://{}", cross.local_addr().unwrap());

    serve(
        same,
        vec![
            (
                "/child",
                "<body><iframe name='nested' src='/grandchild'></iframe></body>".into(),
            ),
            ("/grandchild", "<p id=deep>deep</p>".into()),
            ("/hiddenchild", "<p>hidden</p>".into()),
        ],
    );
    serve(cross, vec![("/other", "<p id=x>cross</p>".into())]);

    let page = format!(
        "<body>\
         <iframe id=a name='framea' src='{same}/child' allow='camera; microphone' allowfullscreen loading=eager width=300 height=150></iframe>\
         <iframe id=b name='frameb' src='{cross}/other' sandbox='allow-scripts allow-forms'></iframe>\
         <iframe id=blank name='blankframe'></iframe>\
         <iframe id=data name='dataframe' src='data:text/html,<p>hi</p>'></iframe>\
         <iframe id=doc name='docframe' srcdoc='<p>inline</p>'></iframe>\
         <iframe id=hidden name='hiddenframe' src='{same}/hiddenchild' style='visibility:hidden'></iframe>\
         <iframe id=zero name='zeroframe' style='width:0;height:0;border:0'></iframe>\
         </body>",
        same = same_base,
        cross = cross_base
    );

    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":format!("{same_base}/"),"html":page}),
    )
    .await;
    // Wait until the same-origin child frame has fully loaded (readyState
    // complete) with its nested grandchild present.
    wait_until(
        &mut session,
        "(()=>{const d=document.getElementById('a').contentDocument;return !!(d&&d.readyState==='complete'&&d.querySelector('iframe'))})()",
    )
    .await;

    let map = call(&mut session, "frame_map", json!({})).await;
    assert_eq!(map["page_origin"], json!(same_base));
    // Seven top-level frames plus the one nested same-origin grandchild.
    assert_eq!(map["frame_count"], json!(8));
    assert_eq!(map["depth"], json!(2));
    let frames = &map["frames"];
    assert_eq!(frames.as_array().unwrap().len(), 7);

    let same_frame = frame_by_name(frames, "framea");
    assert_eq!(same_frame["depth"], json!(1));
    assert_eq!(same_frame["src"], json!(format!("{same_base}/child")));
    assert_eq!(same_frame["origin"], json!(same_base));
    assert_eq!(same_frame["same_origin"], json!(true));
    assert_eq!(same_frame["content_accessible"], json!(true));
    assert_eq!(same_frame["loaded"], json!(true));
    assert_eq!(same_frame["sandbox"], Value::Null);
    assert_eq!(same_frame["allow"], json!("camera; microphone"));
    assert_eq!(same_frame["allowfullscreen"], json!(true));
    assert_eq!(same_frame["loading"], json!("eager"));
    assert_eq!(same_frame["width"], json!("300"));
    assert_eq!(same_frame["visible"], json!(true));
    assert_eq!(same_frame["occluded"], json!(false));
    assert_eq!(same_frame["classification"], json!("unknown"));
    // Descended into same-origin content: the nested grandchild frame.
    let nested = frame_by_name(&same_frame["children"], "nested");
    assert_eq!(nested["depth"], json!(2));
    assert_eq!(nested["same_origin"], json!(true));
    assert_eq!(nested["content_accessible"], json!(true));

    // Cross-origin frame: reported (incl. sandbox tokens), never read into.
    let cross_frame = frame_by_name(frames, "frameb");
    assert_eq!(cross_frame["origin"], json!(cross_base));
    assert_eq!(cross_frame["same_origin"], json!(false));
    assert_eq!(cross_frame["content_accessible"], json!(false));
    assert_eq!(cross_frame["loaded"], Value::Null);
    assert_eq!(cross_frame["children"], json!([]));
    assert_eq!(
        cross_frame["sandbox"],
        json!(["allow-scripts", "allow-forms"])
    );

    let blank = frame_by_name(frames, "blankframe");
    assert_eq!(blank["classification"], json!("about:blank"));
    assert_eq!(blank["same_origin"], json!(true));
    assert_eq!(blank["origin"], Value::Null);

    let data = frame_by_name(frames, "dataframe");
    assert_eq!(data["classification"], json!("data"));
    assert_eq!(data["same_origin"], json!(false));

    let doc = frame_by_name(frames, "docframe");
    assert_eq!(doc["classification"], json!("srcdoc"));
    assert_eq!(doc["same_origin"], json!(true));

    let hidden = frame_by_name(frames, "hiddenframe");
    assert_eq!(hidden["visible"], json!(false));
    assert_eq!(hidden["content_accessible"], json!(true));
    assert_eq!(hidden["loaded"], json!(true));

    let zero = frame_by_name(frames, "zeroframe");
    assert_eq!(zero["visible"], json!(false));
    assert_eq!(zero["occluded"], json!(false));

    // At least the same-origin trio (framea, nested, hidden) is engine-held.
    assert!(map["loaded_count"].as_u64().unwrap() >= 3);

    // max_depth=1 stops before the nested grandchild.
    let shallow = call(&mut session, "frame_map", json!({"max_depth":1})).await;
    assert_eq!(shallow["depth"], json!(1));
    assert_eq!(
        frame_by_name(&shallow["frames"], "framea")["children"],
        json!([])
    );

    // Overrides win over the built-in table, end to end.
    let overridden = call(
        &mut session,
        "frame_map",
        json!({"classify_overrides":{"127.0.0.1":"tracker"}}),
    )
    .await;
    assert_eq!(
        frame_by_name(&overridden["frames"], "frameb")["classification"],
        json!("tracker")
    );
}

#[tokio::test]
async fn frame_map_reports_occlusion_from_live_layout() {
    let mut session = Session::new();
    let page = "<body style='margin:0'>\
        <iframe name='under' src='data:text/html,<p>x</p>' style='position:absolute;left:0;top:0;width:200px;height:200px'></iframe>\
        <div style='position:absolute;left:0;top:0;width:200px;height:200px;background:red'></div>\
        </body>";
    call(
        &mut session,
        "create_page",
        json!({"url":"https://occlude.example.test/","html":page}),
    )
    .await;
    let map = call(&mut session, "frame_map", json!({})).await;
    let under = frame_by_name(&map["frames"], "under");
    assert_eq!(under["visible"], json!(true));
    assert_eq!(under["occluded"], json!(true));
}

#[tokio::test]
async fn frame_map_requires_a_retained_page() {
    let mut session = Session::new();
    let error = call_tool(&mut session, "frame_map", &json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("create_page"), "unexpected error: {error}");
}

#[tokio::test]
async fn frame_map_rejects_bad_arguments() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"https://args.example.test/","html":"<body></body>"}),
    )
    .await;
    assert!(
        call_tool(&mut session, "frame_map", &json!({"max_depth":0}))
            .await
            .is_err()
    );
    assert!(
        call_tool(&mut session, "frame_map", &json!({"max_depth":"x"}))
            .await
            .is_err()
    );
    assert!(
        call_tool(&mut session, "frame_map", &json!({"max_depth":65}))
            .await
            .is_err()
    );
    assert!(
        call_tool(&mut session, "frame_map", &json!({"classify_overrides":5}))
            .await
            .is_err()
    );
    assert!(call_tool(
        &mut session,
        "frame_map",
        &json!({"classify_overrides":{"a":5}})
    )
    .await
    .is_err());
    // An empty page still yields a well-formed, empty tree.
    let map = call(&mut session, "frame_map", json!({})).await;
    assert_eq!(map["frame_count"], json!(0));
    assert_eq!(map["frames"], json!([]));
}

#[tokio::test]
async fn frame_map_is_registered_with_a_schema() {
    let tools = turbo_surf_mcp::tools();
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "frame_map")
        .expect("frame_map registered");
    let properties = &tool["inputSchema"]["properties"];
    assert!(properties["max_depth"].is_object());
    assert!(properties["classify_overrides"].is_object());
    assert!(properties["frame"].is_object(), "honors frame addressing");
    assert!(tool["description"].as_str().unwrap().contains("Returns"));
}

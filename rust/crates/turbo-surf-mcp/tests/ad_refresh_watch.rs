//! ad_refresh_watch (#579): over a real same-origin ad iframe that reloads
//! itself on a timer, the watcher sees the frame's document_generation bump and
//! reports it as a reload.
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

/// Serve every requested path from `routes` until the client falls idle.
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

#[tokio::test]
async fn watches_a_same_origin_iframe_reload_as_a_slot_refresh() {
    let same = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", same.local_addr().unwrap());

    serve(
        same,
        vec![(
            // The ad creative reloads itself (same url) shortly after it loads. A
            // cross-document reload retires the child token and mints a new id
            // under the same parent with a bumped global generation.
            "/ad",
            "<body><p id=creative>ad</p>\
             <script>setTimeout(function(){location.reload()},20)</script></body>"
                .into(),
        )],
    );

    let page = format!("<body><iframe id=slot name='adslot' src='{base}/ad'></iframe></body>");

    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":format!("{base}/"),"html":page}),
    )
    .await;

    let out = call(
        &mut session,
        "ad_refresh_watch",
        json!({ "max_samples": 200, "interval_ms": 10, "max_ms": 8000 }),
    )
    .await;

    let events = out["events"].as_array().unwrap();
    let reload = events
        .iter()
        .find(|event| event["kind"] == "reload")
        .unwrap_or_else(|| panic!("no reload event seen: {out}"));
    // A same-url reload mints a new token (old_frame != new_frame) under the same
    // parent, with a higher global generation.
    assert_ne!(reload["old_frame"], reload["new_frame"]);
    assert_eq!(reload["old_url"], reload["new_url"]);
    assert!(
        reload["new_generation"].as_u64().unwrap() > reload["old_generation"].as_u64().unwrap(),
        "generation must bump: {reload}"
    );
    assert!(reload["frame"].as_str().unwrap().contains("frame-"));
    assert!(out["samples"].as_u64().unwrap() >= 2);

    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test]
async fn ad_refresh_watch_is_registered_with_a_bounded_schema() {
    let tools = turbo_surf_mcp::tools();
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "ad_refresh_watch")
        .expect("ad_refresh_watch registered");
    let schema = &tool["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    let properties = &schema["properties"];
    assert_eq!(properties["max_samples"]["minimum"], 2);
    assert_eq!(properties["max_samples"]["maximum"], 1000);
    assert!(properties["interval_ms"].is_object());
    assert!(properties["max_ms"].is_object());
    // The shared live-routing props survive the per-tool extension.
    assert!(properties["frame"].is_object(), "honors frame addressing");
    assert!(tool["description"].as_str().unwrap().contains("url_change"));
}

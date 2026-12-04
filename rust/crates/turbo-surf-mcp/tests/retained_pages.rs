use serde_json::{json, Value};
use turbo_surf_mcp::{call_tool, Session};

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    call_tool(session, name, &args).await.unwrap()
}

#[tokio::test]
async fn retained_calls_keep_the_native_document_and_closure() {
    let mut session = Session::new();
    let created = call(&mut session, "create_page", json!({
        "url":"https://retained.test/", "html":"<button id='inc'>Add</button><output>0</output><script>window.boots=(window.boots||0)+1;let count=0;document.querySelector('button').onclick=()=>document.querySelector('output').textContent=String(++count)</script>"
    })).await;
    assert!(created["target"].is_string());
    call(&mut session, "click", json!({"selector":"#inc"})).await;
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"output"})).await,
        "1"
    );
    call(&mut session, "click", json!({"selector":"#inc"})).await;
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"script":"({boots, count:document.querySelector('output').textContent})"})
        )
        .await,
        json!({"boots":1,"count":"2"})
    );
    call(&mut session, "close_session", json!({})).await;
    assert!(call_tool(
        &mut session,
        "eval_js",
        &json!({"script":"boots", "target":created["target"]})
    )
    .await
    .is_err());
}

#[tokio::test]
async fn retained_render_and_viewport_update_the_live_page() {
    let mut session = Session::new();
    let page = call(
        &mut session,
        "create_page",
        json!({"html":"<main>before</main>"}),
    )
    .await;
    let target = &page["target"];
    let resized = call(
        &mut session,
        "set_viewport",
        json!({"target":target,"width":640,"height":480}),
    )
    .await;
    assert_eq!(resized["width"], 640);
    assert_eq!(resized["height"], 480);
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"target":target,"script":"[innerWidth,innerHeight]"})
        )
        .await,
        json!([640, 480])
    );
    call(
        &mut session,
        "render",
        json!({"target":target,"script":"document.querySelector('main').textContent='after';"}),
    )
    .await;
    let snapshot = call(&mut session, "render", json!({"target":target})).await;
    assert!(snapshot.to_string().contains("after"), "{snapshot}");
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"target":target,"selector":"main"})
        )
        .await,
        "after"
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test]
async fn retained_wait_observes_real_time_and_times_out() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"https://retained.test/", "html":"<main></main>"}),
    )
    .await;
    call(&mut session, "eval_js", json!({"script":"setTimeout(()=>document.querySelector('main').innerHTML='<b>ready</b>',80);true"})).await;
    let start = std::time::Instant::now();
    call(
        &mut session,
        "wait_for_selector",
        json!({"selector":"b", "state":"attached", "timeout_ms":1000}),
    )
    .await;
    assert!(start.elapsed() >= std::time::Duration::from_millis(40));
    let start = std::time::Instant::now();
    let error = call_tool(
        &mut session,
        "wait_for_selector",
        &json!({"selector":"missing", "timeout_ms":30}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(start.elapsed() >= std::time::Duration::from_millis(25));
}

#[tokio::test]
async fn retained_frames_have_distinct_native_owners_and_reject_detachment() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://retained.test/","html":"<iframe srcdoc=\"<button id='b'>first</button>\"></iframe><iframe srcdoc=\"<button id='b'>second</button>\"></iframe>"})).await;
    let frames = opened["targets"][0]["frames"].as_array().unwrap();
    let child = frames
        .iter()
        .filter(|frame| frame["main"] == false)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(child.len(), 2, "{opened}");
    assert_ne!(child[0]["id"], child[1]["id"]);
    for (index, frame) in child.iter().enumerate() {
        let address = json!({"target":opened["target"],"frame":frame["id"],"document_generation":frame["document_generation"],"script":format!("globalThis.owned={};owned",index+1)});
        assert_eq!(
            call(&mut session, "eval_js", address).await,
            json!(index + 1)
        );
    }
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"typeof owned"})).await,
        "undefined"
    );
    call(
        &mut session,
        "eval_js",
        json!({"script":"document.querySelector('iframe').remove();true"}),
    )
    .await;
    let error=call_tool(&mut session,"eval_js",&json!({"frame":child[0]["id"],"document_generation":child[0]["document_generation"],"script":"owned"})).await.unwrap_err();
    assert!(
        error.contains("frame") || error.contains("stale"),
        "{error}"
    );
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"frame":child[1]["id"],"script":"owned"})
        )
        .await,
        2
    );
}

#[tokio::test]
async fn retained_popup_survives_closed_opener_and_sessions_do_not_cross_target() {
    let mut one = Session::new();
    let mut two = Session::new();
    let root = call(&mut one, "create_page", json!({"html":"<p>root</p>"})).await;
    call(&mut two, "create_page", json!({"html":"<p>other</p>"})).await;
    call(
        &mut one,
        "eval_js",
        json!({"script":"window.open('about:blank','child');true"}),
    )
    .await;
    let targets = call(&mut one, "list_targets", json!({})).await;
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != root["target"])
        .unwrap()
        .clone();
    assert_eq!(popup["opener"], root["target"]);
    call(
        &mut one,
        "eval_js",
        json!({"target":popup["id"],"script":"globalThis.count=41;count"}),
    )
    .await;
    call(&mut one, "close_target", json!({"id":root["target"]})).await;
    assert_eq!(
        call(
            &mut one,
            "eval_js",
            json!({"target":popup["id"],"script":"++count"})
        )
        .await,
        42
    );
    assert!(call_tool(
        &mut two,
        "eval_js",
        &json!({"target":popup["id"],"script":"count"})
    )
    .await
    .is_err());
}

#[tokio::test]
async fn retained_fill_handles_live_values_cancellation_empty_and_readonly() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"html":"<input id='v' value='old'><input id='no' readonly><script>window.events=[];v.addEventListener('beforeinput',e=>{events.push([e.type,e.data,e.isTrusted]);if(e.data==='blocked')e.preventDefault()});v.addEventListener('input',e=>events.push([e.type,e.data,e.isTrusted]))</script>"})).await;
    call(
        &mut session,
        "fill",
        json!({"selector":"#v","value":"fresh"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#v"})).await,
        "fresh"
    );
    call(
        &mut session,
        "fill",
        json!({"selector":"#v","value":"blocked"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#v"})).await,
        "fresh"
    );
    call(&mut session, "fill", json!({"selector":"#v","value":""})).await;
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#v"})).await,
        ""
    );
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"events"})).await,
        json!([
            ["beforeinput", "fresh", true],
            ["input", "fresh", true],
            ["beforeinput", "blocked", true],
            ["beforeinput", null, true],
            ["input", null, true]
        ])
    );
    assert!(
        call_tool(&mut session, "fill", &json!({"selector":"#no","value":"x"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn retained_private_reads_do_not_expose_host_namespace_or_call_guest_json_hooks() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"html":"<button id='b' onclick='globalThis.clicked=true'>press</button>"}),
    )
    .await;
    // The snapshots module uses this same actor-private read to mint native handles.
    let nodes = call(
        &mut session,
        "eval_js",
        json!({"script":"typeof globalThis.__tsNs"}),
    )
    .await;
    assert_eq!(nodes, "undefined");
    call(
        &mut session,
        "eval_js",
        json!({"script":"Object.prototype.toJSON=()=>{throw Error('guest hook')}; true"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"#b"})).await,
        "press"
    );
}

#[tokio::test]
async fn retained_pending_response_survives_calls_without_blocking_observations() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (release, gate) = tokio::sync::oneshot::channel();
    let (accepted, started) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes[..count]).starts_with("GET /held "));
        accepted.send(()).unwrap();
        gate.await.unwrap();
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone").await.unwrap();
    });
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":url,"html":"<output>waiting</output>"}),
    )
    .await;
    call(&mut session,"eval_js",json!({"script":"fetch('/held').then(r=>r.text()).then(text=>{document.querySelector('output').textContent=text;document.querySelector('output').id='done'});true"})).await;
    let start = std::time::Instant::now();
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"output"})).await,
        "waiting"
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    tokio::time::timeout(std::time::Duration::from_secs(2), started)
        .await
        .unwrap()
        .unwrap();
    release.send(()).unwrap();
    call(
        &mut session,
        "wait_for_selector",
        json!({"selector":"#done","state":"attached","timeout_ms":2000}),
    )
    .await;
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"output"})).await,
        "done"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn retained_same_url_post_commits_original_response_exactly_once() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/submit", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 8192];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes[..count]).starts_with("POST /submit "));
        let body="<!doctype html><p id='receipt'>one POST</p><script>window.boots=(window.boots||0)+1</script>";
        let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "response was replayed"
        );
    });
    let mut session = Session::new();
    let before=call(&mut session,"create_page",json!({"url":url,"html":"<form method='post'><input name='q' value='owned'><button>send</button></form>"})).await;
    let after = call(&mut session, "click", json!({"selector":"button"})).await;
    assert_eq!(after["target"], before["target"]);
    assert_ne!(after["document_generation"], before["document_generation"]);
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"#receipt"})).await,
        "one POST"
    );
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"boots"})).await,
        1
    );
    server.await.unwrap();
}

#[tokio::test]
async fn retained_command_deadline_does_not_destroy_other_pages() {
    let mut session = Session::new();
    let root = call(&mut session, "create_page", json!({"html":"<p>ready</p>"})).await;
    call(
        &mut session,
        "eval_js",
        json!({"script":"window.open('about:blank','peer');true"}),
    )
    .await;
    let pages = call(&mut session, "list_targets", json!({})).await;
    let peer = pages["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != root["target"])
        .unwrap()["id"]
        .clone();
    let started = std::time::Instant::now();
    let error = call_tool(
        &mut session,
        "eval_js",
        &json!({"script":"while(true){}","timeout_ms":20}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("budget") || error.contains("timed"),
        "{error}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"target":peer,"script":"21*2"})
        )
        .await,
        42
    );
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"p"})).await,
        "ready"
    );
}

#[tokio::test]
async fn retained_url_wait_follows_due_timer_navigation_to_new_document() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let destination = format!("{base}next");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes[..count]).starts_with("GET /next "));
        let body = "<p id='next'>next document</p>";
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    });
    let mut session = Session::new();
    let before = call(
        &mut session,
        "create_page",
        json!({"url":base,"html":"<p>old</p>"}),
    )
    .await;
    call(
        &mut session,
        "eval_js",
        json!({"script":"setTimeout(()=>location.href='/next',25);true"}),
    )
    .await;
    let after = call(
        &mut session,
        "wait_for_url",
        json!({"url":destination,"timeout_ms":1500}),
    )
    .await;
    assert_eq!(after["target"], before["target"]);
    assert_ne!(after["document_generation"], before["document_generation"]);
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"#next"})).await,
        "next document"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn retained_existing_form_actions_use_live_controls_and_real_events() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"html":"<input id='first'><textarea id='second'>old</textarea><input type='checkbox' id='box'><input type='checkbox' id='disabled' disabled><select id='choice'><option value='a'>Alpha</option><option value='b'>Beta</option></select><script>window.clicks=0;box.onclick=()=>clicks++;window.changes=[];choice.onchange=e=>changes.push(e.isTrusted)</script>"})).await;
    call(
        &mut session,
        "fill_many",
        json!({"values":{"#first":"one","#second":"two"}}),
    )
    .await;
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#first"})).await,
        "one"
    );
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#second"})).await,
        "two"
    );
    call(&mut session, "check", json!({"selector":"#box"})).await;
    call(&mut session, "check", json!({"selector":"#box"})).await;
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"clicks"})).await,
        1
    );
    call(&mut session, "uncheck", json!({"selector":"#box"})).await;
    assert_eq!(
        call(&mut session, "is_checked", json!({"selector":"#box"})).await,
        false
    );
    assert!(
        call_tool(&mut session, "check", &json!({"selector":"#disabled"}))
            .await
            .is_err()
    );
    assert!(
        call_tool(&mut session, "check", &json!({"selector":"#first"}))
            .await
            .is_err()
    );
    call(
        &mut session,
        "select_option",
        json!({"selector":"#choice","value":"Beta"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#choice"})).await,
        "b"
    );
    call(
        &mut session,
        "select_option",
        json!({"selector":"#choice","value":"a"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"changes"})).await,
        json!([true, true])
    );
    assert!(call_tool(
        &mut session,
        "select_option",
        &json!({"selector":"#choice","value":"missing"})
    )
    .await
    .is_err());
    for args in [
        json!({"script":"1","timeout_ms":0}),
        json!({"script":"1","timeout_ms":30001}),
        json!({"script":"1","document_generation":opened["document_generation"].as_u64().unwrap()+1}),
        json!({"script":"1","frame":42}),
    ] {
        assert!(call_tool(&mut session, "eval_js", &args).await.is_err());
    }
    let too_large = "x".repeat(1024 * 1024 + 1);
    assert!(
        call_tool(&mut session, "eval_js", &json!({"script":too_large}))
            .await
            .unwrap_err()
            .contains("1 MiB")
    );
    assert_eq!(
        call(
            &mut session,
            "inject_js",
            json!({"script":"let unreturned = 1"})
        )
        .await,
        Value::Null
    );
}

#[tokio::test]
async fn retained_large_live_snapshot_is_rejected_and_owner_recovers() {
    let mut session = Session::new();
    call(&mut session, "create_page", json!({"html":"<p>small</p>"})).await;
    call(
        &mut session,
        "eval_js",
        json!({"script":"document.body.textContent='x'.repeat(16*1024*1024+1);0"}),
    )
    .await;
    let error = call_tool(&mut session, "snapshot", &json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("16 MiB"), "{error}");
    call(
        &mut session,
        "eval_js",
        json!({"script":"document.body.textContent='recovered';0"}),
    )
    .await;
    assert!(call(&mut session, "html", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("recovered"));
}

#[tokio::test]
async fn retained_fetch_and_reload_create_one_document_per_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut count = 0;
        while count < 2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let n = socket.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..n]);
            if line.starts_with("GET /favicon.ico ") {
                socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                continue;
            }
            assert!(line.starts_with("GET / "), "{line}");
            count += 1;
            let body = format!("<p>{count}</p><script>window.boots=(window.boots||0)+1</script>");
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let mut session = Session::new();
    let first = call(&mut session, "create_page", json!({"url":url})).await;
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"p"})).await,
        "1"
    );
    let second = call(&mut session, "reload", json!({})).await;
    assert_eq!(first["target"], second["target"]);
    assert_ne!(first["document_generation"], second["document_generation"]);
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"p"})).await,
        "2"
    );
    assert_eq!(
        call(&mut session, "eval_js", json!({"script":"boots"})).await,
        1
    );
    server.await.unwrap();
}

#[tokio::test]
async fn retained_cursor_seed_is_explicit_and_preserves_fractional_motion() {
    let random_x = turbo_surf_render::InitialCursorPolicy::seeded(42, [1.25, 2.5], [12.5, 15.75])
        .unwrap()
        .resolve([1280.0, 720.0])
        .unwrap()[0];
    for (cursor, seeded_x) in [
        (None, None),
        (Some(json!({"x":1.25,"y":2.5})), Some(1.25)),
        (
            Some(json!({"seed":"42","min":{"x":1.25,"y":2.5},"max":{"x":12.5,"y":15.75}})),
            Some(random_x),
        ),
    ] {
        let mut session = Session::new();
        let mut args = json!({"html":"<button id=b>Move</button><script>window.moves=[];document.addEventListener('mousemove',e=>moves.push([e.clientX,e.movementX]))</script>"});
        if let Some(cursor) = cursor {
            args["initial_cursor"] = cursor;
        }
        call(&mut session, "create_page", args).await;
        assert_eq!(
            call(&mut session, "eval_js", json!({"script":"moves.length"})).await,
            0
        );
        call(
            &mut session,
            "human_interact",
            json!({"steps":[{"move":{"selector":"#b"}}]}),
        )
        .await;
        let actual = call(&mut session, "eval_js", json!({"script":"moves[0]"})).await;
        let client_x = actual[0].as_f64().unwrap();
        assert_eq!(
            actual[1].as_f64(),
            Some(seeded_x.map_or(0.0, |x| client_x.floor() - x.floor()))
        );
    }
}

#[tokio::test]
async fn retained_url_wait_uses_the_addressed_frame_document() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let child_url = format!("{base}/child");
    let root_url = format!("{base}/root");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(socket.read(&mut request).await.unwrap() > 0);
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 12\r\nConnection: close\r\n\r\n<p>child</p>").await.unwrap();
    });
    let mut session = Session::new();
    let opened = call(
        &mut session,
        "create_page",
        json!({"url":root_url,"html":format!("<iframe src='{child_url}'></iframe>")}),
    )
    .await;
    let targets = call(&mut session, "list_targets", json!({})).await;
    let frame = targets["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let snapshot = call(
        &mut session,
        "wait_for_url",
        json!({"target":opened["target"],"frame":frame,"url":child_url,"timeout_ms":1000}),
    )
    .await;
    assert_eq!(snapshot["url"], child_url);
    assert!(call_tool(
        &mut session,
        "wait_for_url",
        &json!({"frame":frame,"url":root_url,"timeout_ms":20})
    )
    .await
    .is_err());
    server.await.unwrap();
}

#[tokio::test]
async fn frame_navigation_never_silently_changes_the_owning_page() {
    let mut session = Session::new();
    let opened = call(&mut session,"create_page",json!({"url":"https://root.test/","html":"<p>root</p><iframe srcdoc='<p>child</p>'></iframe>"})).await;
    let frames = call(&mut session, "list_targets", json!({})).await;
    let frame = frames["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["main"] == false)
        .unwrap()["id"]
        .clone();
    call(
        &mut session,
        "evaluate",
        json!({"frame":frame,"script":"document.querySelector('p').textContent='mutated';true"}),
    )
    .await;
    let source = call(&mut session, "reload", json!({"frame":frame})).await;
    assert_ne!(source["frame"], frame);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":source["frame"],"selector":"p"})
        )
        .await,
        "child"
    );
    let snapshot = call(
        &mut session,
        "goto",
        json!({"frame":source["frame"],"url":"about:blank"}),
    )
    .await;
    assert_ne!(snapshot["frame"], frame);
    assert_eq!(snapshot["url"], "about:blank");
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"target":opened["target"],"script":"document.URL"})
        )
        .await,
        "https://root.test/"
    );
    assert!(call_tool(
        &mut session,
        "click",
        &json!({"frame":frame,"selector":"p"})
    )
    .await
    .is_err());
    let reloaded = call(&mut session, "reload", json!({"frame":snapshot["frame"]})).await;
    assert_ne!(reloaded["frame"], snapshot["frame"]);
    assert_eq!(reloaded["url"], "about:blank");
    let back = call(&mut session, "go_back", json!({"frame":reloaded["frame"]})).await;
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":back["frame"],"selector":"p"})
        )
        .await,
        "child"
    );
    let forward = call(&mut session, "go_forward", json!({"frame":back["frame"]})).await;
    assert_eq!(forward["url"], "about:blank");
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"target":opened["target"],"script":"document.URL"})
        )
        .await,
        "https://root.test/"
    );
}

#[test]
fn retained_tool_schemas_describe_existing_inputs_and_results() {
    let listing = turbo_surf_mcp::tools();
    for (name, field) in [
        ("close_target", "id"),
        ("fill", "value"),
        ("click", "selector"),
        ("evaluate", "script"),
        ("goto", "url"),
        ("query", "selector"),
        ("get_attribute", "name"),
        ("human_interact", "steps"),
    ] {
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        assert!(
            tool["inputSchema"]["properties"][field].is_object(),
            "{name}.{field}"
        );
        assert!(
            tool["description"].as_str().unwrap().contains("Returns"),
            "{name} result contract"
        );
    }
}

#[tokio::test]
async fn invalid_live_arguments_and_page_operations_never_escape_frame_scope() {
    let mut session = Session::new();
    assert!(call_tool(&mut session, "create_page", &json!({"url":7}))
        .await
        .unwrap_err()
        .contains("must be a string"));
    let root = call(
        &mut session,
        "create_page",
        json!({"html":"<iframe srcdoc='<p>child</p>'></iframe>"}),
    )
    .await;
    let listing = call(&mut session, "list_targets", json!({})).await;
    let frame = listing["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["main"] == false)
        .unwrap()["id"]
        .clone();
    for (name, args) in [
        ("close_target", json!({"id":root["target"],"frame":frame})),
        (
            "set_viewport",
            json!({"width":400,"height":300,"frame":frame}),
        ),
        ("select_target", json!({"id":root["target"],"frame":frame})),
        ("select_target", json!({"id":root["target"],"timeout_ms":0})),
        ("wait_for_selector", json!({"selector":"body","state":1})),
        ("wait_for_load_state", json!({"state":false})),
    ] {
        assert!(
            call_tool(&mut session, name, &args).await.is_err(),
            "{name} accepted {args}"
        );
    }
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":frame,"selector":"p"})
        )
        .await,
        "child"
    );
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"script":"window.innerWidth"})
        )
        .await,
        1280
    );
}

#[tokio::test]
async fn retained_empty_reads_use_current_control_values_without_changing_markup() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"html":"<input id=i value=old><textarea id=t>old</textarea><div id=d> </div>"}),
    )
    .await;
    for selector in ["#i", "#t"] {
        assert_eq!(
            call(&mut session, "is_empty", json!({"selector":selector})).await,
            false
        );
        call(
            &mut session,
            "fill",
            json!({"selector":selector,"value":""}),
        )
        .await;
        assert_eq!(
            call(&mut session, "is_empty", json!({"selector":selector})).await,
            true
        );
    }
    assert_eq!(
        call(
            &mut session,
            "get_attribute",
            json!({"selector":"#i","name":"value"})
        )
        .await,
        "old"
    );
    assert_eq!(
        call(&mut session, "is_empty", json!({"selector":"#d"})).await,
        true
    );
    assert_eq!(
        call(&mut session, "is_empty", json!({"selector":"#missing"})).await,
        false
    );
}

#[tokio::test]
async fn child_same_url_post_commits_once_without_touching_sibling_or_root() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/same", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut bytes = [0; 4096];
                let count = socket.read(&mut bytes).await.unwrap();
                assert!(count > 0, "incomplete request");
                request.extend_from_slice(&bytes[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let length = headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let request = String::from_utf8(request).unwrap();
            let posted = request.starts_with("POST ");
            let body = if posted {
                "<p>posted</p><script>window.boots=(window.boots||0)+1</script>"
            } else {
                "<p>initial</p><form method=post action=/same><input name=k value=chosen><button id=send>send</button></form><script>window.boots=(window.boots||0)+1</script>"
            };
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            requests.push(request);
        }
        requests
    });
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":url,"html":format!("<p>root</p><iframe src='{url}'></iframe><iframe src='{url}'></iframe>")})).await;
    let frames = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["main"] == false)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 2);
    call(&mut session,"eval_js",json!({"script":"document.querySelector('iframe').addEventListener('load',()=>document.body.dataset.childLoaded='yes');true"})).await;
    call(
        &mut session,
        "click",
        json!({"frame":frames[0]["id"],"selector":"#send"}),
    )
    .await;
    call(
        &mut session,
        "wait_for_selector",
        json!({"selector":"body[data-child-loaded=yes]","state":"attached","timeout_ms":2000}),
    )
    .await;
    let listed = call(&mut session, "list_targets", json!({})).await;
    let current = listed["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["main"] == false && row["id"] != frames[1]["id"])
        .unwrap();
    assert_ne!(current["id"], frames[0]["id"]);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":current["id"],"selector":"p"})
        )
        .await,
        "posted"
    );
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":frames[1]["id"],"selector":"p"})
        )
        .await,
        "initial"
    );
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"p"})).await,
        "root"
    );
    assert_eq!(
        call(
            &mut session,
            "eval_js",
            json!({"frame":current["id"],"script":"boots"})
        )
        .await,
        1
    );
    let requests = tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("POST "))
            .count(),
        1
    );
    assert!(requests
        .iter()
        .find(|request| request.starts_with("POST "))
        .unwrap()
        .ends_with("k=chosen"));
}

#[tokio::test]
async fn retained_extra_headers_reach_native_fetch_and_navigation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = vec![0; 8192];
            let count = socket.read(&mut bytes).await.unwrap();
            requests.push(String::from_utf8_lossy(&bytes[..count]).to_ascii_lowercase());
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>ok</p>").await.unwrap();
        }
        requests
    });
    let mut session = Session::new();
    call(
        &mut session,
        "set_extra_headers",
        json!({"headers":{"X-Owner":"first"}}),
    )
    .await;
    call(
        &mut session,
        "create_page",
        json!({"url":url,"html":"<p>live</p>"}),
    )
    .await;
    call(
        &mut session,
        "evaluate",
        json!({"script":"fetch('/one').then(r=>r.text())"}),
    )
    .await;
    call(
        &mut session,
        "set_extra_headers",
        json!({"headers":{"X-Owner":"second"}}),
    )
    .await;
    call(
        &mut session,
        "evaluate",
        json!({"script":"fetch('/two').then(r=>r.text())"}),
    )
    .await;
    call(&mut session, "goto", json!({"url":format!("{url}next")})).await;
    let requests = server.await.unwrap();
    assert!(
        requests[0].contains("x-owner: first\r\n"),
        "{}",
        requests[0]
    );
    for request in &requests[1..] {
        assert!(request.contains("x-owner: second\r\n"), "{request}");
    }
}

#[tokio::test]
async fn retained_cookie_tool_updates_native_context_without_rebootstrapping() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://cookie.test/","html":"<script>window.boots=(window.boots||0)+1;document.cookie='guest=one; Path=/';window.saved=()=>42</script>"})).await;
    call(
        &mut session,
        "set_cookie",
        json!({"name":"host","value":"two","domain":"cookie.test","path":"/"}),
    )
    .await;
    assert_eq!(call(&mut session,"evaluate",json!({"script":"({boot:boots,closure:saved(),guest:document.cookie.includes('guest=one'),host:document.cookie.includes('host=two')})"})).await,json!({"boot":1,"closure":42,"guest":true,"host":true}));
    let cookies = call(&mut session, "get_cookies", json!({})).await;
    assert!(cookies
        .as_array()
        .unwrap()
        .iter()
        .any(|cookie| cookie["name"] == "host" && cookie["value"] == "two"));
    assert!(
        call_tool(&mut session, "set_cookie", &json!({"value":"bad"}))
            .await
            .is_err()
    );
    assert_eq!(
        call(&mut session, "evaluate", json!({"script":"saved()"})).await,
        42
    );
    call(&mut session, "close_session", json!({})).await;
}

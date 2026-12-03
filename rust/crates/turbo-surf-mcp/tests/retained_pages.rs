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
        for count in 1..=2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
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
    for cursor in [None, Some(json!({"x":1.25,"y":2.5}))] {
        let seeded = cursor.is_some();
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
            Some(if seeded { client_x.floor() - 1.0 } else { 0.0 })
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

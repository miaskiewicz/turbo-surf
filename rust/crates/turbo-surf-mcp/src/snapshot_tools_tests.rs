use super::*;

async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}

#[tokio::test]
async fn bounded_static_tools_fill_by_ref_and_reject_navigation_staleness() {
    let mut session = Session::default();
    session.load("https://example.test/", "<title>Signup</title><label for=email>Email</label><input id=email value=old><a href='/next'>Next</a>");
    let snapshot = tool(&mut session, "snapshot", json!({"view":"forms"})).await;
    assert_eq!(snapshot["title"], "Signup");
    assert_eq!(snapshot["controls"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["controls"][0]["value"], "old");
    let reference = snapshot["controls"][0]["ref"].clone();
    tool(&mut session, "fill", json!({"ref":reference,"value":"new"})).await;
    assert_eq!(
        tool(&mut session, "input_value", json!({"selector":"#email"})).await,
        "new"
    );
    let changed = tool(&mut session, "snapshot", json!({"view":"forms"})).await;
    let diff = tool(
        &mut session,
        "snapshot_diff",
        json!({"baseline":snapshot["id"],"current":changed["id"]}),
    )
    .await;
    assert_eq!(diff["changed"][0]["before"]["value"], "old");
    assert_eq!(diff["changed"][0]["after"]["value"], "new");
    session.load(
        "https://example.test/",
        "<input id=email value=replacement>",
    );
    let error = crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"wrong"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error, "stale snapshot reference: document scope changed");
    assert_eq!(
        tool(&mut session, "input_value", json!({"selector":"#email"})).await,
        "replacement"
    );
}

#[tokio::test]
async fn static_views_preserve_legacy_snapshot_and_validate_inputs() {
    let mut session = Session::default();
    assert!(capture(&mut session, &json!({"view":"interactive"}))
        .await
        .is_err());
    session.load("https://example.test/", "<button>Go</button>");
    let legacy = tool(&mut session, "snapshot", json!({})).await;
    assert!(legacy.get("interactive_elements").is_some());
    for args in [
        json!({"view":"wat"}),
        json!({"view":null}),
        json!({"view":"forms","max_bytes":"512"}),
        json!({"view":"interactive","max_controls":1.5}),
        json!({"view":"interactive","max_bytes":100}),
        json!({"view":"interactive","target":"fake"}),
    ] {
        assert!(capture(&mut session, &args).await.is_err(), "{args}");
    }
    let snapshot = tool(
        &mut session,
        "snapshot",
        json!({"view":"interactive","max_bytes":512,"max_controls":1}),
    )
    .await;
    assert!(serde_json::to_vec(&snapshot).unwrap().len() <= 512);
    assert_eq!(snapshot["controls"][0]["name"], "Go");
    let reference = &snapshot["controls"][0]["ref"];
    for args in [
        json!({"ref":4}),
        json!({"ref":reference,"selector":"button"}),
        json!({"ref":reference,"handle":5}),
        json!({"ref":"unknown"}),
    ] {
        assert!(resolve_args(&mut session, &args).await.is_err(), "{args}");
    }
    assert_eq!(
        resolve_args(&mut session, &json!({"value":"unchanged"}))
            .await
            .unwrap(),
        json!({"value":"unchanged"})
    );
    assert!(diff(&session, &json!({})).is_err());
    assert!(diff(&session, &json!({"baseline":snapshot["id"]})).is_err());
    assert!(diff(
        &session,
        &json!({"baseline":snapshot["id"],"current":snapshot["id"],"max_bytes":false})
    )
    .is_err());
    assert!(call(&mut session, "not_a_snapshot_tool", &json!({}))
        .await
        .is_none());
}

#[tokio::test]
async fn artifact_comparison_uses_real_stored_png_bytes() {
    let mut session = Session::default();
    let a = session
        .artifact_create(
            include_bytes!("fixtures/snapshot-red.png").to_vec(),
            "red.png",
            "image/png",
        )
        .unwrap()
        .id;
    let b = session
        .artifact_create(
            include_bytes!("fixtures/snapshot-blue.png").to_vec(),
            "blue.png",
            "image/png",
        )
        .unwrap()
        .id;
    let text = session
        .artifact_create(b"hello".to_vec(), "plain.txt", "text/plain")
        .unwrap()
        .id;
    let diff = tool(
        &mut session,
        "snapshot_compare",
        json!({"before":a,"after":b}),
    )
    .await;
    assert_eq!(diff["changed_pixels"], 1);
    assert_eq!(diff["equal"], false);
    for args in [
        json!({}),
        json!({"before":a}),
        json!({"before":"absent","after":b}),
        json!({"before":a,"after":"absent"}),
        json!({"before":text,"after":b}),
        json!({"before":a,"after":text}),
    ] {
        assert!(compare(&session, &args).is_err(), "{args}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_controls_keep_native_values_and_scope_without_rerunning_scripts() {
    let mut session = Session::new();
    let opened = tool(&mut session, "create_page", json!({"url":"https://example.test/", "html":"<label for=email>Email</label><input id=email value=old><button id=go>Go</button><script>window.boots=(window.boots||0)+1;document.querySelector('#email').value='live';</script>"})).await;
    let captured = tool(&mut session, "snapshot", json!({"view":"forms"})).await;
    let field = captured["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "Email")
        .unwrap();
    assert_eq!(field["value"], "live");
    assert_eq!(captured["scope"]["target"], opened["target"]);
    let resolved = resolve_args(&mut session, &json!({"ref":field["ref"]}))
        .await
        .unwrap();
    assert!(resolved["handle"].as_u64().is_some());
    assert_eq!(
        resolved["document_generation"],
        captured["scope"]["document_generation"]
    );
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.boots"})).await,
        1
    );
    tool(
        &mut session,
        "evaluate",
        json!({"script":"(document.querySelector('#email').remove(), true)"}),
    )
    .await;
    assert_eq!(
        resolve_args(&mut session, &json!({"ref":field["ref"]}))
            .await
            .unwrap_err(),
        "stale snapshot reference: control was removed"
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_refs_drive_real_input_and_expire_after_native_navigation() {
    let mut session = Session::new();
    tool(&mut session, "create_page", json!({"url":"https://example.test/", "html":"<label for=email>Email</label><input id=email value=old oninput='window.inputs.push([event.inputType,event.isTrusted])'><button id=go onclick='window.clicks++;window.trusted=event.isTrusted'>Go</button><script>window.clicks=0;window.inputs=[]</script>"})).await;
    let captured = tool(&mut session, "snapshot", json!({"view":"forms"})).await;
    let records = captured["controls"].as_array().unwrap();
    let field_ref = records
        .iter()
        .find(|field| field["name"] == "Email")
        .unwrap()["ref"]
        .clone();
    let button_ref = records.iter().find(|field| field["name"] == "Go").unwrap()["ref"].clone();
    tool(
        &mut session,
        "fill",
        json!({"ref":field_ref,"value":"typed"}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('#email').value"})
        )
        .await,
        "typed"
    );
    tool(&mut session, "click", json!({"ref":button_ref})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.clicks"})).await,
        1
    );
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.trusted"})).await,
        true
    );
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.inputs"})).await,
        json!([["insertText", true]])
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/replacement", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
            let mut chunk = [0; 1024];
            let size = socket.read(&mut chunk).await.unwrap();
            assert!(size > 0);
            request.extend_from_slice(&chunk[..size]);
        }
        let html = "<button id=go>Replacement</button>";
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        assert!(request.starts_with(b"GET /replacement HTTP/1.1"));
    });
    tool(&mut session, "goto", json!({"url":url})).await;
    server.await.unwrap();
    assert_eq!(
        resolve_args(&mut session, &json!({"ref":button_ref}))
            .await
            .unwrap_err(),
        "stale snapshot reference: document scope changed"
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[test]
fn action_address_uses_captured_frame_and_preserves_input_payload() {
    let scope = Scope {
        target: "owned".into(),
        frame: Some("owned-frame".into()),
        document_generation: 7,
    };
    let args = scoped_args(
        &json!({"target":"wrong","frame":"wrong","value":"typed"}),
        &scope,
    );
    assert_eq!(
        args,
        json!({"target":"owned","frame":"owned-frame","document_generation":7,"value":"typed"})
    );
    let root = scoped_args(
        &args,
        &Scope {
            frame: None,
            ..scope
        },
    );
    assert_eq!(
        root,
        json!({"target":"owned","document_generation":7,"value":"typed"})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_refs_cannot_cross_same_url_frames_with_lookalike_controls() {
    let mut session = Session::new();
    let opened = tool(&mut session, "create_page", json!({"url":"https://example.test/", "html":r#"<iframe srcdoc="<button onclick='parent.hits++'>Save</button>"></iframe><iframe srcdoc="<button onclick='parent.hits+=100'>Save</button>"></iframe><script>window.hits=0</script>"#})).await;
    let children: Vec<_> = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["main"] == false)
        .collect();
    assert_eq!(children.len(), 2);
    let captured = tool(
        &mut session,
        "snapshot",
        json!({"view":"forms","frame":children[0]["id"]}),
    )
    .await;
    assert_eq!(captured["scope"]["frame"], children[0]["id"]);
    let reference = captured["controls"][0]["ref"].clone();
    let wrong = crate::call_tool(
        &mut session,
        "click",
        &json!({"ref":reference,"frame":children[1]["id"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(wrong, "snapshot ref conflicts with frame");
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.hits"})).await,
        0
    );
    tool(&mut session, "click", json!({"ref":reference})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.hits"})).await,
        1
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test]
async fn captured_native_handle_rejects_detached_node_without_clicking_lookalike() {
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"html":"<button id=go onclick='window.clicks++'>Go</button><script>window.clicks=0</script>"})).await;
    let snapshot = tool(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = snapshot["controls"][0]["ref"].clone();
    let args = resolve_args(&mut session, &json!({"ref":reference}))
        .await
        .unwrap();
    assert!(args["handle"].as_u64().unwrap() > 0);
    tool(&mut session,"evaluate",json!({"script":"document.querySelector('button').remove();document.body.insertAdjacentHTML('beforeend',`<button id=go onclick='window.clicks++'>Go</button>`);true"})).await;
    let error = crate::call_tool(&mut session, "click", &args)
        .await
        .unwrap_err();
    assert!(error.contains("detached"), "{error}");
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"clicks"})).await,
        0
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inline_frame_refs_click_and_fill_without_switching_same_url_siblings() {
    let mut session = Session::new();
    let html = r#"<iframe id=first srcdoc="<button onclick='parent.hits+=1'>Save</button><input aria-label=Code>"></iframe><button onclick='window.hits+=10'>Root</button><iframe id=second srcdoc="<button onclick='parent.hits+=100'>Save</button><input aria-label=Code>"></iframe><iframe id=empty srcdoc=''></iframe><script>window.hits=0</script>"#;
    tool(
        &mut session,
        "create_page",
        json!({"url":"https://inline.test/","html":html}),
    )
    .await;
    let result = tool(
        &mut session,
        "snapshot",
        json!({"view":"interactive","compact":true,"max_bytes":65536}),
    )
    .await;
    let controls = result["controls"].as_array().unwrap();
    assert_eq!(controls.len(), 5);
    let saves: Vec<_> = controls
        .iter()
        .filter(|row| row["name"] == "Save")
        .collect();
    assert_eq!(saves.len(), 2);
    let first_frame = saves[0]["scope"]["frame"].clone();
    let second_frame = saves[1]["scope"]["frame"].clone();
    assert_ne!(first_frame, second_frame);
    assert!(first_frame.is_string() && second_frame.is_string());
    let field = controls
        .iter()
        .find(|row| row["name"] == "Code" && row["scope"]["frame"] == first_frame)
        .unwrap();
    tool(
        &mut session,
        "fill",
        json!({"ref":field["ref"],"value":"first-only"}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"frame":first_frame,"script":"document.querySelector('input').value"})
        )
        .await,
        "first-only"
    );
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"frame":second_frame,"script":"document.querySelector('input').value"})
        )
        .await,
        ""
    );
    assert_eq!(
        crate::call_tool(
            &mut session,
            "click",
            &json!({"ref":saves[0]["ref"],"frame":second_frame})
        )
        .await
        .unwrap_err(),
        "snapshot ref conflicts with frame"
    );
    tool(&mut session, "click", json!({"ref":saves[0]["ref"]})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.hits"})).await,
        1
    );
    tool(&mut session, "click", json!({"ref":saves[1]["ref"]})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.hits"})).await,
        101
    );
    let per_document = tool(
        &mut session,
        "snapshot",
        json!({"view":"interactive","inline_frames":false}),
    )
    .await;
    assert_eq!(per_document["controls"].as_array().unwrap().len(), 1);
    assert_eq!(per_document["controls"][0]["name"], "Root");
    let selected = tool(
        &mut session,
        "snapshot",
        json!({"view":"forms","frame":first_frame}),
    )
    .await;
    assert_eq!(selected["controls"].as_array().unwrap().len(), 2);
    assert!(selected["controls"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row.get("scope").is_none()));
    tool(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('#first').remove();true"}),
    )
    .await;
    assert_eq!(
        crate::call_tool(&mut session, "click", &json!({"ref":saves[0]["ref"]}))
            .await
            .unwrap_err(),
        "stale snapshot reference: document scope changed"
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_shape_controls_add_no_leases_and_preserve_an_older_ref() {
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"url":"https://limits.test/","html":"<button id=keep onclick='window.kept++'>Keep</button><div id=slot></div><script>window.kept=0</script>"})).await;
    let initial = tool(
        &mut session,
        "snapshot",
        json!({"view":"interactive","compact":true,"selector":"#keep"}),
    )
    .await;
    let reference = initial["controls"][0]["ref"].clone();
    // Each native read is awaited here; the scope contains no guest work.
    let baseline = session
        .live_command(
            &json!({}),
            LiveCommand::Read("return __tsNs.remoteHandleCount();".into()),
        )
        .await
        .unwrap();
    assert!(baseline.as_u64().unwrap() > 0);
    for _ in 0..4 {
        tool(&mut session,"evaluate",json!({"script":"(()=>{const slot=document.querySelector('#slot');slot.textContent='';const input=document.createElement('input');input.setAttribute('aria-label','x'.repeat(40000));input.value='y'.repeat(40000);slot.appendChild(input);return true})()"})).await;
        let captured = tool(
            &mut session,
            "snapshot",
            json!({"view":"forms","compact":true,"selector":"#slot input"}),
        )
        .await;
        assert!(captured["controls"].as_array().unwrap().is_empty());
        assert_eq!(captured["source_truncated"], true);
        let current = session
            .live_command(
                &json!({}),
                LiveCommand::Read("return __tsNs.remoteHandleCount();".into()),
            )
            .await
            .unwrap();
        assert_eq!(
            current, baseline,
            "unreturned oversized controls must not allocate native leases"
        );
    }
    tool(&mut session, "click", json!({"ref":reference})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"window.kept"})).await,
        1
    );
    tool(&mut session, "close_session", json!({})).await;
}

use super::*;

#[test]
fn row_projection_is_bounded_redacted_and_does_not_publish_remote_handles() {
    let mut session = Session::new();
    assert!(handles("events_read"));
    assert!(handles("events_clear"));
    assert!(!handles("event"));
    for row in [
        json!(null),
        json!({"event":3}),
        json!({"event":"x".repeat(65)}),
        json!({"event":"responsebody"}),
    ] {
        capture_row(&mut session, &row);
    }
    assert!(session.events_read(None).0.is_empty());
    capture_row(
        &mut session,
        &json!({"event":"console","type":"warning","args":[{"id":99}],"ownedArgs":[{"type":"number","text":"42","truncated":false}],"location":{"url":"https://a.test/app.js","lineNumber":2},"target":"page-test"}),
    );
    let rows = session.events_read(None).0;
    let event = rows.last().unwrap();
    assert_eq!(event.target.as_deref(), Some("page-test"));
    let body = event.body.as_ref().unwrap();
    assert_eq!(body["level"], "warning");
    assert_eq!(body["args"][0]["text"], "42");
    assert!(body["args"][0].get("id").is_none());
    assert!(body.get("ownedArgs").is_none());
    assert_eq!(body["location"]["lineNumber"], 2);
    capture_row(
        &mut session,
        &json!({"event":"console","level":"error","args":vec![json!({"id":77});33]}),
    );
    let rows = session.events_read(None).0;
    let body = rows.last().unwrap().body.as_ref().unwrap();
    assert_eq!(body["level"], "error");
    assert_eq!(body["args"], json!([]));
    assert_eq!(body["argsUnavailable"], true);
    assert_eq!(body["argsTruncated"], true);
    capture_row(&mut session, &json!({"event":"console"}));
    assert_eq!(
        session
            .events_read(None)
            .0
            .last()
            .unwrap()
            .body
            .as_ref()
            .unwrap()["level"],
        "log"
    );
    for field in ["headers", "requestHeaders", "responseHeaders"] {
        let mut row =
            json!({"event":"response","body":"secret","bodyBytes":[1,2],"requestBody":"password"});
        row[field] = json!({"COOKIE":"a","Set-Cookie":"b","Authorization":"c","Proxy-Authorization":"d","X-Trace":"kept"});
        capture_row(&mut session, &row);
        let rows = session.events_read(None).0;
        let body = rows.last().unwrap().body.as_ref().unwrap();
        assert_eq!(body[field]["COOKIE"], "<redacted>");
        assert_eq!(body[field]["Set-Cookie"], "<redacted>");
        assert_eq!(body[field]["Authorization"], "<redacted>");
        assert_eq!(body[field]["Proxy-Authorization"], "<redacted>");
        assert_eq!(body[field]["X-Trace"], "kept");
        assert!(body.get("body").is_none());
        assert_eq!(body["requestBodyDropped"], true);
    }
    capture_row(
        &mut session,
        &json!({"event":"pageerror","stack":"x".repeat(MAX_ROW_BYTES)}),
    );
    let rows = session.events_read(None).0;
    let body = rows.last().unwrap().body.as_ref().unwrap();
    assert_eq!(body["truncated"], true);
    assert!(body.to_string().len() < MAX_ROW_BYTES);
}

#[tokio::test]
async fn static_cursor_clear_gap_and_invalid_inputs_are_explicit() {
    let mut session = Session::new();
    assert_eq!(
        run(&mut session, "events_read", &json!({})).await.unwrap()["events"],
        json!([])
    );
    for args in [
        json!({"after":-1}),
        json!({"after":1.5}),
        json!({"after":"1"}),
        json!({"target":"other"}),
        json!({"frame":"other"}),
        json!({"document_generation":1}),
    ] {
        assert!(run(&mut session, "events_read", &args).await.is_err());
    }
    for i in 0..crate::MAX_EVENTS + 2 {
        capture_row(&mut session, &json!({"event":"pageerror","message":i}));
    }
    let first = run(&mut session, "events_read", &json!({"after":0}))
        .await
        .unwrap();
    assert_eq!(first["cursorGap"], true);
    assert_eq!(first["oldestCursor"], 3);
    let cursor = first["nextCursor"].as_u64().unwrap();
    assert_eq!(
        run(&mut session, "events_read", &json!({"after":cursor}))
            .await
            .unwrap()["events"],
        json!([])
    );
    assert_eq!(
        run(&mut session, "events_clear", &json!({})).await.unwrap()["ok"],
        true
    );
    capture_row(
        &mut session,
        &json!({"event":"dialog","messageUnits":[65],"id":"1"}),
    );
    let after = run(&mut session, "events_read", &json!({"after":cursor}))
        .await
        .unwrap();
    assert_eq!(after["events"][0]["kind"], "dialog");
    assert_eq!(after["nextCursor"], cursor + 1);
    assert_eq!(after["cursorGap"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_console_error_and_clear_preserve_owned_arguments_and_location() {
    let mut session = Session::new();
    crate::call_tool(&mut session,"create_page",&json!({"url":"https://events.test/","html":"<script>window.getterCalls=0;console.warn('ready',42,{get secret(){getterCalls++;return 'secret'}})</script><script>throw new Error('native-boom')</script>"})).await.unwrap();
    let first = crate::call_tool(&mut session, "events_read", &json!({}))
        .await
        .unwrap();
    let events = first["events"].as_array().unwrap();
    let console = events
        .iter()
        .find(|event| event["kind"] == "console")
        .expect("native console");
    assert_eq!(console["body"]["level"], "warning");
    assert_eq!(console["body"]["args"][0]["text"], "ready");
    assert_eq!(console["body"]["args"][1]["text"], "42");
    assert_eq!(console["body"]["args"][2]["preview"], "[object]");
    assert!(console["body"]["location"]["url"].is_string());
    assert!(console["target"].is_string());
    let error = events
        .iter()
        .find(|event| event["kind"] == "pageerror")
        .expect("native pageerror");
    assert!(error["body"]["message"]
        .as_str()
        .unwrap()
        .contains("native-boom"));
    assert!(error["body"]["stack"].is_string());
    assert_eq!(
        crate::call_tool(&mut session, "evaluate", &json!({"script":"getterCalls"}))
            .await
            .unwrap(),
        0
    );
    let cursor = first["nextCursor"].clone();
    assert_eq!(
        crate::call_tool(&mut session, "events_read", &json!({"after":cursor}))
            .await
            .unwrap()["events"],
        json!([])
    );
    crate::call_tool(&mut session, "events_clear", &json!({}))
        .await
        .unwrap();
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"console.log('after-clear');true"}),
    )
    .await
    .unwrap();
    let last = crate::call_tool(&mut session, "events_read", &json!({"after":cursor}))
        .await
        .unwrap();
    assert!(last["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["body"]["args"][0]["text"] == "after-clear"));
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    // Historical owned events survive document retirement without touching handles.
    assert!(crate::call_tool(&mut session, "events_read", &json!({}))
        .await
        .is_ok());
}

#[test]
fn nested_and_pair_headers_redact_without_keeping_nested_bodies() {
    let mut row = json!({"event":"response","headers":[["Authorization","secret"],["X-Trace","yes"],["COOKIE"],[],null,[1,2]],"request":{"headers":{"Proxy-Authorization":"secret"},"body":"password","bodyBytes":[1],"requestBody":"secret"},"response":{"headers":[["SET-COOKIE","secret"]],"body":"private","bodyBytes":[2]}});
    redact(&mut row);
    assert_eq!(row["headers"][0][1], "<redacted>");
    assert_eq!(row["headers"][1][1], "yes");
    assert_eq!(
        row["request"]["headers"]["Proxy-Authorization"],
        "<redacted>"
    );
    assert_eq!(row["response"]["headers"][0][1], "<redacted>");
    for child in ["request", "response"] {
        assert!(row[child].get("body").is_none());
        assert!(row[child].get("bodyBytes").is_none());
    }
    assert_eq!(row["request"]["requestBodyDropped"], true);
    for mut row in [
        Value::Null,
        json!({"headers":null,"request":null}),
        json!({"headers":42,"response":false}),
    ] {
        redact(&mut row);
    }
}

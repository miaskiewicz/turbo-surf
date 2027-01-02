use super::*;

#[test]
fn timezone_input_rejects_all_shapes_types_and_explicit_document_scope() {
    for args in [Value::Null, json!([]), json!(false), json!("UTC"), json!(1)] {
        assert!(validate(&args).unwrap_err().contains("object"), "{args}");
    }
    assert!(validate(&json!({}))
        .unwrap_err()
        .contains("requires timezone"));
    for zone in [json!(false), json!(0), json!([]), json!({})] {
        assert!(validate(&json!({"timezone":zone}))
            .unwrap_err()
            .contains("string or null"));
    }
    for field in [
        "target",
        "frame",
        "document_generation",
        "ref",
        "timeout_ms",
        "unexpected",
    ] {
        for value in [Value::Null, json!("chosen"), json!(1)] {
            let args = json!({"timezone":"UTC",field:value});
            let error = validate(&args).unwrap_err();
            assert!(
                error.contains(field) && error.contains("whole session isolate"),
                "{error}"
            );
        }
    }
}

#[test]
fn timezone_input_checks_utf8_bytes_without_guessing_iana_validity() {
    for zone in ["".to_owned(), "a".repeat(257), "é".repeat(129)] {
        assert!(validate(&json!({"timezone":zone}))
            .unwrap_err()
            .contains("1 to 256 bytes"));
    }
    for zone in ["\0", "UTC\0America/New_York", "UTC\0"] {
        assert!(validate(&json!({"timezone":zone}))
            .unwrap_err()
            .contains("NUL"));
    }
    for zone in [
        "UTC".to_owned(),
        "Asia/Kolkata".into(),
        "a".repeat(256),
        "é".repeat(128),
        "not/a/real/zone".into(),
        " UTC ".into(),
    ] {
        assert_eq!(validate(&json!({"timezone":zone})).unwrap(), Some(zone));
    }
    assert_eq!(validate(&json!({"timezone":null})).unwrap(), None);
}

#[test]
fn named_session_bounds_and_public_schema_agree() {
    for name in [Value::Null, json!(false), json!(1), json!([])] {
        assert!(validate(&json!({"timezone":"UTC","session_name":name}))
            .unwrap_err()
            .contains("must be a string"));
    }
    for name in ["".to_owned(), "x".repeat(129)] {
        assert!(validate(&json!({"timezone":null,"session_name":name}))
            .unwrap_err()
            .contains("1 to 128 bytes"));
    }
    for name in ["named".to_owned(), "x".repeat(128)] {
        assert_eq!(
            validate(&json!({"timezone":"UTC","session_name":name})).unwrap(),
            Some("UTC".into())
        );
    }
    let tool = schema();
    assert_eq!(tool["name"], "set_timezone");
    assert_eq!(tool["inputSchema"]["required"], json!(["timezone"]));
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    let props = &tool["inputSchema"]["properties"];
    assert_eq!(props["timezone"]["type"], json!(["string", "null"]));
    assert_eq!(props["timezone"]["minLength"], 1);
    assert_eq!(props["timezone"]["maxLength"], 256);
    assert_eq!(props["session_name"]["maxLength"], 128);
    assert_eq!(props.as_object().unwrap().len(), 2);
}

async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_mcp_inputs_leave_configuration_and_page_state_untouched() {
    let mut session = Session::new();
    session.load("https://timezone.test/", "<body>kept</body>");
    for args in [
        json!({}),
        json!({"timezone":false}),
        json!({"timezone":"UTC","frame":"foreign"}),
    ] {
        assert!(call(&mut session, &args).await.is_err());
        assert!(session.timezone.get().is_none());
        assert!(session.timezone_status.is_none());
        assert_eq!(session.url, "https://timezone.test/");
    }
    let accepted = call(&mut session, &json!({"timezone":"America/New_York"}))
        .await
        .unwrap();
    assert_eq!(accepted["timezone"], "America/New_York");
    assert_eq!(accepted["configuredTimezone"], "America/New_York");
    assert_eq!(accepted["source"], "explicit");
    assert_eq!(accepted["scope"], "isolate");
    for zone in ["Mars/Olympus_Mons", " UTC ", "a".repeat(256).as_str()] {
        assert!(call(&mut session, &json!({"timezone":zone})).await.is_err());
        assert_eq!(session.timezone.get().as_deref(), Some("America/New_York"));
        assert_eq!(session.timezone_status.as_ref(), Some(&accepted));
    }
    let reset = call(&mut session, &json!({"timezone":null})).await.unwrap();
    assert!(session.timezone.get().is_none());
    assert_ne!(reset["source"], "explicit");
    assert_eq!(session.timezone_status.as_ref(), Some(&reset));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_timezones_apply_before_static_scripts_and_stay_isolated() {
    let mut root = Session::new();
    tool(&mut root, "session_create", json!({"name":"east"})).await;
    tool(&mut root, "session_create", json!({"name":"west"})).await;
    tool(
        &mut root,
        "set_timezone",
        json!({"session_name":"east","timezone":"Asia/Kolkata"}),
    )
    .await;
    tool(
        &mut root,
        "set_timezone",
        json!({"session_name":"west","timezone":"America/New_York"}),
    )
    .await;
    assert!(root.timezone.get().is_none());
    for (name, offset) in [("east", -330), ("west", 300)] {
        let session = root.named_sessions.get_mut(name).unwrap();
        session.load("https://timezone.test/", "<body>base</body>");
        let html = session.render_script(
            "<body><script>document.body.setAttribute('data-offset',new Date('2026-01-01T00:00:00Z').getTimezoneOffset())</script></body>",
            "https://timezone.test/",
            "",
        ).await.unwrap();
        assert!(
            html.contains(&format!("data-offset=\"{offset}\"")),
            "{name}: {html}"
        );
        let result = crate::call_tool(
            session,
            "eval_js",
            &json!({"script":"new Date('2026-01-01T00:00:00Z').getTimezoneOffset()"}),
        )
        .await
        .unwrap();
        assert_eq!(result, json!(offset.to_string()), "{name}");
    }
    assert!(crate::call_tool(
        &mut root,
        "set_timezone",
        &json!({"session_name":"missing","timezone":"UTC"})
    )
    .await
    .is_err());
    assert!(crate::call_tool(
        &mut root,
        "set_timezone",
        &json!({"session_name":false,"timezone":"UTC"})
    )
    .await
    .is_err());
    let before = root.named_sessions["west"].timezone_status.clone();
    tool(
        &mut root,
        "set_timezone",
        json!({"session_name":"east","timezone":null}),
    )
    .await;
    assert_eq!(root.named_sessions["west"].timezone_status, before);
    assert_eq!(
        tool(&mut root, "stealth_status", json!({"session_name":"west"})).await["timezone"],
        before.unwrap()
    );
}

struct LocalServer(tokio::task::JoinHandle<()>);
impl Drop for LocalServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn localhost_page() -> (String, LocalServer) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 8192];
            if stream.read(&mut request).await.unwrap_or(0) == 0 {
                continue;
            }
            let body = "<body><script>window.initialOffset=new Date('2026-01-01T00:00:00Z').getTimezoneOffset()</script><iframe srcdoc='<body>child</body>'></iframe></body>";
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (url, LocalServer(task))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn localhost_live_setter_is_isolate_wide_atomic_and_poison_resistant() {
    let (url, server) = localhost_page().await;
    let host_tz = std::env::var_os("TZ");
    let mut session = Session::new();
    let initial = tool(
        &mut session,
        "set_timezone",
        json!({"timezone":"Asia/Kolkata"}),
    )
    .await;
    let opened = tool(&mut session, "create_page", json!({"url":url})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"initialOffset"})).await,
        -330
    );
    let frames = opened["targets"][0]["frames"].as_array().unwrap();
    let frame = frames.iter().find(|frame| frame["main"] == false).unwrap()["id"].clone();
    let changed = tool(
        &mut session,
        "set_timezone",
        json!({"timezone":"America/New_York"}),
    )
    .await;
    assert_ne!(initial["timezone"], changed["timezone"]);
    let probe = "[new Date('2026-01-01T00:00:00Z').getTimezoneOffset(),new Date('2026-07-01T00:00:00Z').getTimezoneOffset(),Intl.DateTimeFormat().resolvedOptions().timeZone]";
    for args in [
        json!({"script":probe}),
        json!({"frame":frame,"script":probe}),
    ] {
        assert_eq!(
            tool(&mut session, "evaluate", args).await,
            json!([300, 240, "America/New_York"])
        );
    }
    tool(
        &mut session,
        "evaluate",
        json!({"script":"Intl.DateTimeFormat=function(){throw Error('poison')};true"}),
    )
    .await;
    let utc = tool(&mut session, "set_timezone", json!({"timezone":"UTC"})).await;
    assert_eq!(utc["timezone"], "UTC");
    assert!(crate::call_tool(
        &mut session,
        "set_timezone",
        &json!({"timezone":"Moon/Crater"})
    )
    .await
    .is_err());
    assert_eq!(
        tool(&mut session, "stealth_status", json!({})).await["timezone"],
        utc
    );
    assert!(crate::call_tool(
        &mut session,
        "set_timezone",
        &json!({"timezone":"UTC","frame":frame})
    )
    .await
    .is_err());
    tool(&mut session, "frame_select", json!({"id":frame})).await;
    let main_frame = frames.iter().find(|frame| frame["main"] == true).unwrap()["id"].clone();
    tool(
        &mut session,
        "evaluate",
        json!({"frame":main_frame,"script":"document.querySelector('iframe').remove();true"}),
    )
    .await;
    assert!(
        crate::call_tool(&mut session, "evaluate", &json!({"script":"true"}))
            .await
            .is_err()
    );
    let despite_stale = tool(
        &mut session,
        "set_timezone",
        json!({"timezone":"Europe/Paris"}),
    )
    .await;
    assert_eq!(despite_stale["timezone"], "Europe/Paris");
    tool(&mut session, "frame_main", json!({})).await;
    let reset = tool(&mut session, "set_timezone", json!({"timezone":null})).await;
    assert_ne!(reset["source"], "explicit");
    assert_eq!(
        tool(&mut session, "stealth_status", json!({})).await["timezone"],
        reset
    );
    tool(&mut session, "close_session", json!({})).await;
    assert!(session.live.is_none());
    assert_eq!(std::env::var_os("TZ"), host_tz);
    drop(server);
}

#[test]
fn committed_selection_clones_share_identity_but_new_sessions_are_independent() {
    let first = Selection::default();
    let clone = first.clone();
    let separate = Selection::default();
    assert!(first.get().is_none());
    clone.set(Some("Asia/Kolkata".into()));
    assert_eq!(first.get().as_deref(), Some("Asia/Kolkata"));
    assert!(separate.get().is_none());
    first.set(Some("UTC".into()));
    assert_eq!(clone.get().as_deref(), Some("UTC"));
    clone.set(None);
    assert!(first.get().is_none());
    let root = Session::new();
    let named = Session::new();
    root.timezone.set(Some("America/New_York".into()));
    assert!(named.timezone.get().is_none());
}

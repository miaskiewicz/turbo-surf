use super::*;
#[test]
fn lifecycle_schema_and_admission_reject_invalid_fields_and_bounds() {
    for name in [
        "auxiliary_state",
        "auxiliary_wait",
        "wait_for_popup",
        "adopt_target",
        "target_history",
        "configure_targets",
    ] {
        assert!(handles(name));
    }
    assert!(!handles("target"));
    for (name, args) in [
        ("bad", json!({})),
        ("auxiliary_state", json!(null)),
        ("auxiliary_state", json!({"bad":true})),
        ("auxiliary_state", json!({"drain":1})),
        ("auxiliary_state", json!({"target":"x"})),
        ("auxiliary_wait", json!({})),
        ("auxiliary_wait", json!({"revision":0})),
        ("auxiliary_wait", json!({"revision":"01"})),
        ("auxiliary_wait", json!({"revision":"18446744073709551616"})),
        ("wait_for_popup", json!({"opener":""})),
        ("wait_for_popup", json!({"opener":1})),
        ("wait_for_popup", json!({"opener":"x".repeat(257)})),
        ("wait_for_popup", json!({"exclude":null})),
        ("wait_for_popup", json!({"exclude":[1]})),
        ("wait_for_popup", json!({"exclude":[""]})),
        ("wait_for_popup", json!({"exclude":["x","x"]})),
        ("wait_for_popup", json!({"exclude":vec!["x";129]})),
        ("adopt_target", json!({})),
        ("adopt_target", json!({"id":"x","select":1})),
        ("adopt_target", json!({"id":"x","frame":"f"})),
        ("configure_targets", json!({})),
        ("configure_targets", json!({"script":1})),
        ("configure_targets", json!({"script":";".repeat(32769)})),
        (
            "configure_targets",
            json!({"script":"","context_wide":true,"target":"x"}),
        ),
        ("target_history", json!({"unknown":false})),
    ] {
        assert!(command(name, &args).is_err(), "{name}: {args}");
    }
    for (name, args) in [
        ("auxiliary_state", json!({})),
        ("auxiliary_state", json!({"drain":true})),
        ("auxiliary_wait", json!({"revision":"0"})),
        ("auxiliary_wait", json!({"revision":u64::MAX.to_string()})),
        (
            "wait_for_popup",
            json!({"opener":"x","url":"about:blank","exclude":["x","y"]}),
        ),
        ("adopt_target", json!({"id":"p"})),
        ("adopt_target", json!({"id":"p","select":true})),
        (
            "target_history",
            json!({"frame":"f","document_generation":1}),
        ),
        ("configure_targets", json!({"script":";".repeat(32768)})),
        (
            "configure_targets",
            json!({"script":"","context_wide":true}),
        ),
    ] {
        assert!(command(name, &args).is_ok(), "{name}");
    }
    let mut schemas_list = vec![];
    schemas(&mut schemas_list);
    assert_eq!(schemas_list.len(), 6);
    assert!(schemas_list
        .iter()
        .all(|schema| schema["inputSchema"]["additionalProperties"] == false));
}

async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} {args}: {error}"))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_popup_wait_adoption_labels_revisions_and_closed_opener_keep_one_owner() {
    let mut session = Session::new();
    let root = tool(&mut session, "create_page", json!({"html":"<p>Root</p>"})).await;
    let before = tool(&mut session, "auxiliary_state", json!({})).await;
    assert_eq!(before["root"], root["target"]);
    assert_eq!(before["closed"], false);
    tool(
        &mut session,
        "evaluate",
        json!({"script":"setTimeout(()=>window.open('about:blank','one'),20);true"}),
    )
    .await;
    let popup = tool(
        &mut session,
        "wait_for_popup",
        json!({"opener":root["target"],"url":"about:blank"}),
    )
    .await;
    assert_ne!(popup["target"], root["target"]);
    assert_eq!(
        session.live.as_ref().unwrap().selected,
        root["target"].as_str().unwrap()
    );
    let changed = tool(
        &mut session,
        "auxiliary_wait",
        json!({"revision":before["revision"]}),
    )
    .await;
    assert_ne!(changed["revision"], before["revision"]);
    let adopted = tool(
        &mut session,
        "adopt_target",
        json!({"id":popup["target"],"label":"docs"}),
    )
    .await;
    assert_eq!(adopted["target"], popup["target"]);
    assert!(adopted.get("cookies").is_none());
    assert_eq!(tool(&mut session,"evaluate",json!({"target":"docs","script":"document.body.textContent='Popup';document.body.textContent"})).await,"Popup");
    assert_eq!(
        tool(&mut session, "adopt_target", json!({"id":"docs"})).await["target"],
        popup["target"]
    );
    tool(&mut session, "close_target", json!({"id":root["target"]})).await;
    assert_eq!(
        tool(
            &mut session,
            "wait_for_popup",
            json!({"opener":root["target"]})
        )
        .await["target"],
        popup["target"]
    );
    tool(
        &mut session,
        "configure_targets",
        json!({"context_wide":true,"script":"window.contextAfterOpenerClose=true"}),
    )
    .await;
    tool(
        &mut session,
        "adopt_target",
        json!({"id":"docs","select":true}),
    )
    .await;
    assert_eq!(
        session.live.as_ref().unwrap().selected,
        popup["target"].as_str().unwrap()
    );
    let drained = tool(&mut session, "auxiliary_state", json!({"drain":true})).await;
    assert!(!drained["events"].as_array().unwrap().is_empty());
    assert!(drained["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["target"].as_str())
        .all(|id| id.starts_with("page-")));
    assert_eq!(
        tool(&mut session, "auxiliary_state", json!({"drain":true})).await["events"],
        json!([])
    );
    tool(&mut session, "close_target", json!({"id":"docs"})).await;
    assert!(
        crate::call_tool(&mut session, "adopt_target", &json!({"id":"docs"}))
            .await
            .is_err()
    );
    tool(&mut session, "close_session", json!({})).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_popup_filters_cancel_timeout_and_invalid_admission_leave_owner_usable() {
    let mut session = Session::new();
    assert!(
        crate::call_tool(&mut session, "auxiliary_state", &json!({}))
            .await
            .unwrap_err()
            .contains("create_page")
    );
    let opened = tool(&mut session, "create_page", json!({"html":"<p>Root</p>"})).await;
    for name in [
        "auxiliary_state",
        "auxiliary_wait",
        "wait_for_popup",
        "adopt_target",
        "target_history",
        "configure_targets",
    ] {
        for timeout in [json!(0), json!(30001), json!(null), json!("5")] {
            let mut args = match name {
                "auxiliary_wait" => json!({"revision":"0"}),
                "adopt_target" => json!({"id":opened["target"]}),
                "configure_targets" => json!({"script":""}),
                _ => json!({}),
            };
            args["timeout_ms"] = timeout;
            assert!(crate::call_tool(&mut session, name, &args)
                .await
                .unwrap_err()
                .contains("timeout_ms"));
        }
    }
    for args in [
        json!({"id":opened["target"],"target":"foreign"}),
        json!({"id":opened["target"],"label":1}),
        json!({"id":"foreign"}),
        json!({"id":opened["target"],"frame":"foreign"}),
    ] {
        assert!(crate::call_tool(&mut session, "adopt_target", &args)
            .await
            .is_err());
    }
    for args in [json!({"opener":"foreign"}), json!({"exclude":["foreign"]})] {
        assert!(crate::call_tool(&mut session, "wait_for_popup", &args)
            .await
            .is_err());
    }
    tool(&mut session,"evaluate",json!({"script":"window.first=window.open('about:blank','one');window.second=window.open('about:blank','two');true"})).await;
    assert!(crate::call_tool(&mut session, "wait_for_popup", &json!({}))
        .await
        .unwrap_err()
        .contains("More than one"));
    let targets = tool(&mut session, "list_targets", json!({})).await;
    let first = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != opened["target"] && row["closed"] == false)
        .unwrap()["id"]
        .clone();
    let only = tool(&mut session, "wait_for_popup", json!({"exclude":[first]})).await;
    assert_ne!(only["target"], first);
    let error = crate::call_tool(
        &mut session,
        "wait_for_popup",
        &json!({"url":"https://never.test/","timeout_ms":20}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("timed out") || error.contains("budget"),
        "{error}"
    );
    let waiting_revision =
        tool(&mut session, "auxiliary_state", json!({})).await["revision"].clone();
    tool(
        &mut session,
        "evaluate",
        json!({"script":"setTimeout(()=>window.open('about:blank','revision-wakeup'),500);true"}),
    )
    .await;
    let awakened = tool(
        &mut session,
        "auxiliary_wait",
        json!({"revision":waiting_revision}),
    )
    .await;
    assert_ne!(awakened["revision"], waiting_revision);
    assert!(awakened["targets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| target["closed"] == false && target["opener"].is_string()));
    let revision = tool(&mut session, "auxiliary_state", json!({})).await["revision"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "auxiliary_wait",
            &json!({"revision":u64::MAX.to_string()})
        )
        .await
        .unwrap_err(),
        "Lifecycle revision is from the future"
    );
    {
        use std::future::Future;
        let actor = session.live.as_ref().unwrap();
        let mut pending = Box::pin(actor.command(
            crate::retained::Address::default(),
            LiveCommand::Targets(Command::Wait { revision }),
            5000,
        ));
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(pending);
    }
    assert!(
        tool(&mut session, "list_targets", json!({"timeout_ms":1000})).await["targets"]
            .as_array()
            .unwrap()
            .len()
            >= 3
    );
    tool(&mut session, "close_session", json!({})).await;
}
async fn local_server() -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                while request.len() < 8192 && !request.ends_with(b"\r\n\r\n") {
                    let mut bytes = [0; 1024];
                    let count = stream.read(&mut bytes).await.unwrap_or(0);
                    if count == 0 {
                        return;
                    }
                    request.extend_from_slice(&bytes[..count]);
                }
                let html = if request.starts_with(b"GET /throw-main ") {
                    "<p>Root-only fixture</p><script>window.pageObserved=true</script>"
                } else {
                    "<p>Local document</p><iframe id=child name=child srcdoc='<p>Child</p>'></iframe><script>window.pageObserved=[typeof cfg,typeof registered];window.pageCfg=typeof cfg==='undefined'?null:cfg.slice();</script>"
                };
                let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",html.len(),html);
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    (base, task)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn localhost_target_history_and_future_configuration_preserve_private_and_registered_hooks() {
    let (base, server) = local_server().await;
    let mut session = Session::new();
    let opened = tool(
        &mut session,
        "create_page",
        json!({"url":format!("{base}/one")}),
    )
    .await;
    let registered = tool(
        &mut session,
        "init_script_add",
        json!({"script":"window.registered=true"}),
    )
    .await;
    tool(
        &mut session,
        "configure_targets",
        json!({"context_wide":true,"script":"window.cfg=['context']"}),
    )
    .await;
    tool(
        &mut session,
        "configure_targets",
        json!({"script":"window.cfg.push('target1')"}),
    )
    .await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"typeof cfg"})).await,
        "undefined"
    );
    tool(
        &mut session,
        "goto",
        json!({"url":format!("{base}/two"),"target":opened["target"]}),
    )
    .await;
    let diagnostic=tool(&mut session,"evaluate",json!({"script":"({result:[globalThis.pageObserved,globalThis.pageCfg,typeof __tsNs],href:location.href,readyState:document.readyState,html:document.documentElement.outerHTML,cfg:typeof cfg==='undefined'?null:cfg,registered:typeof registered,pageObservedType:typeof pageObserved,pageCfgType:typeof pageCfg})"})).await;
    let expected = json!([["object", "boolean"], ["context", "target1"], "undefined"]);
    let events = if diagnostic["result"] != expected {
        tool(&mut session, "events_read", json!({})).await
    } else {
        json!([])
    };
    assert_eq!(
        diagnostic["result"], expected,
        "post-goto diagnostic={diagnostic}; events={events}"
    );
    assert_eq!(
        diagnostic["readyState"], "complete",
        "goto promised load: {diagnostic}"
    );
    let history = tool(&mut session, "target_history", json!({})).await;
    assert!(history["history"]["entries"].as_array().unwrap().len() >= 2);
    assert_eq!(
        history["history"]["entries"][history["history"]["index"].as_u64().unwrap() as usize]
            ["url"],
        format!("{base}/two")
    );
    tool(
        &mut session,
        "evaluate",
        json!({"script":"history.pushState({secret:'never in metadata'},'', '#local');true"}),
    )
    .await;
    let local = tool(&mut session, "target_history", json!({})).await;
    assert!(!local.to_string().contains("never in metadata"));
    assert!(local["history"]["entries"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["url"]
        .as_str()
        .unwrap()
        .ends_with("#local"));
    tool(&mut session, "go_back", json!({})).await;
    tool(&mut session, "go_forward", json!({})).await;
    tool(
        &mut session,
        "configure_targets",
        json!({"script":"window.cfg.push('target2')"}),
    )
    .await;
    tool(&mut session, "goto", json!({"url":format!("{base}/three")})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"pageCfg"})).await,
        json!(["context", "target2"])
    );
    assert!(crate::call_tool(
        &mut session,
        "configure_targets",
        &json!({"script":"let =;"})
    )
    .await
    .is_err());
    tool(
        &mut session,
        "configure_targets",
        json!({"context_wide":true,"script":"let crossScope=1;window.cfg=['context']"}),
    )
    .await;
    assert!(crate::call_tool(
        &mut session,
        "configure_targets",
        &json!({"script":"let crossScope=2;window.cfg.push('bad')"})
    )
    .await
    .unwrap_err()
    .contains("syntax"));
    tool(&mut session, "goto", json!({"url":format!("{base}/four")})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"pageCfg"})).await,
        json!(["context", "target2"])
    );
    tool(&mut session, "configure_targets", json!({"script":""})).await;
    tool(&mut session, "goto", json!({"url":format!("{base}/five")})).await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":"pageCfg"})).await,
        json!(["context"])
    );
    tool(
        &mut session,
        "configure_targets",
        json!({"context_wide":true,"script":""}),
    )
    .await;
    tool(&mut session, "goto", json!({"url":format!("{base}/six")})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"[typeof cfg,registered]"})
        )
        .await,
        json!(["undefined", true])
    );
    tool(
        &mut session,
        "init_script_remove",
        json!({"id":registered["id"]}),
    )
    .await;
    tool(&mut session, "goto", json!({"url":format!("{base}/seven")})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"typeof registered"})
        )
        .await,
        "undefined"
    );
    tool(
        &mut session,
        "configure_targets",
        json!({"script":"throw Error('configured-target-fixture')"}),
    )
    .await;
    let error = crate::call_tool(
        &mut session,
        "goto",
        &json!({"url":format!("{base}/throw")}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("Configured guest init failed"), "{error}");
    assert!(
        error.contains("configured-target-fixture"),
        "actual guest cause missing: {error}"
    );
    tool(&mut session, "configure_targets", json!({"script":""})).await;
    tool(
        &mut session,
        "goto",
        json!({"url":format!("{base}/recovered")}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"[document.readyState,typeof pageObserved]"})
        )
        .await,
        json!(["complete", "object"])
    );
    // No parsed child can throw before this main-document bootstrap.
    tool(
        &mut session,
        "configure_targets",
        json!({"script":"throw Error('configured-root-fixture')"}),
    )
    .await;
    let root_error = crate::call_tool(
        &mut session,
        "goto",
        &json!({"url":format!("{base}/throw-main")}),
    )
    .await
    .unwrap_err();
    assert!(
        root_error.contains("Configured guest init failed:"),
        "main classification missing: {root_error}"
    );
    assert!(
        root_error.contains("configured-root-fixture"),
        "actual main guest cause missing: {root_error}"
    );
    tool(&mut session, "configure_targets", json!({"script":""})).await;
    tool(
        &mut session,
        "goto",
        json!({"url":format!("{base}/recovered-main")}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"[document.readyState,typeof pageObserved]"})
        )
        .await,
        json!(["complete", "object"])
    );
    tool(&mut session, "close_session", json!({})).await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn localhost_frame_metadata_and_named_sessions_never_borrow_foreign_history() {
    let (base, server) = local_server().await;
    let mut session = Session::new();
    let opened = tool(
        &mut session,
        "create_page",
        json!({"url":format!("{base}/root")}),
    )
    .await;
    let child = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let before = tool(&mut session, "target_history", json!({"frame":child})).await;
    assert_eq!(before["history"]["kind"], "addressed-frame");
    let navigated = tool(
        &mut session,
        "goto",
        json!({"frame":child,"url":format!("{base}/child-new")}),
    )
    .await;
    let current = navigated["frame"].clone();
    if current != child {
        assert!(
            crate::call_tool(&mut session, "target_history", &json!({"frame":child}))
                .await
                .is_err()
        );
    }
    tool(&mut session,"evaluate",json!({"frame":current,"script":"history.pushState({private:'child-secret'},'', '#local');true"})).await;
    let history = tool(&mut session, "target_history", json!({"frame":current})).await;
    assert_eq!(history["scope"]["frame"], current);
    assert!(history["history"]["responses"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["url"] == format!("{base}/child-new")));
    assert!(
        history["history"]["local"]["entries"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
    assert!(!history.to_string().contains("child-secret"));
    tool(&mut session, "go_back", json!({"frame":current})).await;
    let back = tool(&mut session, "target_history", json!({"frame":current})).await;
    assert!(
        back["history"]["local"]["index"].as_u64().unwrap()
            < history["history"]["local"]["index"].as_u64().unwrap()
    );
    tool(&mut session, "go_forward", json!({"frame":current})).await;
    assert_eq!(
        tool(&mut session, "target_history", json!({"frame":current})).await["history"]["local"]
            ["index"],
        history["history"]["local"]["index"]
    );
    assert!(crate::call_tool(
        &mut session,
        "target_history",
        &json!({"document_generation":u64::MAX})
    )
    .await
    .is_err());
    tool(&mut session, "session_create", json!({"name":"other"})).await;
    let other = tool(
        &mut session,
        "create_page",
        json!({"session_name":"other","html":"<p>Other</p>","label":"docs"}),
    )
    .await;
    let isolated = tool(
        &mut session,
        "target_history",
        json!({"session_name":"other","target":"docs"}),
    )
    .await;
    assert_eq!(isolated["scope"]["target"], other["target"]);
    assert_ne!(other["target"], opened["target"]);
    assert!(crate::call_tool(
        &mut session,
        "target_history",
        &json!({"session_name":"other","target":opened["target"]})
    )
    .await
    .is_err());
    assert!(crate::call_tool(
        &mut session,
        "target_history",
        &json!({"target":other["target"]})
    )
    .await
    .is_err());
    tool(&mut session, "session_delete", json!({"name":"other"})).await;
    assert_eq!(
        tool(&mut session, "target_history", json!({})).await["scope"]["target"],
        opened["target"]
    );
    tool(&mut session, "close_session", json!({})).await;
    server.abort();
}

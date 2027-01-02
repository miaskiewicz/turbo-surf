use super::*;
#[test]
fn labels_are_bounded_unique_session_owned_and_tombstoned_until_owner_clear() {
    let state = AddressState::default();
    assert!(state.validate_label(&json!({})).unwrap().is_none());
    for label in [
        json!(null),
        json!(false),
        json!(""),
        json!("   "),
        json!("x".repeat(129)),
        json!("page-reserved"),
        json!("frame-reserved"),
    ] {
        assert!(state.validate_label(&json!({"label":label})).is_err());
    }
    let label = state.validate_label(&json!({"label":"docs"})).unwrap();
    state.attach(label.as_deref(), "page-a-1").unwrap();
    assert_eq!(state.resolve_id("docs").unwrap(), "page-a-1");
    assert_eq!(state.resolve_id("page-other-2").unwrap(), "page-other-2");
    assert!(state.resolve_id("").is_err());
    assert!(state.resolve_id(&"x".repeat(1025)).is_err());
    assert!(state.attach(Some("docs"), "page-a-2").is_err());
    state.attach(None, "page-a-2").unwrap();
    let mut list = json!({"targets":[{"id":"page-a-1"},{"id":"page-a-2"}]});
    state.decorate(&mut list).unwrap();
    assert_eq!(list["targets"][0]["labels"], json!(["docs"]));
    assert_eq!(list["targets"][1]["labels"], json!([]));
    state.decorate(&mut json!({})).unwrap();
    state.retire("page-a-1").unwrap();
    assert_eq!(state.resolve_id("docs").unwrap(), "page-a-1");
    assert!(state.attach(Some("docs"), "page-new-1").is_err());
    let other = AddressState::default();
    other.attach(Some("docs"), "page-b-1").unwrap();
    assert_eq!(other.resolve_id("docs").unwrap(), "page-b-1");
    for i in 1..64 {
        state
            .attach(Some(&format!("label{i}")), "page-a-1")
            .unwrap();
    }
    assert!(state.attach(Some("too-many"), "page-a-1").is_err());
    state.clear().unwrap();
    state.attach(Some("docs"), "page-new-1").unwrap();
}
#[test]
fn normalization_is_scope_bound_and_explicit_addresses_override_the_saved_frame() {
    let session = Session::new();
    session
        .target_address
        .attach(Some("docs"), "page-a")
        .unwrap();
    session
        .target_address
        .select(
            &json!({"target":"page-a","frame":"frame-child","document_generation":7}),
            false,
        )
        .unwrap();
    let result = normalize(&session, "html", &json!({"target":"docs"})).unwrap();
    assert_eq!(
        result,
        json!({"target":"page-a","frame":"frame-child","document_generation":7})
    );
    for args in [
        json!({"target":"docs","frame":"explicit"}),
        json!({"target":"docs","document_generation":9}),
        json!({"target":"docs","ref":"cached:e1"}),
        json!({"target":"page-b"}),
    ] {
        let result = normalize(&session, "html", &args).unwrap();
        assert_ne!(result.get("frame"), Some(&json!("frame-child")));
    }
    for name in [
        "frame_main",
        "events_read",
        "events_clear",
        "get_cookies",
        "create_page",
        "list_targets",
        "auxiliary_state",
        "configure_targets",
        "artifact_read",
        "unknown_future_tool",
    ] {
        assert!(
            normalize(&session, name, &json!({"target":"docs"}))
                .unwrap()
                .get("frame")
                .is_none(),
            "{name}"
        );
    }
    for name in ["select_target", "close_target", "adopt_target"] {
        assert_eq!(
            normalize(&session, name, &json!({"id":"docs"})).unwrap()["id"],
            "page-a"
        );
    }
    assert_eq!(
        normalize(&session, "close_actor", &json!({"id":"opening-token"})).unwrap()["id"],
        "opening-token"
    );
    assert_eq!(
        normalize(
            &session,
            "wait_for_popup",
            &json!({"opener":"docs","exclude":["docs"]})
        )
        .unwrap(),
        json!({"opener":"page-a","exclude":["page-a"]})
    );
    for args in [
        json!({"target":1}),
        json!({"exclude":1}),
        json!({"exclude":[false]}),
        json!({"exclude":vec!["x";129]}),
    ] {
        assert!(normalize(&session, "wait_for_popup", &args).is_err());
    }
    assert!(normalize(&session, "html", &Value::Null).is_err());
    assert!(session.target_address.select(&json!({}), false).is_err());
    session.target_address.retire("page-b").unwrap();
    assert!(session.target_address.state().unwrap().frame.is_some());
    session.target_address.retire("page-a").unwrap();
    assert!(session.target_address.state().unwrap().frame.is_none());
    session.target_address.clear_frame().unwrap();
}
#[test]
fn frame_query_admission_and_schemas_keep_one_explicit_selector() {
    assert!(handles("frame_select"));
    assert!(handles("frame_main"));
    assert!(!handles("frame_other"));
    assert!(query("frame_main", &json!({})).is_ok());
    for args in [
        json!({"frame":"old"}),
        json!({"document_generation":1}),
        json!({"selector":"iframe"}),
    ] {
        assert!(query("frame_main", &args).is_err());
    }
    for args in [
        json!({}),
        json!({"selector":""}),
        json!({"selector":"a","name":"b"}),
        json!({"name":1}),
        json!({"url":"x".repeat(8193)}),
        json!({"handle":0}),
        json!({"handle":u64::MAX}),
        json!({"id":"frame-one","frame":"frame-other"}),
    ] {
        assert!(query("frame_select", &args).is_err());
    }
    for args in [
        json!({"selector":"iframe"}),
        json!({"name":"child"}),
        json!({"url":"about:srcdoc"}),
        json!({"id":"frame-valid"}),
        json!({"handle":1}),
    ] {
        assert!(query("frame_select", &args).is_ok());
    }
    let mut list = vec![];
    schemas(&mut list);
    assert_eq!(list.len(), 2);
    for name in [
        "html",
        "snapshot",
        "screenshot",
        "click",
        "evaluate",
        "goto",
        "go_back",
        "go_forward",
        "reload",
        "target_history",
        "frame_select",
        "get_styles",
        "network_read",
        "network_body",
        "network_state",
        "clipboard",
    ] {
        assert!(document_tool(name), "{name}");
    }
}
async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_frame_selection_uses_selector_name_url_ref_and_main_recovery_without_parent_leakage(
) {
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"label":"docs","url":"https://frame-label.test/","html":r#"<h1>Root</h1><iframe id=child data-testid=frame name=unique srcdoc="<h1>Child</h1><button>Inner</button>"></iframe>"#})).await;
    let selected = tool(&mut session, "frame_select", json!({"selector":"#child"})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Child"
    );
    assert!(tool(&mut session, "html", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("Child"));
    assert_eq!(tool(&mut session,"evaluate",json!({"target":"docs","frame":selected["frame"],"script":"document.querySelector('h1').textContent"})).await,"Child");
    tool(&mut session, "frame_main", json!({"target":"docs"})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Root"
    );
    let by_id = tool(
        &mut session,
        "frame_select",
        json!({"id":selected["frame"]}),
    )
    .await;
    assert_eq!(by_id["frame"], selected["frame"]);
    assert_eq!(by_id["main"], false);
    tool(&mut session, "frame_main", json!({})).await;
    assert!(
        crate::call_tool(&mut session, "frame_select", &json!({"unexpected":true}))
            .await
            .unwrap_err()
            .contains("Unknown frame argument")
    );
    assert!(crate::call_tool(
        &mut session,
        "frame_select",
        &json!({"target":false,"selector":"iframe"})
    )
    .await
    .unwrap_err()
    .contains("target must be a string"));
    tool(&mut session, "frame_select", json!({"name":"unique"})).await;
    assert!(tool(&mut session, "text", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("Child"));
    tool(&mut session, "frame_main", json!({})).await;
    tool(&mut session, "frame_select", json!({"url":selected["url"]})).await;
    tool(&mut session, "frame_main", json!({})).await;
    let found = tool(&mut session, "get_by", json!({"testId":"frame"})).await;
    let reference = found[0]["ref"].clone();
    tool(&mut session, "frame_select", json!({"ref":reference})).await;
    assert!(crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"frame":"bad-frame","script":"0"})
    )
    .await
    .is_err());
    tool(&mut session, "frame_main", json!({})).await;
    let root = tool(&mut session, "list_targets", json!({})).await["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == true)
        .unwrap()["id"]
        .clone();
    tool(&mut session, "frame_select", json!({"name":"unique"})).await;
    tool(
        &mut session,
        "evaluate",
        json!({"frame":root,"script":"document.querySelector('#child').remove();true"}),
    )
    .await;
    assert!(crate::call_tool(&mut session, "text", &json!({}))
        .await
        .is_err());
    tool(&mut session, "frame_main", json!({})).await;
    assert!(tool(&mut session, "text", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("Root"));
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_ambiguous_and_foreign_selection_do_not_mutate_state_and_labels_are_session_owned() {
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"label":"docs","url":"https://labels.test/","html":"<h1>Root</h1><iframe name=dup srcdoc='<p>One</p>'></iframe><iframe name=dup srcdoc='<p>Two</p>'></iframe>"})).await;
    for args in [
        json!({"name":"dup"}),
        json!({"url":"about:srcdoc"}),
        json!({"selector":"iframe"}),
        json!({"selector":"h1"}),
        json!({"selector":"["}),
        json!({"id":"frame-foreign"}),
        json!({"target":"foreign","name":"dup"}),
        json!({"selector":"iframe","document_generation":u64::MAX}),
    ] {
        assert!(
            crate::call_tool(&mut session, "frame_select", &args)
                .await
                .is_err(),
            "{args}"
        );
        assert!(session.target_address.state().unwrap().frame.is_none());
    }
    let listed = tool(&mut session, "list_targets", json!({})).await;
    assert_eq!(listed["targets"][0]["labels"], json!(["docs"]));
    let target = listed["targets"][0]["id"].clone();
    tool(&mut session, "select_target", json!({"id":"docs"})).await;
    assert_eq!(
        session.live.as_ref().unwrap().selected,
        target.as_str().unwrap()
    );
    tool(
        &mut session,
        "dialog_configure",
        json!({"target":"docs","enabled":true}),
    )
    .await;
    tool(&mut session, "session_create", json!({"name":"other"})).await;
    tool(
        &mut session,
        "create_page",
        json!({"session_name":"other","label":"docs","html":"<h1>Other</h1>"}),
    )
    .await;
    assert!(tool(
        &mut session,
        "html",
        json!({"session_name":"other","target":"docs"})
    )
    .await
    .as_str()
    .unwrap()
    .contains("Other"));
    assert!(tool(&mut session, "html", json!({"target":"docs"}))
        .await
        .as_str()
        .unwrap()
        .contains("Root"));
    tool(
        &mut session,
        "close_session",
        json!({"session_name":"other"}),
    )
    .await;
    tool(&mut session, "close_target", json!({"id":"docs"})).await;
    assert!(crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"target":"docs","script":"1"})
    )
    .await
    .is_err());
    assert!(session
        .target_address
        .attach(Some("docs"), "page-replacement")
        .is_err());
    tool(&mut session, "close_session", json!({})).await;
    tool(
        &mut session,
        "create_page",
        json!({"label":"docs","html":"<h1>Fresh</h1>"}),
    )
    .await;
    assert_ne!(
        session.live.as_ref().unwrap().selected,
        target.as_str().unwrap()
    );
    tool(&mut session, "close_session", json!({})).await;
}

struct FrameSite {
    base: String,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for FrameSite {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn frame_site(root_html: Option<String>) -> FrameSite {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = vec![];
            loop {
                let mut chunk = [0; 2048];
                let size = socket.read(&mut chunk).await.unwrap();
                assert!(size > 0, "request ended before its header");
                request.extend_from_slice(&chunk[..size]);
                assert!(
                    request.len() <= 8192,
                    "fixture request header exceeded limit"
                );
                if request.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let second = request.starts_with(b"GET /two ");
            let html = root_html.clone().unwrap_or_else(|| {
                if second {
                    "<h1>Child Two</h1><button>Child Control</button>".into()
                } else {
                    "<h1>Child One</h1><button>Child Control</button>".into()
                }
            });
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",html.len(),html);
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    FrameSite { base, task }
}
async fn parent_sop_denial(session: &mut Session, root_frame: &Value) {
    let result = tool(session,"evaluate",json!({"frame":root_frame,"script":"(()=>{try{return document.querySelector('iframe').contentWindow.document.body.textContent}catch(error){return error.name}})()"})).await;
    assert_eq!(
        result, "SecurityError",
        "host selection must not relax the parent page's SOP"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_cross_origin_frame_leases_rotate_and_old_root_refs_override_child_defaults() {
    let mut child = frame_site(None).await;
    let mut root = frame_site(Some(format!("<h1>Root</h1><button data-testid=root onclick='window.rootClicks++'>Root Control</button><script>window.rootClicks=0</script><iframe name=remote src='{}one'></iframe>",child.base))).await;
    assert_ne!(root.base, child.base, "fixture needs two real origins");
    let mut session = Session::new();
    let opened = tool(&mut session, "create_page", json!({"url":root.base})).await;
    let root_frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == true)
        .unwrap()["id"]
        .clone();
    let controls = tool(&mut session, "get_by", json!({"testId":"root"})).await;
    let root_ref = controls[0]["ref"].clone();
    parent_sop_denial(&mut session, &root_frame).await;
    let root_cache = (
        session.url.clone(),
        crate::serialize_doc(session.tree.as_ref().unwrap()),
        session.dom_history.len(),
        session.canvas_history.len(),
        session.canvases.clone(),
        session.live_paint_html.clone(),
    );
    let selected = tool(&mut session, "frame_select", json!({"selector":"iframe"})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Child One"
    );
    tool(&mut session, "click", json!({"ref":root_ref})).await;
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"frame":root_frame,"script":"rootClicks"})
        )
        .await,
        1,
        "old root ref must override the selected child scope"
    );
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Child One",
        "one-off root ref must not mutate the selected frame"
    );
    parent_sop_denial(&mut session, &root_frame).await;
    tool(
        &mut session,
        "goto",
        json!({"url":format!("{}two",child.base)}),
    )
    .await;
    let error = crate::call_tool(&mut session, "html", &json!({}))
        .await
        .unwrap_err()
        .to_ascii_lowercase();
    assert!(
        error.contains("frame") || error.contains("stale"),
        "{error}"
    );
    let targets = tool(&mut session, "list_targets", json!({})).await;
    let replacement = targets["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["url"] == format!("{}two", child.base))
        .expect("actual replacement child document");
    assert_ne!(replacement["id"], selected["frame"]);
    assert_ne!(
        replacement["document_generation"],
        selected["document_generation"]
    );
    let new_frame = replacement["id"].clone();
    tool(&mut session, "frame_main", json!({})).await;
    // Inspect the cached root before any main-document read can refresh and hide it.
    assert_eq!(
        session.url, root_cache.0,
        "child navigation replaced the root URL cache"
    );
    assert_eq!(
        crate::serialize_doc(session.tree.as_ref().unwrap()),
        root_cache.1,
        "child navigation replaced the root DOM cache"
    );
    assert_eq!(
        session.dom_history.len(),
        root_cache.2,
        "child navigation polluted root DOM history"
    );
    assert_eq!(
        session.canvas_history.len(),
        root_cache.3,
        "child navigation polluted root canvas history"
    );
    assert!(
        session.canvases.as_ref() == root_cache.4.as_ref(),
        "child navigation replaced root canvas contents"
    );
    assert_eq!(
        session.live_paint_html, root_cache.5,
        "child navigation replaced root paint projection"
    );
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Root",
        "child navigation must not replace the parent Page"
    );
    let reselected = tool(
        &mut session,
        "frame_select",
        json!({"url":format!("{}two",child.base)}),
    )
    .await;
    assert_eq!(reselected["frame"], new_frame);
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('h1').textContent"})
        )
        .await,
        "Child Two"
    );
    parent_sop_denial(&mut session, &root_frame).await;
    tool(&mut session, "close_session", json!({})).await;
    root.task.abort();
    child.task.abort();
    let _ = (&mut root.task).await;
    let _ = (&mut child.task).await;
}

fn assert_explicit_main_cache(session: &Session, receipt: &Value, url: &str, text: &str) {
    assert_eq!(
        receipt["main"], true,
        "navigation receipt must identify the actual main document"
    );
    assert_eq!(
        session.url, url,
        "explicit-main navigation must refresh the URL cache"
    );
    assert!(
        crate::serialize_doc(session.tree.as_ref().unwrap()).contains(text),
        "explicit-main navigation left stale cached DOM"
    );
    assert!(
        session.dom_history.last().unwrap().contains(text),
        "explicit-main navigation left stale root history"
    );
    assert!(
        session.live_paint_html.as_ref().unwrap().contains(text),
        "explicit-main navigation left stale root paint projection"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_explicit_main_frame_navigation_refreshes_root_cache_without_a_followup_read() {
    let mut site = frame_site(None).await;
    let one = format!("{}one", site.base);
    let two = format!("{}two", site.base);
    let mut session = Session::new();
    let opened = tool(&mut session, "create_page", json!({"url":one})).await;
    let root_frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == true)
        .unwrap()["id"]
        .clone();
    let before = session.dom_history.len();
    let navigated = tool(&mut session, "goto", json!({"frame":root_frame,"url":two})).await;
    assert_explicit_main_cache(&session, &navigated, &two, "Child Two");
    assert!(session.dom_history.len() > before);
    // Prime a different live/cached root before reload so stale adoption cannot pass.
    tool(&mut session,"evaluate",json!({"frame":navigated["frame"],"script":"document.querySelector('h1').textContent='BeforeReload';true"})).await;
    tool(&mut session, "html", json!({})).await;
    assert!(crate::serialize_doc(session.tree.as_ref().unwrap()).contains("BeforeReload"));
    let before = session.dom_history.len();
    let reloaded = tool(&mut session, "reload", json!({"frame":navigated["frame"]})).await;
    assert_explicit_main_cache(&session, &reloaded, &two, "Child Two");
    assert!(session.dom_history.len() > before);
    let before = session.dom_history.len();
    let back = tool(&mut session, "go_back", json!({"frame":reloaded["frame"]})).await;
    assert_explicit_main_cache(&session, &back, &one, "Child One");
    assert!(session.dom_history.len() > before);
    let before = session.dom_history.len();
    let forward = tool(&mut session, "go_forward", json!({"frame":back["frame"]})).await;
    assert_explicit_main_cache(&session, &forward, &two, "Child Two");
    assert!(session.dom_history.len() > before);
    tool(&mut session, "close_session", json!({})).await;
    site.task.abort();
    let _ = (&mut site.task).await;
}

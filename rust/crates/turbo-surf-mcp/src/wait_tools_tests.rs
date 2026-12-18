use super::*;

#[test]
fn parser_covers_tool_kinds_expression_bounds_and_invalid_arguments() {
    for name in [
        "wait_for_function",
        "initial_hydration_status",
        "continue_initial_hydration",
    ] {
        assert!(handles(name));
    }
    assert!(!handles("wait_for_selector"));
    for args in [
        json!({}),
        json!({"expr":null}),
        json!({"expr":1}),
        json!({"expr":""}),
        json!({"expr":" \n\t"}),
        json!({"expr":"x".repeat(MAX_EXPRESSION+1)}),
    ] {
        assert!(command("wait_for_function", &args).is_err());
    }
    let source = "x".repeat(MAX_EXPRESSION);
    assert!(
        matches!(command("wait_for_function", &json!({"expr":source})).unwrap(), LiveCommand::Wait(Wait::Function(value)) if value.len()==MAX_EXPRESSION)
    );
    assert!(matches!(
        command("initial_hydration_status", &json!({})).unwrap(),
        LiveCommand::InitialHydration(false)
    ));
    assert!(matches!(
        command("continue_initial_hydration", &json!({})).unwrap(),
        LiveCommand::InitialHydration(true)
    ));
    assert!(command("unknown", &json!({})).is_err());
    assert_eq!(predicate("false // comment"),"(async()=>{const candidate=(false // comment\n);return !!(await (typeof candidate==='function'?candidate():candidate));})()");
}

#[test]
fn schemas_advertise_only_predicate_expression_requirements() {
    let mut list = Vec::new();
    schemas(&mut list);
    assert_eq!(list.len(), 3);
    for tool in &list {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["timeout_ms"]["maximum"], 30000);
        if tool["name"] == "wait_for_function" {
            assert_eq!(schema["required"], json!(["expr"]));
            assert_eq!(schema["properties"]["expr"]["maxLength"], MAX_EXPRESSION);
        } else {
            assert_eq!(schema["required"], json!([]));
            assert!(schema["properties"].get("expr").is_none());
        }
    }
}

async fn call(session: &mut Session, name: &str, args: Value) -> Result<Value, String> {
    crate::call_tool(session, name, &args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn predicate_waits_use_real_values_functions_promises_errors_and_deadlines() {
    let mut session = Session::new();
    assert!(
        run(&mut session, "wait_for_function", &json!({"expr":"true"}))
            .await
            .unwrap_err()
            .contains("create_page")
    );
    call(
        &mut session,
        "create_page",
        json!({"html":"<div id=state>idle</div>"}),
    )
    .await
    .unwrap();
    for expr in [
        "true",
        "1",
        "({ready:true})",
        "()=>true",
        "Promise.resolve(true)",
        "async()=>true",
        "new Promise(resolve=>setTimeout(()=>resolve(true),10))",
        "()=>Promise.resolve(\"ready\")",
    ] {
        let result = call(&mut session, "wait_for_function", json!({"expr":expr}))
            .await
            .unwrap();
        assert!(result["html"].as_str().unwrap().contains("idle"));
        assert!(result.get("cookies").is_none());
        assert!(result.get("_canvas_frames").is_none());
    }
    call(&mut session,"evaluate",json!({"script":"window.polls=0;setTimeout(()=>{document.querySelector('#state').textContent='ready'},20);true"})).await.unwrap();
    let result=call(&mut session,"wait_for_function",json!({"expr":"()=>{window.polls++;return document.querySelector('#state').textContent==='ready'}"})).await.unwrap();
    assert!(result["html"].as_str().unwrap().contains("ready"));
    for expr in [
        "false",
        "()=>0",
        "Promise.resolve(false)",
        "new Promise(()=>{})",
    ] {
        assert!(
            call(
                &mut session,
                "wait_for_function",
                json!({"expr":expr,"timeout_ms":30})
            )
            .await
            .is_err(),
            "{expr}"
        );
    }
    for expr in [
        "(()=>{throw new Error('predicate exploded')})()",
        "Promise.reject(new Error('predicate rejected'))",
        "(",
    ] {
        assert!(
            call(
                &mut session,
                "wait_for_function",
                json!({"expr":expr,"timeout_ms":100})
            )
            .await
            .is_err(),
            "{expr}"
        );
    }
    call(&mut session, "wait_for_function", json!({"expr":"true"}))
        .await
        .unwrap();
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hydration_reports_native_initial_capture_and_continues_once() {
    let mut session = Session::new();
    let opened = call(&mut session, "create_page", json!({"html":"<p>ready</p>"}))
        .await
        .unwrap();
    let status = call(&mut session, "initial_hydration_status", json!({}))
        .await
        .unwrap();
    assert_eq!(status["timedOut"], false);
    assert!(status["initialProgress"]["phase"].is_string());
    let continued = call(&mut session, "continue_initial_hydration", json!({}))
        .await
        .unwrap();
    assert_eq!(continued["outcome"], "reached");
    assert!(call(&mut session, "continue_initial_hydration", json!({}))
        .await
        .is_err());
    assert!(call(
        &mut session,
        "initial_hydration_status",
        json!({"document_generation":opened["document_generation"].as_u64().unwrap()+1})
    )
    .await
    .is_err());
    assert!(call(
        &mut session,
        "initial_hydration_status",
        json!({"target":"foreign"})
    )
    .await
    .is_err());
    call(
        &mut session,
        "evaluate",
        json!({"script":"window.open('about:blank');true"}),
    )
    .await
    .unwrap();
    let targets = call(&mut session, "list_targets", json!({})).await.unwrap();
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["id"] != opened["target"])
        .unwrap()["id"]
        .clone();
    for name in ["initial_hydration_status", "continue_initial_hydration"] {
        assert!(call(&mut session, name, json!({"target":popup}))
            .await
            .unwrap_err()
            .contains("actor root main frame"));
    }
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
    assert!(call(&mut session, "initial_hydration_status", json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn predicate_waits_keep_frame_scope_and_release_canceled_polling() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/","html":r#"<div id=state>root</div><iframe srcdoc="<p id=state>child</p>"></iframe>"#})).await.unwrap();
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let child = call(
        &mut session,
        "wait_for_function",
        json!({"frame":frame,"expr":"document.querySelector('#state').textContent==='child'"}),
    )
    .await
    .unwrap();
    assert_eq!(child["frame"], frame);
    assert!(call(
        &mut session,
        "wait_for_function",
        json!({"expr":"document.querySelector('#state').textContent==='child'","timeout_ms":30})
    )
    .await
    .is_err());
    for name in ["initial_hydration_status", "continue_initial_hydration"] {
        assert!(call(&mut session, name, json!({"frame":frame}))
            .await
            .unwrap_err()
            .contains("actor root main frame"));
    }
    let canceled=tokio::time::timeout(std::time::Duration::from_millis(20),call(&mut session,"wait_for_function",json!({"expr":"()=>{window.canceledPolls=(window.canceledPolls||0)+1;return false}","timeout_ms":1000}))).await;
    assert!(canceled.is_err());
    let first = call(
        &mut session,
        "evaluate",
        json!({"script":"window.canceledPolls"}),
    )
    .await
    .unwrap();
    let second = call(
        &mut session,
        "evaluate",
        json!({"script":"window.canceledPolls"}),
    )
    .await
    .unwrap();
    assert_eq!(first, second);
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('iframe').remove();true"}),
    )
    .await
    .unwrap();
    assert!(call(
        &mut session,
        "wait_for_function",
        json!({"frame":frame,"expr":"true"})
    )
    .await
    .is_err());
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn predicate_budget_includes_ready_document_work_and_never_accepts_late_success() {
    let mut session = Session::new();
    call(&mut session, "create_page", json!({"html":"<p>ready</p>"}))
        .await
        .unwrap();
    // Read progresses before scheduling and has no post-evaluation drain.
    let seeded = session.live.as_ref().unwrap().command(
        crate::retained::Address::default(),
        LiveCommand::Read("window.readyRuns=0;setTimeout(()=>{window.readyRuns++;const until=Date.now()+45;while(Date.now()<until){}},15);return true;".into()),
        1000,
    ).await.unwrap();
    assert_eq!(seeded, true);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(call(
        &mut session,
        "wait_for_function",
        json!({"expr":"new Promise(resolve=>setTimeout(()=>resolve(true),70))","timeout_ms":80})
    )
    .await
    .is_err());
    call(&mut session, "wait_for_function", json!({"expr":"true"}))
        .await
        .unwrap();
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"window.readyRuns"})
        )
        .await
        .unwrap(),
        1
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[test]
fn initial_budget_is_optional_separate_and_bounded_by_the_command() {
    assert_eq!(initial_budget(&json!({}), 5000).unwrap(), None);
    assert_eq!(
        initial_budget(&json!({"initial_hydration_budget_ms":1}), 5000).unwrap(),
        Some(1)
    );
    assert_eq!(
        initial_budget(&json!({"initial_hydration_budget_ms":5000}), 5000).unwrap(),
        Some(5000)
    );
    for value in [
        json!(null),
        json!(false),
        json!("20"),
        json!(-1),
        json!(0),
        json!(5001),
    ] {
        assert!(initial_budget(&json!({"initial_hydration_budget_ms":value}), 5000).is_err());
    }
    let mut list = vec![json!({"name":"create_page","inputSchema":{"properties":{}}})];
    schemas(&mut list);
    assert_eq!(
        list[0]["inputSchema"]["properties"]["initial_hydration_budget_ms"]["minimum"],
        1
    );
}

struct HydrationGate {
    origin: String,
    admitted: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
    requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for HydrationGate {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl HydrationGate {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let admitted = std::sync::Arc::new(tokio::sync::Notify::new());
        let release = std::sync::Arc::new(tokio::sync::Notify::new());
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (seen, gate, count) = (admitted.clone(), release.clone(), requests.clone());
        let task = tokio::spawn(async move {
            let mut peers = tokio::task::JoinSet::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                let (seen, gate, count) = (seen.clone(), gate.clone(), count.clone());
                peers.spawn(async move {
                    let mut request=[0;4096];let size=socket.read(&mut request).await.unwrap();
                    if String::from_utf8_lossy(&request[..size]).starts_with("GET /held.png ") {
                        count.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
                        seen.notify_one();gate.notified().await;
                        let body=include_bytes!("fixtures/snapshot-red.png");
                        let header=format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                        let _=socket.write_all(header.as_bytes()).await;
                        let _=socket.write_all(body).await;
                    } else {let _=socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;}
                });
            }
        });
        Self {
            origin,
            admitted,
            release,
            requests,
            task,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_initial_load_handoff_reports_pending_then_continues_the_same_mcp_page() {
    let fixture = HydrationGate::start().await;
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":fixture.origin,"html":"<img src=/held.png><script>window.boots=(window.boots||0)+1;window.loads=0;addEventListener('load',()=>{window.loads++;document.body.dataset.loaded='yes'})</script>","timeout_ms":5000,"initial_hydration_budget_ms":500})).await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        fixture.admitted.notified(),
    )
    .await
    .unwrap();
    assert_eq!(
        fixture.requests.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(!opened["html"]
        .as_str()
        .unwrap()
        .contains("data-loaded=\"yes\""));
    let pending = call(&mut session, "initial_hydration_status", json!({}))
        .await
        .unwrap();
    assert_eq!(pending["timedOut"], true);
    assert_eq!(pending["initialProgress"]["phase"], "load-resources");
    assert!(pending["initialError"].is_string());
    fixture.release.notify_one();
    let continued = call(
        &mut session,
        "continue_initial_hydration",
        json!({"timeout_ms":5000}),
    )
    .await
    .unwrap();
    assert_eq!(continued["outcome"], "reached");
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"[window.boots,window.loads,document.body.dataset.loaded]"})
        )
        .await
        .unwrap(),
        json!([1, 1, "yes"])
    );
    let current = call(&mut session, "render", json!({})).await.unwrap();
    assert_eq!(current["target"], opened["target"]);
    assert_eq!(current["frame"], opened["frame"]);
    assert_eq!(
        fixture.requests.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert_eq!(
        call(&mut session, "initial_hydration_status", json!({}))
            .await
            .unwrap(),
        pending
    );
    assert!(call(&mut session, "continue_initial_hydration", json!({}))
        .await
        .is_err());
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canceled_held_load_continuation_releases_actor_and_retires_with_document() {
    let fixture = HydrationGate::start().await;
    let mut session = Session::new();
    let opened = call(&mut session, "create_page", json!({
        "url":fixture.origin,
        "html":"<img src=/held.png><script>window.boots=(window.boots||0)+1;window.loads=0;addEventListener('load',()=>window.loads++)</script>",
        "timeout_ms":5000,"initial_hydration_budget_ms":100
    })).await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        fixture.admitted.notified(),
    )
    .await
    .unwrap();
    let canceled = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        call(
            &mut session,
            "continue_initial_hydration",
            json!({"timeout_ms":4000}),
        ),
    )
    .await;
    assert!(
        canceled.is_err(),
        "held resource must keep continuation pending"
    );
    // A canceled one-shot continuation is not retried or silently replayed.
    let error = call(
        &mut session,
        "continue_initial_hydration",
        json!({"timeout_ms":1000}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("unavailable"), "{error}");
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({
                "script":"[window.boots,window.loads]","timeout_ms":1000
            })
        )
        .await
        .unwrap(),
        json!([1, 0])
    );
    let replacement = call(&mut session,"set_content",json!({
        "html":"<p id=replacement>new</p><script>window.replacements=(window.replacements||0)+1</script>",
        "timeout_ms":1000
    })).await.unwrap();
    assert_eq!(replacement["target"], opened["target"]);
    fixture.release.notify_one();
    assert_eq!(call(&mut session,"evaluate",json!({
        "script":"[window.boots,window.replacements,document.querySelector('#replacement').textContent]",
        "timeout_ms":1000
    })).await.unwrap(),json!([1,1,"new"]));
    assert_eq!(
        fixture.requests.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
    assert!(call(&mut session, "continue_initial_hydration", json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_initial_load_continuation_cannot_resume_a_replaced_document() {
    let fixture = HydrationGate::start().await;
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({
            "url":fixture.origin,"html":"<img src=/held.png><script>window.boots=1</script>",
            "timeout_ms":5000,"initial_hydration_budget_ms":100
        }),
    )
    .await
    .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        fixture.admitted.notified(),
    )
    .await
    .unwrap();
    call(
        &mut session,
        "set_content",
        json!({"html":"<p id=current>replacement</p>","timeout_ms":1000}),
    )
    .await
    .unwrap();
    let outcome = call(
        &mut session,
        "continue_initial_hydration",
        json!({"timeout_ms":1000}),
    )
    .await
    .unwrap();
    assert_eq!(outcome["outcome"], "superseded");
    fixture.release.notify_one();
    assert_eq!(call(&mut session,"evaluate",json!({
        "script":"[window.boots,document.querySelector('#current').textContent]","timeout_ms":1000
    })).await.unwrap(),json!([1,"replacement"]));
    assert_eq!(
        fixture.requests.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn popup_content_epoch_and_rejected_content_leave_root_continuation_intact() {
    let mut session = Session::new();
    let opened = call(
        &mut session,
        "create_page",
        json!({"html":"<p id=root>initial</p>"}),
    )
    .await
    .unwrap();
    assert!(call(
        &mut session,
        "set_content",
        json!({"html":"changed","wait_until":"unsupported"})
    )
    .await
    .is_err());
    call(
        &mut session,
        "evaluate",
        json!({"script":"window.open('about:blank');true"}),
    )
    .await
    .unwrap();
    let targets = call(&mut session, "list_targets", json!({})).await.unwrap();
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["id"] != opened["target"])
        .unwrap()["id"]
        .clone();
    call(
        &mut session,
        "set_content",
        json!({"target":popup,"html":"<p>popup replacement</p>"}),
    )
    .await
    .unwrap();
    assert_eq!(
        call(&mut session, "continue_initial_hydration", json!({}))
            .await
            .unwrap()["outcome"],
        "reached"
    );
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"document.querySelector('#root').textContent"})
        )
        .await
        .unwrap(),
        "initial"
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn predicate_progress_rearms_remaining_budget_before_its_readiness_read() {
    let mut session = Session::new();
    call(&mut session, "create_page", json!({"html":"<p>Ready</p>"}))
        .await
        .unwrap();
    // The trusted read seam keeps the actual driver and restores it before work.
    let seeded = session
        .live
        .as_ref()
        .unwrap()
        .command(
            crate::retained::Address::default(),
            LiveCommand::Read(
                r#"
            window.progressTaskRuns=0;
            window.progressReadCompleted=false;
            setTimeout(()=>{
                window.progressTaskRuns++;
                const end=Date.now()+45;
                while(Date.now()<end){}
            },15);
            const descriptor=Object.getOwnPropertyDescriptor(__tsNs,'mcp');
            Object.defineProperty(__tsNs,'mcp',{
                configurable:true,
                get(){
                    Object.defineProperty(__tsNs,'mcp',descriptor);
                    const end=Date.now()+55;
                    while(Date.now()<end){}
                    window.progressReadCompleted=true;
                    return descriptor.value;
                }
            });
            return true;
        "#
                .into(),
            ),
            1000,
        )
        .await
        .unwrap();
    assert_eq!(seeded, true);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(call(
        &mut session,
        "wait_for_function",
        json!({"expr":"true","timeout_ms":80})
    )
    .await
    .is_err());
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({
                "script":"[window.progressTaskRuns,window.progressReadCompleted]"
            })
        )
        .await
        .unwrap(),
        json!([1, false])
    );
    call(&mut session, "wait_for_function", json!({"expr":"true"}))
        .await
        .unwrap();
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

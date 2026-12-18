use super::*;
use crate::call_tool;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use turbo_surf_render::{DialogKind, DialogRequest};

async fn open() -> Session {
    let mut session = Session::new();
    call_tool(
        &mut session,
        "create_page",
        &json!({"url":"https://dialog.test/","html":"<button>Dialog</button>"}),
    )
    .await
    .unwrap();
    session
}

fn control(session: &Session) -> DialogControl {
    session.dialog_access().root.unwrap()
}

fn waiting(
    control: &DialogControl,
    kind: DialogKind,
    owner: &str,
) -> (u64, mpsc::Receiver<Result<DialogReply, String>>) {
    let broker = control.broker.clone();
    let owner = owner.to_owned();
    let (published, event) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    std::thread::spawn(move || {
        let result = broker.request(
            DialogRequest {
                id: 0,
                owner,
                primary: true,
                kind,
                message: vec![0xd800, 0x61],
                default_value: vec![0x7a],
            },
            Instant::now() + Duration::from_secs(3),
            || false,
            |request| published.send(request.id).unwrap(),
        );
        let _ = done.send(result);
    });
    (
        event.recv_timeout(Duration::from_secs(2)).unwrap(),
        completed,
    )
}

#[test]
fn inputs_validate_types_limits_and_canonical_ids() {
    assert_eq!(boolean(&json!({}), "enabled", Some(false)), Ok(false));
    assert_eq!(boolean(&json!({"enabled":true}), "enabled", None), Ok(true));
    assert!(boolean(&json!({}), "enabled", None).is_err());
    assert!(boolean(&json!({"enabled":null}), "enabled", Some(false)).is_err());
    assert_eq!(optional_string(&json!({}), "text"), Ok(None));
    assert_eq!(optional_string(&json!({"text":""}), "text"), Ok(Some("")));
    assert!(optional_string(&json!({"text":1}), "text").is_err());
    assert!(optional_string(&json!({"text":"a".repeat(1024*1024+1)}), "text").is_err());
    assert!(optional_string(&json!({"text":"a".repeat(1024*1024)}), "text").is_ok());
    for id in [
        Value::Null,
        json!(0),
        json!("0"),
        json!("01"),
        json!("+1"),
        json!("-1"),
        json!("18446744073709551616"),
        json!("x"),
    ] {
        assert!(dialog_id(&json!({"dialog":id})).is_err(), "{id}");
    }
    assert!(dialog_id(&json!({})).is_err());
    assert_eq!(dialog_id(&json!({"dialog":"1"})), Ok(1));
    assert_eq!(
        dialog_id(&json!({"dialog":u64::MAX.to_string()})),
        Ok(u64::MAX)
    );
}

#[test]
fn schemas_advertise_only_native_contracts_and_no_document_addressing() {
    let mut tools = Vec::new();
    schemas(&mut tools);
    assert_eq!(tools.len(), 4);
    for tool in &tools {
        assert!(handles(tool["name"].as_str().unwrap()));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert!(tool["inputSchema"]["properties"].get("target").is_some());
        assert!(tool["inputSchema"]["properties"].get("frame").is_none());
    }
    assert!(!handles("evaluate"));
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["enabled"]));
    assert!(tools[0]["description"]
        .as_str()
        .unwrap()
        .contains("Unhandled beforeunload prompts auto-accept"));
    assert_eq!(
        tools[2]["inputSchema"]["required"],
        json!(["dialog", "accepted"])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owners_reject_foreign_closed_and_document_addresses() {
    let mut session = open().await;
    let control = control(&session);
    let owner = control.owner(&json!({})).unwrap();
    assert_eq!(
        control.owner(&json!({"target":control.selected})).unwrap(),
        owner
    );
    for args in [
        json!({"target":1}),
        json!({"target":"foreign-1"}),
        json!({"target":format!("{}x",control.prefix)}),
        json!({"target":format!("{}01",control.prefix)}),
        json!({"target":format!("{}{}",control.prefix,u64::MAX)}),
        json!({"frame":"frame"}),
        json!({"document_generation":1}),
    ] {
        assert!(control.owner(&args).is_err(), "{args}");
    }
    assert_eq!(
        control.call("unknown", &json!({})).unwrap_err(),
        "Unknown dialog tool"
    );
    call_tool(
        &mut session,
        "close_target",
        &json!({"id":control.selected}),
    )
    .await
    .unwrap();
    assert_eq!(
        control.owner(&json!({})).unwrap_err(),
        "Dialog target closed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_pending_replies_preserve_text_defaults_and_single_use() {
    let session = open().await;
    let control = control(&session);
    let owner = control.owner(&json!({})).unwrap();
    assert_eq!(
        control.call("dialog_pending", &json!({})).unwrap(),
        json!({"dialogs":[]})
    );
    control
        .call("dialog_configure", &json!({"enabled":true}))
        .unwrap();
    for kind in [
        DialogKind::Alert,
        DialogKind::Confirm,
        DialogKind::Prompt,
        DialogKind::BeforeUnload,
    ] {
        let (id, done) = waiting(&control, kind.clone(), &owner);
        let pending = control.call("dialog_pending", &json!({})).unwrap();
        assert_eq!(pending["dialogs"][0]["id"], id.to_string());
        assert_eq!(pending["dialogs"][0]["target"], control.selected);
        assert_eq!(pending["dialogs"][0]["messageUnits"], json!([0xd800, 0x61]));
        assert_eq!(pending["dialogs"][0]["defaultValueUnits"], json!([0x7a]));
        let kind_name = match kind {
            DialogKind::Alert => "alert",
            DialogKind::Confirm => "confirm",
            DialogKind::Prompt => "prompt",
            DialogKind::BeforeUnload => "beforeunload",
        };
        assert_eq!(pending["dialogs"][0]["type"], kind_name);
        control
            .call(
                "dialog_respond",
                &json!({"dialog":id.to_string(),"accepted":true,"prompt_text":"💬"}),
            )
            .unwrap();
        assert_eq!(
            done.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),
            DialogReply {
                accepted: true,
                prompt_text: Some("💬".encode_utf16().collect())
            }
        );
        assert!(control
            .call(
                "dialog_respond",
                &json!({"dialog":id.to_string(),"accepted":false})
            )
            .is_err());
    }
    let (id, done) = waiting(&control, DialogKind::Prompt, &owner);
    control
        .call(
            "dialog_respond",
            &json!({"dialog":id.to_string(),"accepted":true}),
        )
        .unwrap();
    assert_eq!(
        done.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),
        DialogReply {
            accepted: true,
            prompt_text: None
        }
    );
    control
        .call("dialog_configure", &json!({"enabled":false}))
        .unwrap();
    control.broker.close();
    assert!(control
        .call("dialog_configure", &json!({"enabled":true}))
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_configuration_and_cancel_preserve_owner_boundaries() {
    let session = open().await;
    let control = control(&session);
    let owner = control.owner(&json!({})).unwrap();
    control
        .call(
            "dialog_configure",
            &json!({"enabled":true,"context_wide":true}),
        )
        .unwrap();
    let (id, other) = waiting(&control, DialogKind::Prompt, "other-native-owner");
    assert_eq!(
        control.call("dialog_pending", &json!({})).unwrap()["dialogs"],
        json!([])
    );
    assert_eq!(
        control
            .call("dialog_pending", &json!({"context_wide":true}))
            .unwrap()["dialogs"][0]["id"],
        id.to_string()
    );
    assert!(control
        .call(
            "dialog_respond",
            &json!({"dialog":id.to_string(),"accepted":true})
        )
        .is_err());
    control
        .broker
        .respond("other-native-owner", id, DialogReply::dismissed())
        .unwrap();
    assert_eq!(
        other.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),
        DialogReply::dismissed()
    );
    let (_, own) = waiting(&control, DialogKind::Confirm, &owner);
    control.call("dialog_cancel", &json!({})).unwrap();
    assert!(own.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    assert!(control
        .call("dialog_configure", &json!({"enabled":true}))
        .is_err());
    control
        .call(
            "dialog_configure",
            &json!({"enabled":false,"context_wide":true}),
        )
        .unwrap();
    control.broker.close();
    assert!(control
        .call(
            "dialog_configure",
            &json!({"enabled":true,"context_wide":true})
        )
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_tool_errors_do_not_change_broker_state() {
    let session = open().await;
    let control = control(&session);
    for (name, args) in [
        ("dialog_configure", json!({})),
        (
            "dialog_configure",
            json!({"enabled":true,"context_wide":"yes"}),
        ),
        ("dialog_respond", json!({"dialog":"1"})),
        (
            "dialog_respond",
            json!({"dialog":"1","accepted":true,"prompt_text":1}),
        ),
        ("dialog_pending", json!({"context_wide":1})),
    ] {
        assert!(control.call(name, &args).is_err(), "{name} {args}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_snapshots_names_and_rpc_replies_stay_out_of_actor_queue() {
    let mut session = open().await;
    session
        .named_sessions
        .insert("empty".into(), Session::new());
    session.named_sessions.insert("live".into(), open().await);
    let access = session.dialog_access();
    assert!(access.named.contains_key("empty"));
    assert_eq!(
        access
            .call("dialog_pending", &json!({"session_name":"live"}))
            .unwrap(),
        json!({"dialogs":[]})
    );
    assert!(access
        .call("dialog_pending", &json!({"session_name":"empty"}))
        .unwrap_err()
        .contains("No retained Page"));
    assert_eq!(
        access
            .call("dialog_pending", &json!({"session_name":"missing"}))
            .unwrap_err(),
        "unknown session"
    );
    assert!(access
        .call("dialog_pending", &json!({"session_name":1}))
        .is_err());
    assert!(DialogAccess::default()
        .call("dialog_pending", &json!({}))
        .is_err());
    for request in [
        json!({}),
        json!({"method":"tools/call","params":{"name":"dialog_pending"}}),
        json!({"id":1,"method":"ping"}),
        json!({"id":1,"method":"tools/call"}),
        json!({"id":1,"method":"tools/call","params":{"name":"evaluate"}}),
    ] {
        assert!(access.rpc(&request).is_none());
    }
    for args in [Value::Null, json!({})] {
        let response=access.rpc(&json!({"id":7,"method":"tools/call","params":{"name":"dialog_pending","arguments":args}})).unwrap();
        assert_eq!(response["id"], 7);
        assert_eq!(response["result"]["content"][0]["text"], "{\"dialogs\":[]}");
    }
    let response = access
        .rpc(&json!({"id":8,"method":"tools/call","params":{"name":"dialog_pending"}}))
        .unwrap();
    assert_eq!(response["result"]["content"][0]["text"], "{\"dialogs\":[]}");
    let response=access.rpc(&json!({"id":9,"method":"tools/call","params":{"name":"dialog_pending","arguments":[]}})).unwrap();
    assert_eq!(response["error"]["code"], -32602);
    let response=access.rpc(&json!({"id":10,"method":"tools/call","params":{"name":"dialog_respond","arguments":{}}})).unwrap();
    assert_eq!(response["result"]["isError"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genuine_native_prompt_resumes_with_host_reply_without_script_replay() {
    let mut session = open().await;
    let access = session.dialog_access();
    access
        .call("dialog_configure", &json!({"enabled":true}))
        .unwrap();
    let args =
        json!({"script":"window.dialogRuns=(window.dialogRuns||0)+1;prompt('native?', 'default')"});
    let operation = call_tool(&mut session, "evaluate", &args);
    let host = async {
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            let pending = access.call("dialog_pending", &json!({})).unwrap();
            if let Some(dialog) = pending["dialogs"].as_array().unwrap().first() {
                assert_eq!(dialog["type"], "prompt");
                access
                    .call(
                        "dialog_respond",
                        &json!({"dialog":dialog["id"],"accepted":true,"prompt_text":"host reply"}),
                    )
                    .unwrap();
                break;
            }
            assert!(Instant::now() < limit, "native prompt did not reach broker");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let (result, ()) = tokio::join!(operation, host);
    assert_eq!(result.unwrap(), "host reply");
    assert_eq!(
        call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"window.dialogRuns"})
        )
        .await
        .unwrap(),
        1
    );
}

#[tokio::test]
async fn bypass_matches_the_main_handler_request_identity_and_argument_validation() {
    for id in [
        Value::Null,
        json!("id"),
        json!(17),
        json!(true),
        json!([]),
        json!({}),
    ] {
        for version in [Value::Null, json!("2.0"), json!("1.0")] {
            for args in [Value::Null, json!({}), json!([]), json!("invalid")] {
                let request = json!({"id":id,"jsonrpc":version,"method":"tools/call","params":{"name":"dialog_pending","arguments":args}});
                let expected = crate::handle(&mut Session::new(), &request).await;
                assert_eq!(DialogAccess::default().rpc(&request), expected, "{request}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_dialog_deadline_releases_pending_metadata_and_keeps_page_usable() {
    let mut session = open().await;
    call_tool(&mut session, "dialog_configure", &json!({"enabled":true}))
        .await
        .unwrap();
    let (observed, observer) = observe_native_prompt(control(&session).broker, "deadline");
    let started = Instant::now();
    assert!(call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"prompt('deadline')","timeout_ms":40})
    )
    .await
    .is_err());
    let request = observed
        .await
        .expect("real native prompt must reach the broker");
    assert_eq!(request.kind, DialogKind::Prompt);
    let published = observer.join().unwrap().expect("prompt must be observed");
    assert!(
        published.duration_since(started) < Duration::from_millis(40),
        "prompt must enter the native broker before the unchanged 40 ms deadline"
    );
    assert_eq!(
        call_tool(&mut session, "dialog_pending", &json!({}))
            .await
            .unwrap(),
        json!({"dialogs":[]})
    );
    assert_eq!(
        call_tool(&mut session, "evaluate", &json!({"script":"6*7"}))
            .await
            .unwrap(),
        42
    );
    call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

// Only Send broker state crosses this thread; no isolate or V8 handle does.
fn observe_native_prompt(
    broker: turbo_surf_render::DialogBroker,
    message: &str,
) -> (
    tokio::sync::oneshot::Receiver<DialogRequest>,
    std::thread::JoinHandle<Option<Instant>>,
) {
    let expected = message.encode_utf16().collect::<Vec<_>>();
    let (send, received) = tokio::sync::oneshot::channel();
    let (ready, listening) = mpsc::channel();
    let observer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        ready.send(()).unwrap();
        while Instant::now() < deadline {
            let requests = broker.pending_requests().unwrap();
            if let Some(request) = requests
                .into_iter()
                .find(|request| request.kind == DialogKind::Prompt && request.message == expected)
            {
                let published = Instant::now();
                let _ = send.send(request);
                return Some(published);
            }
            std::thread::park_timeout(Duration::from_micros(100));
        }
        None
    });
    listening.recv_timeout(Duration::from_secs(1)).unwrap();
    (received, observer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_owner_with_a_real_host_wait_releases_prompt_without_join_deadlock() {
    use crate::retained::{Address, LiveCommand};
    let mut session = open().await;
    call_tool(&mut session, "dialog_configure", &json!({"enabled":true}))
        .await
        .unwrap();
    let broker = control(&session).broker;
    let (observed, observer) = observe_native_prompt(broker.clone(), "owner closes");
    let actor = session.live.take().unwrap();
    let request = {
        let command = actor.command(
            Address::default(),
            LiveCommand::Eval("prompt('owner closes')".into()),
            1000,
        );
        tokio::pin!(command);
        tokio::select! {
            observed = observed => observed.expect("real prompt must be published before owner close"),
            result = &mut command => panic!("prompt completed before owner close: {result:?}"),
        }
    };
    assert!(observer.join().unwrap().is_some());
    // Dropping the command marks cancellation before owner shutdown joins its thread.
    drop(actor);
    assert!(broker.pending_requests().unwrap().is_empty());
    assert!(broker
        .respond(&request.owner, request.id, DialogReply::dismissed())
        .is_err());
    assert!(
        call_tool(&mut session, "dialog_configure", &json!({"enabled":true}))
            .await
            .is_err()
    );
}

const NATIVE_LEAVE_HTML: &str = "<style>button{width:90px;height:30px}</style><button id=activate>Activate</button><script>window.clickedTrusted=false;document.getElementById('activate').addEventListener('click',event=>{window.clickedTrusted=event.isTrusted})</script>";

struct NativeLeaveSite {
    base: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for NativeLeaveSite {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn native_leave_site() -> NativeLeaveSite {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = requests.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            tokio::spawn(async move {
                let mut bytes = [0; 8192];
                let mut used = 0;
                loop {
                    let read = socket.read(&mut bytes[used..]).await.unwrap();
                    assert!(read > 0);
                    used += read;
                    if bytes[..used].windows(4).any(|part| part == b"\r\n\r\n") {
                        break;
                    }
                    assert!(used < bytes.len());
                }
                observed.lock().unwrap().push(
                    String::from_utf8_lossy(&bytes[..used])
                        .lines()
                        .next()
                        .unwrap()
                        .to_string(),
                );
                let header=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",NATIVE_LEAVE_HTML.len());
                socket.write_all(header.as_bytes()).await.unwrap();
                socket
                    .write_all(NATIVE_LEAVE_HTML.as_bytes())
                    .await
                    .unwrap();
            });
        }
    });
    NativeLeaveSite {
        base,
        requests,
        task,
    }
}

async fn arm_native_leave(session: &mut Session) {
    // Set up the event probe in this exact live document before trusted input.
    call_tool(session,"evaluate",&json!({"script":"window.clickedTrusted=false;document.getElementById('activate').addEventListener('click',function(event){window.clickedTrusted=event.isTrusted});0"})).await.unwrap();
    call_tool(session, "click", &json!({"selector":"#activate"}))
        .await
        .unwrap();
    assert_eq!(
        call_tool(
            session,
            "evaluate",
            &json!({"script":"[window.clickedTrusted,navigator.userActivation.hasBeenActive]"})
        )
        .await
        .unwrap(),
        json!([true, true])
    );
    call_tool(session,"evaluate",&json!({"script":"window.sourceDocument=document;window.beforeCalls=0;window.onbeforeunload=event=>{window.beforeCalls++;sessionStorage.setItem('leaveCalls',String(Number(sessionStorage.getItem('leaveCalls')||0)+1));event.preventDefault();event.returnValue='authored text must stay hidden'};0"})).await.unwrap();
}

async fn native_leave_state(session: &mut Session) -> Value {
    call_tool(session,"evaluate",&json!({"script":"({url:location.href,length:history.length,state:history.state,sameDocument:document===window.sourceDocument,calls:window.beforeCalls,total:Number(sessionStorage.getItem('leaveCalls')||0)})"})).await.unwrap()
}

async fn pending_native_leave(access: &DialogAccess, selected: &str) -> Value {
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        let pending = access.call("dialog_pending", &json!({})).unwrap();
        if let Some(dialog) = pending["dialogs"].as_array().unwrap().first() {
            assert_eq!(pending["dialogs"].as_array().unwrap().len(), 1);
            assert_eq!(dialog["type"], "beforeunload");
            assert_eq!(dialog["target"], selected);
            assert_eq!(dialog["messageUnits"], json!([]));
            assert_eq!(dialog["defaultValueUnits"], json!([]));
            return dialog.clone();
        }
        assert!(
            Instant::now() < limit,
            "trusted native leave did not publish its MCP dialog metadata"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genuine_mcp_beforeunload_stay_leave_and_cancel_keep_native_admission_atomic() {
    let site = native_leave_site().await;
    let mut session = Session::new();
    call_tool(
        &mut session,
        "create_page",
        &json!({"url":format!("{}/start",site.base),"html":NATIVE_LEAVE_HTML}),
    )
    .await
    .unwrap();
    arm_native_leave(&mut session).await;
    let access = session.dialog_access();
    let selected = control(&session).selected;
    access
        .call("dialog_configure", &json!({"enabled":true}))
        .unwrap();
    let before = native_leave_state(&mut session).await;
    assert!(site.requests.lock().unwrap().is_empty());
    let next = format!("{}/next", site.base);
    let args = json!({"url":next,"timeout_ms":3000});
    let operation = call_tool(&mut session, "goto", &args);
    let host = async {
        let dialog = pending_native_leave(&access, &selected).await;
        assert!(
            site.requests.lock().unwrap().is_empty(),
            "declined request must not be admitted before host reply"
        );
        access
            .call(
                "dialog_respond",
                &json!({"dialog":dialog["id"],"accepted":false}),
            )
            .unwrap();
    };
    let (result, ()) = tokio::join!(operation, host);
    assert!(result.unwrap_err().contains("beforeunload"));
    let stayed = native_leave_state(&mut session).await;
    assert_eq!(stayed["url"], before["url"]);
    assert_eq!(stayed["length"], before["length"]);
    assert_eq!(stayed["state"], before["state"]);
    assert_eq!(stayed["sameDocument"], true);
    assert_eq!(stayed["calls"], 1);
    assert_eq!(stayed["total"], 1);
    assert!(site.requests.lock().unwrap().is_empty());
    assert_eq!(
        access.call("dialog_pending", &json!({})).unwrap(),
        json!({"dialogs":[]})
    );

    let operation = call_tool(&mut session, "goto", &args);
    let host = async {
        let dialog = pending_native_leave(&access, &selected).await;
        assert!(
            site.requests.lock().unwrap().is_empty(),
            "accepted request must wait for host reply"
        );
        access
            .call(
                "dialog_respond",
                &json!({"dialog":dialog["id"],"accepted":true}),
            )
            .unwrap();
    };
    let (result, ()) = tokio::join!(operation, host);
    result.unwrap();
    assert_eq!(session.url, next);
    assert_eq!(
        *site.requests.lock().unwrap(),
        vec!["GET /next HTTP/1.1".to_string()]
    );
    assert_eq!(
        call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"history.length"})
        )
        .await
        .unwrap()
        .as_u64()
        .unwrap(),
        before["length"].as_u64().unwrap() + 1
    );
    assert_eq!(
        access.call("dialog_pending", &json!({})).unwrap(),
        json!({"dialogs":[]})
    );

    assert_eq!(
        call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"Number(sessionStorage.getItem('leaveCalls'))"})
        )
        .await
        .unwrap(),
        2
    );
    arm_native_leave(&mut session).await;
    let before_cancel = native_leave_state(&mut session).await;
    let cancel_args = json!({"url":format!("{}/canceled",site.base),"timeout_ms":3000});
    let operation = call_tool(&mut session, "goto", &cancel_args);
    let host = async {
        pending_native_leave(&access, &selected).await;
        assert_eq!(site.requests.lock().unwrap().len(), 1);
        assert_eq!(
            access.call("dialog_cancel", &json!({})).unwrap(),
            json!({"canceled":true})
        );
    };
    let (result, ()) = tokio::join!(operation, host);
    assert!(result.unwrap_err().contains("Dialog target closed"));
    assert_eq!(
        access.call("dialog_pending", &json!({})).unwrap(),
        json!({"dialogs":[]})
    );
    let canceled = native_leave_state(&mut session).await;
    assert_eq!(canceled["url"], before_cancel["url"]);
    assert_eq!(canceled["length"], before_cancel["length"]);
    assert_eq!(canceled["state"], before_cancel["state"]);
    assert_eq!(canceled["sameDocument"], true);
    assert_eq!(canceled["calls"], 1);
    assert_eq!(canceled["total"], 3);
    call_tool(&mut session, "click", &json!({"selector":"#activate"}))
        .await
        .unwrap();
    assert_eq!(
        call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"[window.beforeCalls,window.clickedTrusted,6*7]"})
        )
        .await
        .unwrap(),
        json!([1, true, 42])
    );
    assert_eq!(
        *site.requests.lock().unwrap(),
        vec!["GET /next HTTP/1.1".to_string()]
    );
    // dialog_cancel retires this dialog owner; the native Page itself stays usable.
    assert!(access
        .call("dialog_configure", &json!({"enabled":true}))
        .is_err());
    call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

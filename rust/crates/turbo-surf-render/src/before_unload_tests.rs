use super::*;
use serde_json::{json, Value};

const HTML: &str =
    "<style>button{width:80px;height:24px}</style><button id=activate>Activate</button>";

async fn open(html: &str) -> PageSession {
    PageSession::open(html, "https://before.test/", "", "", 30000)
        .await
        .unwrap()
}
fn root(page: &mut PageSession) -> u64 {
    page.auxiliary_root_id().unwrap()
}
fn activate(page: &mut PageSession, target: u64) {
    let _active = page.rt.activation_key().enter();
    deno_core::scope!(scope, page.rt);
    let context = auxiliary_pages::context(
        scope,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
    )
    .unwrap();
    let document = context
        .get_slot::<ActiveDocument>()
        .unwrap()
        .0
        .to_local(scope)
        .unwrap();
    user_activation::activate_host_document(scope, document);
}
fn answer(
    broker: crate::DialogBroker,
    accepted: bool,
) -> std::thread::JoinHandle<crate::DialogRequest> {
    broker.configure_context(true).unwrap();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(request) = broker.pending_requests().unwrap().into_iter().next() {
                assert_eq!(request.kind, crate::DialogKind::BeforeUnload);
                assert!(request.message.is_empty());
                assert!(request.default_value.is_empty());
                broker
                    .respond(
                        &request.owner,
                        request.id,
                        crate::DialogReply {
                            accepted,
                            prompt_text: None,
                        },
                    )
                    .unwrap();
                return request;
            }
            assert!(
                Instant::now() < deadline,
                "native beforeunload prompt was not published"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    })
}
async fn value(page: &mut PageSession, source: &str) -> Value {
    serde_json::from_str(&page.eval_json_expression(source).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn real_beforeunload_is_trusted_native_cancelable_and_no_activation_suppresses_prompt_only() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    page.eval_expression("window.seen=[];addEventListener('beforeunload',event=>{seen.push([event.isTrusted,event.cancelable,event.bubbles,event.composed,event.type,event instanceof Event,event instanceof BeforeUnloadEvent,Object.prototype.toString.call(event),event.returnValue]);event.preventDefault()});void 0").await.unwrap();
    let broker = page.network_event_log().dialogs();
    broker.configure_context(true).unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    assert_eq!(
        value(&mut page, "seen").await,
        json!([[
            true,
            true,
            false,
            false,
            "beforeunload",
            true,
            true,
            "[object BeforeUnloadEvent]",
            ""
        ]])
    );
    assert!(broker.pending_requests().unwrap().is_empty());
    activate(&mut page, target);
    let reply = answer(broker.clone(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    let request = reply.join().unwrap();
    assert_eq!(request.owner, target.to_string());
    assert_eq!(value(&mut page, "seen.length").await, 2);
    assert!(broker.pending_requests().unwrap().is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn handler_return_and_legacy_event_return_value_use_distinct_native_rules() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    for returned in [
        "''",
        "'stay'",
        "false",
        "0",
        "({toString(){return 'custom'}})",
    ] {
        page.eval_expression(&format!("onbeforeunload=()=>({returned});void 0"))
            .await
            .unwrap();
        let reply = answer(page.network_event_log().dialogs(), false);
        assert!(!check(&mut page.rt, target, 1000).unwrap(), "{returned}");
        reply.join().unwrap();
    }
    let broker = page.network_event_log().dialogs();
    broker.configure_context(true).unwrap();
    for returned in ["null", "undefined"] {
        page.eval_expression(&format!("onbeforeunload=()=>({returned});void 0"))
            .await
            .unwrap();
        assert!(check(&mut page.rt, target, 1000).unwrap());
        assert!(broker.pending_requests().unwrap().is_empty());
    }
    page.eval_expression("onbeforeunload=null;window.legacy=e=>{e.returnValue='';};addEventListener('beforeunload',legacy);void 0").await.unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.eval_expression("removeEventListener('beforeunload',legacy);onbeforeunload=e=>{e.returnValue='custom';window.last=e;return null};void 0").await.unwrap();
    let reply = answer(broker.clone(), true);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "[last.returnValue,last.defaultPrevented]").await,
        json!(["custom", false])
    );
    page.eval_expression("onbeforeunload=null;void 0")
        .await
        .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn no_manual_handler_auto_accepts_beforeunload_and_prompt_ignores_authored_text() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression(
        "onbeforeunload=e=>{e.returnValue='do not expose this authored text';};void 0",
    )
    .await
    .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    assert!(page
        .network_event_log()
        .dialogs()
        .pending_requests()
        .unwrap()
        .is_empty());
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_body_handler_uses_authorized_inline_compile_and_property_override_order() {
    let html = format!("<body onbeforeunload=\"return 'attribute'\">{HTML}</body>");
    let mut page = open(&html).await;
    let target = root(&mut page);
    activate(&mut page, target);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(
            &mut page,
            "window.onbeforeunload===document.body.onbeforeunload"
        )
        .await,
        true
    );
    page.eval_expression("document.body.onbeforeunload=()=>null;void 0")
        .await
        .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.eval_expression(
        r#"document.body.setAttribute('onbeforeunload',"return 'attribute'");void 0"#,
    )
    .await
    .unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.close();
    let mut page=open(r#"<meta http-equiv=Content-Security-Policy content="script-src 'none'"><body onbeforeunload="return 'blocked'"><button>Activate</button></body>"#).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.network_event_log()
        .dialogs()
        .configure_context(true)
        .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    assert!(page
        .network_event_log()
        .dialogs()
        .pending_requests()
        .unwrap()
        .is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn private_dispatch_and_sticky_activation_survive_guest_global_replacement() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("const savedPrevent=Event.prototype.preventDefault;window.calls=0;addEventListener('beforeunload',e=>{calls++;savedPrevent.call(e)});globalThis.Event=globalThis.BeforeUnloadEvent=function Fake(){};globalThis.dispatchEvent=()=>{throw Error('guest dispatch')};Object.defineProperty(navigator,'userActivation',{value:{hasBeenActive:false}});void 0").await.unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(value(&mut page, "calls").await, 1);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn timeout_cancel_and_listener_error_release_all_modal_and_running_state() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    assert!(check(&mut page.rt, target, 0).is_err());
    assert!(check(&mut page.rt, u64::MAX, 100).is_err());
    page.eval_expression("onbeforeunload=e=>{e.preventDefault()};void 0")
        .await
        .unwrap();
    let broker = page.network_event_log().dialogs();
    broker.configure_context(true).unwrap();
    assert!(check(&mut page.rt, target, 30)
        .unwrap_err()
        .contains("deadline"));
    assert!(broker.pending_requests().unwrap().is_empty());
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    page.set_command_cancel_flag(flag);
    assert!(check(&mut page.rt, target, 100)
        .unwrap_err()
        .contains("canceled"));
    page.set_command_cancel_flag(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        false,
    )));
    let reply = answer(broker.clone(), true);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.eval_expression("onbeforeunload=()=>{throw Error('listener failure')};void 0")
        .await
        .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.eval_expression("onbeforeunload=()=>{while(true){}};void 0")
        .await
        .unwrap();
    assert!(check(&mut page.rt, target, 30).is_err());
    page.eval_expression("onbeforeunload=null;void 0")
        .await
        .unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn same_origin_descendants_get_native_events_but_one_prompt_for_the_leave() {
    let html = format!(
        r#"{HTML}<script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script><iframe srcdoc="<script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script>"></iframe>"#
    );
    let mut page = open(&html).await;
    let target = root(&mut page);
    activate(&mut page, target);
    let reply = answer(page.network_event_log().dialogs(), true);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "[calls,frames[0].calls]").await,
        json!([1, 1])
    );
    assert!(page
        .network_event_log()
        .dialogs()
        .pending_requests()
        .unwrap()
        .is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn simple_dialogs_in_beforeunload_and_same_agent_popups_are_suppressed_without_deadlock() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("window.peer=open('about:blank');window.simple=[];onbeforeunload=e=>{simple=[alert('inside'),confirm('inside'),prompt('inside'),peer.confirm('sibling')];e.preventDefault()};void 0").await.unwrap();
    let broker = page.network_event_log().dialogs();
    let reply = answer(broker.clone(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "simple").await,
        json!([null, false, null, false])
    );
    assert!(broker.pending_requests().unwrap().is_empty());
    let answering = broker.clone();
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(request) = answering.pending_requests().unwrap().into_iter().next() {
                assert_eq!(request.kind, crate::DialogKind::Confirm);
                answering
                    .respond(
                        &request.owner,
                        request.id,
                        crate::DialogReply {
                            accepted: true,
                            prompt_text: None,
                        },
                    )
                    .unwrap();
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    assert_eq!(value(&mut page, "confirm('outside')").await, true);
    thread.join().unwrap();
    page.close();
}

struct Site {
    base: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}
const LEAVE_PAGE: &str = "<style>button{width:80px;height:24px}</style><button id=activate>Activate</button><form id=f method=post action=/submit><input name=x value=one><button id=send>Send</button></form><script>window.beforeCalls=0;window.onbeforeunload=e=>{window.beforeCalls++;sessionStorage.setItem('calls',String(Number(sessionStorage.getItem('calls')||0)+1));e.preventDefault()}</script>";
async fn site() -> Site {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = requests.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            tokio::spawn(async move {
                let mut input = vec![0; 65536];
                let mut used = 0;
                loop {
                    let count = socket.read(&mut input[used..]).await.unwrap();
                    assert!(count > 0);
                    used += count;
                    if input[..used].windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        break;
                    }
                    assert!(used < input.len());
                }
                observed.lock().unwrap().push(
                    String::from_utf8_lossy(&input[..used])
                        .lines()
                        .next()
                        .unwrap()
                        .to_string(),
                );
                let header=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",LEAVE_PAGE.len());
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(LEAVE_PAGE.as_bytes()).await.unwrap();
            });
        }
    });
    Site {
        base,
        requests,
        task,
    }
}
fn history(page: &PageSession, target: u64) -> Value {
    page.rt
        .op_state()
        .borrow()
        .borrow::<auxiliary_pages::Pages>()
        .history_log
        .snapshot(&target.to_string())
        .unwrap()
}
fn native_value(page: &mut PageSession, target: u64, script: &str) -> Value {
    serde_json::from_str(&page.read_target_engine(target, script).unwrap()).unwrap()
}

async fn finish_root_load(page: &mut PageSession, target: u64) {
    let deadline = Instant::now() + Duration::from_millis(page.budget_ms);
    loop {
        page.poll_root_navigation_work().await.unwrap();
        let ready = native_value(page, target, "return document.readyState;");
        if ready == "complete" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "committed root failed to finish native load: {ready}"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        native_value(page, target, "return typeof onbeforeunload;"),
        "function"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn driver_goto_reload_and_cross_document_history_decline_atomically_or_commit_once() {
    let site = site().await;
    let mut page = PageSession::open(LEAVE_PAGE, &format!("{}/one", site.base), "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    for (mode, url) in [
        ("push", format!("{}/two", site.base)),
        ("reload", String::new()),
        ("back", String::new()),
        ("forward", String::new()),
    ] {
        // Reload is an option on replace, not a history-mode string.
        let (history_mode, options) = if mode == "reload" {
            ("replace", r#"{"reload":true,"waitUntil":"load"}"#)
        } else {
            (mode, r#"{"waitUntil":"load"}"#)
        };
        activate(&mut page, target);
        let before = history(&page, target);
        let url_before = native_value(&mut page, target, "return location.href;");
        // Reload still requires an actual URL; empty href is rejected before admission.
        let url = if mode == "reload" {
            url_before.as_str().unwrap().to_owned()
        } else {
            url
        };
        let request_count = site.requests.lock().unwrap().len();
        let reply = answer(page.network_event_log().dialogs(), false);
        let declined = page
            .navigate_target_with_options(target, &url, history_mode, options)
            .await;
        let error = declined.expect_err("manual dismissal must reject driver leave");
        assert!(
            error.contains("beforeunload"),
            "mode={mode} url={url:?} before={before} error={error}"
        );
        reply.join().unwrap();
        assert_eq!(
            native_value(&mut page, target, "return location.href;"),
            url_before
        );
        assert_eq!(history(&page, target), before);
        assert_eq!(site.requests.lock().unwrap().len(), request_count);
        let calls = native_value(
            &mut page,
            target,
            "return Number(sessionStorage.getItem('calls'));",
        )
        .as_u64()
        .unwrap();
        let _ = page.auxiliary_event_log().take();
        let reply = answer(page.network_event_log().dialogs(), true);
        page.navigate_target_with_options(target, &url, history_mode, options)
            .await
            .unwrap();
        reply.join().unwrap();
        finish_root_load(&mut page, target).await;
        assert_eq!(
            native_value(
                &mut page,
                target,
                "return Number(sessionStorage.getItem('calls'));"
            ),
            calls + 1
        );
        let after = history(&page, target);
        // Fresh document push prepares a placeholder then binds its native entry.
        // Reload/traversal restores an existing row in one ledger selection.
        let mutations = if mode == "push" { 2 } else { 1 };
        assert_eq!(
            after["revision"].as_str().unwrap().parse::<u64>().unwrap(),
            before["revision"].as_str().unwrap().parse::<u64>().unwrap() + mutations,
            "{mode}"
        );
        if mode == "push" {
            assert_eq!(
                after["index"].as_u64().unwrap(),
                before["index"].as_u64().unwrap() + 1
            );
            assert_eq!(
                after["entries"].as_array().unwrap().len(),
                before["index"].as_u64().unwrap() as usize + 2
            );
        } else {
            assert_eq!(after["entries"], before["entries"]);
        }
        let commits = page
            .auxiliary_event_log()
            .take()
            .into_iter()
            .filter(|event| matches!(event, crate::AuxiliaryPageEvent::Navigated { .. }))
            .count();
        assert_eq!(commits, 1, "{mode}");
    }
    let calls = native_value(
        &mut page,
        target,
        "return Number(sessionStorage.getItem('calls'));",
    );
    page.eval_target_expression(
        target,
        "history.pushState(null,'','#one');history.pushState(null,'','#two');0",
        false,
        false,
    )
    .await
    .unwrap();
    page.navigate_target(target, "", "back").await.unwrap();
    page.navigate_target(target, "", "forward").await.unwrap();
    assert_eq!(
        native_value(
            &mut page,
            target,
            "return Number(sessionStorage.getItem('calls'));"
        ),
        calls
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn authored_location_and_form_submission_share_the_leave_gate_without_post_replay() {
    let site = site().await;
    let mut page = PageSession::open(LEAVE_PAGE, &format!("{}/one", site.base), "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    activate(&mut page, target);
    let original = history(&page, target);
    let count = site.requests.lock().unwrap().len();
    let reply = answer(page.network_event_log().dialogs(), false);
    let declined = page
        .eval_target_expression(target, "location.href='/two';0", false, false)
        .await;
    if let Err(error) = declined {
        assert!(error.contains("beforeunload"), "{error}");
    }
    reply.join().unwrap();
    assert_eq!(history(&page, target), original);
    assert_eq!(site.requests.lock().unwrap().len(), count);
    let baseline = page
        .rt
        .op_state()
        .borrow()
        .borrow::<NetworkLog>()
        .current_navigation_revision(target)
        .unwrap()
        .to_string();
    let reply = answer(page.network_event_log().dialogs(), true);
    page.eval_target_expression(target, "location.href='/two';0", false, false)
        .await
        .unwrap();
    reply.join().unwrap();
    assert!(matches!(
        page.finish_target_action_since(target, &baseline)
            .await
            .unwrap(),
        auxiliary_navigation::ActionCompletion::Released
    ));
    assert!(native_value(&mut page, target, "return location.href;")
        .as_str()
        .unwrap()
        .ends_with("/two"));
    // Action completion guarantees commit; explicitly finish native load before input.
    finish_root_load(&mut page, target).await;
    activate(&mut page, target);
    let document = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| doc.is_main_frame())
        .unwrap();
    let before = history(&page, target);
    let count = site
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with("POST "))
        .count();
    let current = native_value(&mut page, target, "const button=document.getElementById('send');return {url:location.href,readyState:document.readyState,handler:typeof onbeforeunload,beforeCalls:window.beforeCalls,buttonType:button&&button.type,formCount:document.forms.length};");
    let reply = answer(page.network_event_log().dialogs(), false);
    let declined = page
        .input_in_document(&document, &json!([{"click":"#send"}]))
        .await;
    eprintln!("root form leave current={current} input={declined:?}");
    if let Err(error) = &declined {
        assert!(
            error.contains("beforeunload"),
            "current={current} input={error}"
        );
    }
    reply
        .join()
        .expect("root POST leave must publish beforeunload; see current/input diagnostics");
    assert_eq!(history(&page, target), before);
    assert_eq!(
        site.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST "))
            .count(),
        count
    );
    let reply = answer(page.network_event_log().dialogs(), true);
    page.input_in_document(&document, &json!([{"click":"#send"}]))
        .await
        .unwrap();
    reply.join().unwrap();
    assert_eq!(
        site.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST /submit "))
            .count(),
        count + 1
    );
    assert!(native_value(&mut page, target, "return location.href;")
        .as_str()
        .unwrap()
        .ends_with("/submit"));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn root_and_popup_close_preserve_a_declined_document_and_retire_once_after_accept() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    page.eval_expression("window.peer=open('about:blank');0")
        .await
        .unwrap();
    let popup = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.target != target.to_string())
        .unwrap()
        .target
        .parse::<u64>()
        .unwrap();
    page.set_target_content(popup, LEAVE_PAGE, "load", Some(2000))
        .await
        .unwrap();
    activate(&mut page, popup);
    let before = history(&page, popup);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(page
        .close_target(popup)
        .unwrap_err()
        .contains("beforeunload"));
    reply.join().unwrap();
    assert!(
        !page
            .auxiliary_event_log()
            .info(&popup.to_string())
            .unwrap()
            .closed
    );
    assert_eq!(history(&page, popup), before);
    let _ = page.auxiliary_event_log().take();
    let reply = answer(page.network_event_log().dialogs(), true);
    assert!(page.close_target(popup).unwrap());
    reply.join().unwrap();
    assert!(
        page.auxiliary_event_log()
            .info(&popup.to_string())
            .unwrap()
            .closed
    );
    assert_eq!(
        page.auxiliary_event_log()
            .take()
            .into_iter()
            .filter(|event| matches!(event, crate::AuxiliaryPageEvent::Closed { .. }))
            .count(),
        1
    );
    assert!(page.close_target(popup).unwrap());
    page.eval_expression("onbeforeunload=e=>e.preventDefault();void 0")
        .await
        .unwrap();
    activate(&mut page, target);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(page.close_target(target).is_err());
    reply.join().unwrap();
    assert!(
        !page
            .auxiliary_event_log()
            .info(&target.to_string())
            .unwrap()
            .closed
    );
    let reply = answer(page.network_event_log().dialogs(), true);
    assert!(!page.close_target(target).unwrap());
    reply.join().unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn document_open_resets_handlers_and_destructive_writes_during_unload_are_ignored() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("onbeforeunload=e=>{document.open();document.write('<p>must not replace</p>');document.writeln('must not replace');e.preventDefault()};void 0").await.unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "document.querySelector('#activate')!==null").await,
        true
    );
    page.eval_expression("document.open();document.write('<button id=activate>New</button>');document.close();void 0").await.unwrap();
    assert_eq!(value(&mut page, "onbeforeunload===null").await, true);
    page.eval_expression("onbeforeunload=e=>e.preventDefault();void 0")
        .await
        .unwrap();
    let reply = answer(page.network_event_log().dialogs(), true);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn sandboxed_modal_policy_suppresses_child_prompt_without_skipping_its_trusted_event() {
    let html = format!(
        r#"{HTML}<iframe sandbox="allow-scripts allow-same-origin" srcdoc="<script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script>"></iframe>"#
    );
    let mut page = open(&html).await;
    let target = root(&mut page);
    activate(&mut page, target);
    let broker = page.network_event_log().dialogs();
    broker.configure_context(true).unwrap();
    assert!(check(&mut page.rt, target, 1000).unwrap());
    assert_eq!(value(&mut page, "frames[0].calls").await, 1);
    assert!(broker.pending_requests().unwrap().is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn cross_origin_child_uses_its_native_realm_and_the_same_top_level_dialog_owner() {
    let site = site().await;
    let html = format!("{HTML}<iframe src='{}/child'></iframe>", site.base);
    let origin = site.base.replace("127.0.0.1", "localhost");
    let mut page = PageSession::open(&html, &origin, "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    let child = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.input_in_document(&child, &json!([{"click":"#activate"}]))
        .await
        .unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    assert_eq!(reply.join().unwrap().owner, target.to_string());
    assert_eq!(
        serde_json::from_str::<Value>(
            &page
                .read_in_document(&child, "return beforeCalls;")
                .unwrap()
        )
        .unwrap(),
        1
    );
    let events: Value = serde_json::from_str(&page.drain_network_log()).unwrap();
    let event = events
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "beforeunload")
        .unwrap();
    assert_eq!(event["context"]["frame"]["pageId"], target.to_string());
    assert_eq!(event["context"]["frame"]["path"], json!([0]));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn authored_popup_close_runs_the_gate_once_and_preserves_a_declined_popup() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    page.eval_expression("window.peer=open('about:blank');0")
        .await
        .unwrap();
    let popup = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.target != target.to_string())
        .unwrap()
        .target
        .parse::<u64>()
        .unwrap();
    page.set_target_content(popup, LEAVE_PAGE, "load", Some(2000))
        .await
        .unwrap();
    activate(&mut page, popup);
    let reply = answer(page.network_event_log().dialogs(), false);
    page.eval_target_expression(popup, "close();0", false, false)
        .await
        .unwrap();
    reply.join().unwrap();
    assert!(
        !page
            .auxiliary_event_log()
            .info(&popup.to_string())
            .unwrap()
            .closed
    );
    assert_eq!(native_value(&mut page, popup, "return beforeCalls;"), 1);
    let _ = page.auxiliary_event_log().take();
    let reply = answer(page.network_event_log().dialogs(), true);
    let _ = page
        .eval_target_expression(popup, "close();0", false, false)
        .await;
    reply.join().unwrap();
    assert!(
        page.auxiliary_event_log()
            .info(&popup.to_string())
            .unwrap()
            .closed
    );
    assert_eq!(
        page.auxiliary_event_log()
            .take()
            .into_iter()
            .filter(|event| matches!(event, crate::AuxiliaryPageEvent::Closed { .. }))
            .count(),
        1
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_while_prompt_waits_cleans_modal_and_allows_next_leave() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("onbeforeunload=e=>e.preventDefault();void 0")
        .await
        .unwrap();
    let broker = page.network_event_log().dialogs();
    broker.configure_context(true).unwrap();
    let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    page.set_command_cancel_flag(canceled.clone());
    let pending = broker.clone();
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(90);
        while pending.pending_requests().unwrap().is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        canceled.store(true, Ordering::Release);
    });
    assert!(check(&mut page.rt, target, 90000)
        .unwrap_err()
        .contains("canceled"));
    thread.join().unwrap();
    assert!(broker.pending_requests().unwrap().is_empty());
    page.set_command_cancel_flag(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        false,
    )));
    let reply = answer(broker, true);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn declined_frame_driver_navigation_and_authored_source_preserve_native_document() {
    let html = format!(
        r#"{HTML}<iframe id=child srcdoc="<button id=activate>Activate</button><script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script>"></iframe>"#
    );
    let mut page = open(&html).await;
    let target = root(&mut page);
    let child = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.input_in_document(&child, &json!([{"click":"#activate"}]))
        .await
        .unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    let result = page.begin_document_navigation(&child, "about:blank");
    assert!(matches!(result,Err(error) if error.contains("beforeunload")));
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "[frames[0].calls,frames[0].location.href]").await,
        json!([1, "about:srcdoc"])
    );
    let reply = answer(page.network_event_log().dialogs(), false);
    page.eval_expression(
        "document.getElementById('child').srcdoc='<body>replacement</body>';void 0",
    )
    .await
    .unwrap();
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "[frames[0].calls,frames[0].location.href]").await,
        json!([2, "about:srcdoc"])
    );
    assert!(page
        .input_in_document(&child, &json!([{"click":"#activate"}]))
        .await
        .is_ok());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn removed_descendants_do_not_cancel_the_parent_leave() {
    let mut page=open("<iframe id=child srcdoc='<script>onbeforeunload=e=>e.preventDefault()</script>'></iframe><script>onbeforeunload=()=>{document.getElementById('child').remove()}</script>").await;
    let target = root(&mut page);
    assert!(check(&mut page.rt, target, 1000).unwrap());
    assert_eq!(value(&mut page, "frames.length").await, 0);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn body_reflection_forwards_to_its_native_window_and_inert_body_is_null() {
    let mut page = open("<iframe srcdoc='<body></body>'></iframe>").await;
    page.eval_expression("window.f=()=>null;window.bodySlot=Object.getOwnPropertyDescriptor(HTMLBodyElement.prototype,'onbeforeunload');window.inert=document.implementation.createHTMLDocument('x').body;bodySlot.set.call(inert,f);bodySlot.set.call(frames[0].document.body,f);void 0").await.unwrap();
    assert_eq!(value(&mut page,"[bodySlot.get.call(inert),bodySlot.get.call(frames[0].document.body)===f,frames[0].onbeforeunload===f]").await,json!([null,true,true]));
    assert_eq!(value(&mut page,"(()=>{const slot=Object.getOwnPropertyDescriptor(window,'onbeforeunload');try{slot.get.call({});return false}catch(e){return e instanceof TypeError}})()").await,true);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn dismissed_root_prompt_still_fires_the_remaining_live_descendants_once() {
    let html = format!(
        r#"{HTML}<script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script><iframe srcdoc="<script>window.calls=0;onbeforeunload=e=>{{calls++;e.preventDefault()}}</script>"></iframe>"#
    );
    let mut page = open(&html).await;
    let target = root(&mut page);
    activate(&mut page, target);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "[calls,frames[0].calls]").await,
        json!([1, 1])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn inline_attribute_reserves_native_handler_order_before_later_stop_listener() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("window.order=[];document.body.setAttribute('onbeforeunload',\"order.push('attribute');return ''\");addEventListener('beforeunload',e=>{order.push('later');e.stopImmediatePropagation()});void 0").await.unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(
        value(&mut page, "order").await,
        json!(["attribute", "later"])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn implicit_write_clears_handler_but_active_parser_insertion_keeps_native_slot() {
    let mut page = open(HTML).await;
    page.eval_expression("document.open();window.keep=()=>null;onbeforeunload=keep;document.write('<p>one</p>');document.writeln('<p>two</p>');void 0").await.unwrap();
    assert_eq!(value(&mut page, "onbeforeunload===keep").await, true);
    page.eval_expression("document.close();document.write('<p>replacement</p>');void 0")
        .await
        .unwrap();
    assert_eq!(value(&mut page, "onbeforeunload").await, Value::Null);
    page.eval_expression(
        "document.close();onbeforeunload=()=>null;document.writeln('<p>next</p>');void 0",
    )
    .await
    .unwrap();
    assert_eq!(value(&mut page, "onbeforeunload").await, Value::Null);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn object_handler_is_retained_and_never_invoked_as_a_function() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("window.objectHandler={handleEvent(){throw Error('not a function')}};onbeforeunload=objectHandler;void 0").await.unwrap();
    assert_eq!(
        value(&mut page, "onbeforeunload===objectHandler").await,
        true
    );
    assert!(check(&mut page.rt, target, 1000).unwrap());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn set_content_clears_native_beforeunload_handler_and_activates_new_inline_before_guest_script(
) {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    page.eval_expression("window.oldBefore=0;window.oldCustom=0;onbeforeunload=()=>{oldBefore++};addEventListener('custom',()=>{oldCustom++});void 0").await.unwrap();
    page.set_target_content(target,r#"<body onbeforeunload="order.push('new-inline');return ''"><script>window.order=[];addEventListener('beforeunload',event=>{order.push('later');event.stopImmediatePropagation()});dispatchEvent(new Event('custom'))</script>"#,"load",Some(2000)).await.unwrap();
    activate(&mut page, target);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    // setContent preserves the live realm (turbo-surf#658): the window's own
    // addEventListener-registered listeners (oldCustom) survive across replacement,
    // while the native beforeunload-handler slot is reset by the before-unload host.
    assert_eq!(
        value(&mut page, "[oldBefore,oldCustom,order]").await,
        json!([0, 1, ["new-inline", "later"]])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn frame_source_fragment_and_ignored_src_do_not_fire_beforeunload_or_replace_document() {
    let site = site().await;
    let mut page = PageSession::open(
        &format!("<iframe id=child src='{}/child'></iframe>", site.base),
        &format!("{}/root", site.base),
        "",
        "",
        3000,
    )
    .await
    .unwrap();
    let target = root(&mut page);
    page.eval_expression("window.frameCalls=0;window.originalDocument=frames[0].document;frames[0].onbeforeunload=()=>{frameCalls++};document.getElementById('child').src=frames[0].location.href+'#next';void 0").await.unwrap();
    assert_eq!(
        value(
            &mut page,
            "[frameCalls,frames[0].document===originalDocument,frames[0].location.hash]"
        )
        .await,
        json!([0, true, "#next"])
    );
    page.set_target_content(
        target,
        "<iframe id=child srcdoc='<body>srcdoc</body>'></iframe>",
        "load",
        Some(2000),
    )
    .await
    .unwrap();
    page.eval_expression("window.frameCalls=0;window.originalDocument=frames[0].document;frames[0].onbeforeunload=()=>{frameCalls++};document.getElementById('child').src='https://invalid.test/ignored';void 0").await.unwrap();
    assert_eq!(value(&mut page,"[frameCalls,frames[0].document===originalDocument,frames[0].document.body.textContent]").await,json!([0,true,"srcdoc"]));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn trusted_host_beforeunload_ignores_poisoned_guest_weakmap_methods() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    activate(&mut page, target);
    page.eval_expression("window.weakHits=[];window.savedWeak={get:WeakMap.prototype.get,set:WeakMap.prototype.set,has:WeakMap.prototype.has};onbeforeunload=e=>{e.returnValue='stay'};for(const key of ['get','set','has'])WeakMap.prototype[key]=function(){weakHits.push(key);throw Error('poisoned')};void 0").await.unwrap();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    page.eval_expression(
        "for(const key of ['get','set','has'])WeakMap.prototype[key]=savedWeak[key];void 0",
    )
    .await
    .unwrap();
    assert_eq!(value(&mut page, "weakHits").await, json!([]));
    page.close();
}

fn activate_from_test_engine<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    let document = v8::Local::<v8::Object>::try_from(args.get(0)).unwrap();
    user_activation::activate_host_document(scope, document);
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_frame_source_cannot_replace_the_source_of_an_inflight_initial_load() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        let context = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        )
        .unwrap();
        let scope = &mut v8::ContextScope::new(scope, context);
        let namespace = crate::browser_env::engine_namespace(scope).unwrap();
        let callback = v8::Function::new(scope, activate_from_test_engine).unwrap();
        let key = v8::String::new(scope, "beforeUnloadTestActivate").unwrap();
        assert_eq!(
            namespace.set(scope, key.into(), callback.into()),
            Some(true)
        );
    }
    let reply = answer(page.network_event_log().dialogs(), false);
    native_value(&mut page,target,"globalThis.childBeforeCalls=0;const frame=document.createElement('iframe');frame.id='race';frame.srcdoc='<body>ORIGINAL</body>';document.body.appendChild(frame);const child=frame.contentWindow;__tsNs.beforeUnloadTestActivate(child.document);child.onbeforeunload=event=>{childBeforeCalls++;event.preventDefault()};frame.srcdoc='<body>REJECTED</body>';return true;");
    reply.join().unwrap();
    page.eval_expression("void 0").await.unwrap();
    assert_eq!(
        value(
            &mut page,
            "[childBeforeCalls,document.getElementById('race').contentDocument.body.textContent]"
        )
        .await,
        json!([1, "ORIGINAL"])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn declined_child_form_releases_its_native_form_policy_context() {
    let site = site().await;
    let mut page = PageSession::open(
        &format!("<iframe id=child src='{}/child'></iframe>", site.base),
        &format!("{}/root", site.base),
        "",
        "",
        3000,
    )
    .await
    .unwrap();
    let target = root(&mut page);
    let child = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.eval_expression("window.originalChild=frames[0].document;void 0")
        .await
        .unwrap();
    let policies = page.rt.op_state().borrow().borrow::<CspContexts>().0.len();
    let before = site
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with("POST "))
        .count();
    let reply = answer(page.network_event_log().dialogs(), false);
    let _ = page
        .input_in_document(&child, &json!([{"click":"#send"}]))
        .await;
    reply.join().unwrap();
    assert_eq!(
        page.rt.op_state().borrow().borrow::<CspContexts>().0.len(),
        policies
    );
    assert_eq!(
        site.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST "))
            .count(),
        before
    );
    assert_eq!(
        value(&mut page, "frames[0].document===originalChild").await,
        true
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn removing_srcdoc_without_src_runs_normal_blank_leave_and_never_throws_url_parse_error() {
    let mut page = open("<iframe id=child srcdoc='<body>old</body>'></iframe>").await;
    page.eval_expression("window.blankCalls=0;frames[0].onbeforeunload=()=>{blankCalls++};document.getElementById('child').removeAttribute('srcdoc');void 0").await.unwrap();
    assert_eq!(
        value(
            &mut page,
            "[blankCalls,frames[0].document.body.textContent]"
        )
        .await,
        json!([1, ""])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn frame_manual_leave_uses_outer_host_deadline_and_cleans_up_without_replay() {
    for driver in [true, false] {
        let mut page =
            open("<iframe id=child srcdoc='<button id=activate>Activate</button>'></iframe>").await;
        let target = root(&mut page);
        let child = page
            .documents(target)
            .unwrap()
            .into_iter()
            .find(|doc| !doc.is_main_frame())
            .unwrap();
        page.eval_expression("window.leaveCalls=0;window.originalDocument=frames[0].document;frames[0].onbeforeunload=event=>{leaveCalls++;event.preventDefault()};void 0").await.unwrap();
        page.input_in_document(&child, &json!([{"click":"#activate"}]))
            .await
            .unwrap();
        let broker = page.network_event_log().dialogs();
        broker.configure_context(true).unwrap();
        page.set_execution_budget_for_testing(50);
        let started = Instant::now();
        let error = if driver {
            page.begin_document_navigation(&child, "about:blank")
                .err()
                .expect("manual leave without reply must reach the outer deadline")
        } else {
            page.eval_expression(
                "document.getElementById('child').srcdoc='<body>rejected</body>';void 0",
            )
            .await
            .unwrap_err()
        };
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "blocking beforeunload exceeded its outer host deadline: {error}"
        );
        assert!(
            error.contains("deadline") || error.contains("budget") || error.contains("interrupted"),
            "unexpected failure: {error}"
        );
        assert!(broker.pending_requests().unwrap().is_empty());
        page.set_execution_budget_for_testing(2000);
        page.eval_expression("void 0").await.unwrap();
        assert_eq!(value(&mut page,"[leaveCalls,frames[0].document===originalDocument,frames[0].document.body.textContent]").await,json!([1,true,"Activate"]));
        page.input_in_document(&child, &json!([{"click":"#activate"}]))
            .await
            .unwrap();
        let reply = answer(broker, true);
        let navigation = page
            .begin_document_navigation(&child, "about:blank")
            .unwrap();
        reply.join().unwrap();
        assert_eq!(value(&mut page, "leaveCalls").await, 2);
        drop(navigation);
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn existing_target_open_decline_keeps_owner_and_accept_fetches_once() {
    let site = site().await;
    let mut page = PageSession::open(LEAVE_PAGE, &format!("{}/one", site.base), "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    activate(&mut page, target);
    let before = history(&page, target);
    let reply = answer(page.network_event_log().dialogs(), false);
    assert_eq!(
        page.eval_target_expression(target, "open('/two','_self')===null", false, true)
            .await
            .unwrap(),
        "true"
    );
    reply.join().unwrap();
    assert_eq!(history(&page, target), before);
    assert!(site.requests.lock().unwrap().is_empty());
    let baseline = page
        .rt
        .op_state()
        .borrow()
        .borrow::<NetworkLog>()
        .current_navigation_revision(target)
        .unwrap()
        .to_string();
    let reply = answer(page.network_event_log().dialogs(), true);
    assert_eq!(
        page.eval_target_expression(target, "open('/two','_self')===window", false, true)
            .await
            .unwrap(),
        "true"
    );
    reply.join().unwrap();
    page.finish_target_action_since(target, &baseline)
        .await
        .unwrap();
    finish_root_load(&mut page, target).await;
    assert_eq!(
        site.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("GET /two "))
            .count(),
        1
    );
    assert_eq!(
        history(&page, target)["entries"].as_array().unwrap().len(),
        before["entries"].as_array().unwrap().len() + 1
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn authored_history_leave_queues_one_permit_and_dismissal_preserves_ledger() {
    let site = site().await;
    let mut page = PageSession::open(LEAVE_PAGE, &format!("{}/one", site.base), "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    page.navigate_target_with_options(
        target,
        &format!("{}/two", site.base),
        "push",
        r#"{"waitUntil":"load"}"#,
    )
    .await
    .unwrap();
    finish_root_load(&mut page, target).await;
    activate(&mut page, target);
    let before = history(&page, target);
    let count = site.requests.lock().unwrap().len();
    let reply = answer(page.network_event_log().dialogs(), false);
    let declined = page
        .eval_target_expression(target, "history.back();0", false, false)
        .await;
    if let Err(error) = declined {
        assert!(error.contains("beforeunload"), "{error}");
    }
    reply.join().unwrap();
    assert_eq!(history(&page, target), before);
    assert_eq!(site.requests.lock().unwrap().len(), count);
    let baseline = page
        .rt
        .op_state()
        .borrow()
        .borrow::<NetworkLog>()
        .current_navigation_revision(target)
        .unwrap()
        .to_string();
    let reply = answer(page.network_event_log().dialogs(), true);
    page.eval_target_expression(target, "history.back();0", false, false)
        .await
        .unwrap();
    reply.join().unwrap();
    page.finish_target_action_since(target, &baseline)
        .await
        .unwrap();
    finish_root_load(&mut page, target).await;
    assert_eq!(
        site.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("GET /one "))
            .count(),
        1
    );
    assert_eq!(
        history(&page, target)["index"].as_u64().unwrap() + 1,
        before["index"].as_u64().unwrap()
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn running_leave_blocks_new_windows_history_and_existing_frame_source_changes() {
    let site = site().await;
    let mut page = PageSession::open(LEAVE_PAGE, &format!("{}/one", site.base), "", "", 3000)
        .await
        .unwrap();
    let target = root(&mut page);
    page.navigate_target_with_options(target, &format!("{}/two", site.base), "push", "{}")
        .await
        .unwrap();
    finish_root_load(&mut page, target).await;
    page.eval_expression("window.first=document.createElement('iframe');first.srcdoc='<p>First</p>';document.body.appendChild(first);window.second=document.createElement('iframe');second.srcdoc='<p>Second</p>';document.body.appendChild(second);0").await.unwrap();
    page.eval_expression("window.originalChild=second.contentDocument;window.historyAttempts=0;onbeforeunload=e=>{window.openBlocked=open('about:blank','blocked')===null;historyAttempts++;try{history.back()}catch(error){window.historyError=String(error)}second.srcdoc='<p>Rejected</p>';e.preventDefault()};0").await.unwrap();
    activate(&mut page, target);
    let before = history(&page, target);
    let requests = site.requests.lock().unwrap().len();
    let pages = page.auxiliary_event_log().pages().len();
    let reply = answer(page.network_event_log().dialogs(), false);
    assert!(!check(&mut page.rt, target, 1000).unwrap());
    reply.join().unwrap();
    assert_eq!(native_value(&mut page,target,"return [openBlocked,historyAttempts,second.contentDocument===originalChild,second.contentDocument.body.textContent];"),json!([true,1,true,"Second"]));
    assert_eq!(history(&page, target), before);
    assert_eq!(site.requests.lock().unwrap().len(), requests);
    assert_eq!(page.auxiliary_event_log().pages().len(), pages);
    page.eval_expression("second.srcdoc='<p>Accepted</p>';0")
        .await
        .unwrap();
    assert_eq!(
        value(&mut page, "second.contentDocument.body.textContent").await,
        "Accepted"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_guard_reentry_retired_owner_and_explicit_interrupt_are_rejected() {
    let mut page = open(HTML).await;
    let target = root(&mut page);
    page.eval_expression("window.peer=open('about:blank');0")
        .await
        .unwrap();
    let popup = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.target != target.to_string())
        .unwrap()
        .target
        .parse::<u64>()
        .unwrap();
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        let owner = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        )
        .unwrap();
        let leases = documents(scope, owner).unwrap();
        let running = enter(&leases).unwrap();
        assert!(enter(&leases).err().unwrap().contains("Reentrant"));
        assert!(!check_scope(scope, owner, None).unwrap());
        drop(running);
        let firing = begin_firing(scope).unwrap();
        assert!(!check_scope(scope, owner, None).unwrap());
        let id = turbo_dom_browser_env::host_internals::AuxiliaryContextId(target);
        assert!(!auxiliary_pages::queue_navigation(
            scope,
            id,
            id,
            owner,
            "https://before.test/blocked".into(),
            false
        ));
        assert!(auxiliary_pages::queue_history_navigation(
            scope,
            owner,
            id,
            "https://before.test/blocked".into(),
            auxiliary_navigation::HistoryMode::Reload
        )
        .unwrap_err()
        .contains("beforeunload"));
        drop(firing);
        assert!(check_scope(scope, owner, None).unwrap());
        let stopped = std::sync::atomic::AtomicBool::new(false);
        assert!(interrupted(
            scope,
            Some(Instant::now() - Duration::from_millis(1)),
            &stopped
        )
        .unwrap_err()
        .contains("deadline"));
        {
            v8::tc_scope!(let interrupted_scope, scope);
            let code = v8::String::new(interrupted_scope, "0").unwrap();
            let script = v8::Script::compile(interrupted_scope, code, None).unwrap();
            interrupted_scope.thread_safe_handle().terminate_execution();
            assert!(script.run(interrupted_scope).is_none());
            assert!(interrupted(interrupted_scope, None, &stopped)
                .unwrap_err()
                .contains("deadline"));
            interrupted_scope.cancel_terminate_execution();
        }
        let peer = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(popup),
        )
        .unwrap();
        let document = peer
            .get_slot::<ActiveDocument>()
            .unwrap()
            .0
            .to_local(scope)
            .unwrap();
        let lease = Lease {
            context: peer,
            document,
        };
        assert!(auxiliary_pages::close(scope, peer));
        assert!(!live_source(scope, &lease, false).unwrap());
        assert!(live_source(scope, &lease, true)
            .unwrap_err()
            .contains("changed or retired"));
    }
    assert_eq!(value(&mut page, "6*7").await, 42);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn document_stream_rejects_element_receiver_and_inert_reset_keeps_window_handler() {
    let mut page = open(HTML).await;
    let result=value(&mut page,"(()=>{const handler=()=>{};onbeforeunload=handler;const inert=document.implementation.createHTMLDocument('sink');inert.open();inert.write('<p>Inert</p>');inert.close();let invalid=false;try{Document.prototype.open.call(document.body)}catch(error){invalid=error instanceof TypeError}return [invalid,inert.body.textContent,onbeforeunload===handler]})()").await;
    assert_eq!(result, json!([true, "Inert", true]));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn blob_frame_replacement_preserves_owner_and_driver_rejects_unsupported_scheme() {
    use crate::DocumentHandle;
    fn text(page: &mut PageSession, document: &DocumentHandle) -> Value {
        serde_json::from_str(
            &page
                .read_in_document(document, "return document.body.textContent;")
                .unwrap(),
        )
        .unwrap()
    }
    let mut page = open(HTML).await;
    let target = root(&mut page);
    let setup=value(&mut page,"(async()=>{let phase='setup';try{window.first=document.createElement('iframe');first.srcdoc='<p>Other</p>';document.body.appendChild(first);window.blobFrame=document.createElement('iframe');window.blobOne=URL.createObjectURL(new Blob(['<p>One</p>'],{type:'text/html'}));window.blobTwo=URL.createObjectURL(new Blob(['<p>Two</p>'],{type:'text/html'}));const loaded=new Promise(done=>blobFrame.onload=done);phase='load';blobFrame.src=blobOne;document.body.appendChild(blobFrame);await loaded;return {urls:[blobOne,blobTwo]}}catch(error){return {error:{phase,name:error.name,message:error.message}}}})()").await;
    assert!(
        setup.get("error").is_none(),
        "blob setup diagnostic: {setup}"
    );
    // Diagnose the old guest-access failure without using that access for ownership.
    let guest=value(&mut page,"(()=>{const probe=fn=>{try{return {value:fn()}}catch(error){return {name:error.name,message:error.message}}};return {documentRead:probe(()=>blobFrame.contentDocument.body.textContent),reloadMember:probe(()=>typeof blobFrame.contentWindow.location.reload),historyMember:probe(()=>typeof blobFrame.contentWindow.history)}})()").await;
    eprintln!("blob guest access diagnostic: {guest}");
    let one_url = setup["urls"][0].as_str().unwrap();
    let one = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| doc.url() == Some(one_url))
        .unwrap();
    assert_eq!(text(&mut page, &one), "One");
    assert_eq!(one.page_id(), target);
    assert!(!one.is_main_frame());
    assert_eq!(value(&mut page,"(async()=>{const loaded=new Promise(done=>blobFrame.onload=done);blobFrame.src=blobTwo;await loaded;return true})()").await,true);
    let two_url = setup["urls"][1].as_str().unwrap();
    let two = page
        .documents(target)
        .unwrap()
        .into_iter()
        .find(|doc| doc.url() == Some(two_url))
        .unwrap();
    assert_eq!(text(&mut page, &two), "Two");
    assert!(page.read_in_document(&one, "return true;").is_err());
    // Driver frame routes retain the existing HTTP(S)/about:blank restriction.
    let reload = page
        .begin_document_reload(&two)
        .err()
        .expect("blob reload must reject");
    assert_eq!(reload, "Frame navigation supports HTTP(S) or about:blank");
    let navigation = page
        .begin_document_navigation(&two, two_url)
        .err()
        .expect("blob driver navigation must reject");
    assert_eq!(
        navigation,
        "Frame navigation supports HTTP(S) or about:blank"
    );
    assert_eq!(text(&mut page, &two), "Two");
    assert_eq!(two.page_id(), target);
    page.eval_expression("URL.revokeObjectURL(blobOne);URL.revokeObjectURL(blobTwo);0")
        .await
        .unwrap();
    page.close();
}

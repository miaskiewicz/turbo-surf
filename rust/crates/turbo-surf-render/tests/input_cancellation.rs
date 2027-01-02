//! Dropping a host future must not grant its old Document a later input turn.
use serde_json::json;
use std::time::Duration;
use turbo_surf_render::{PageSession, PageSessionOptions, WindowTimerMode};

async fn open() -> PageSession {
    PageSession::open_with_document_response_and_options(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        PageSessionOptions {
            window_timer_mode: WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_input_can_be_canceled_without_late_release_or_click() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    assert!(!page.cancel_document_input(&document).unwrap());
    page.eval("globalThis.events=[];for(const kind of ['pointerdown','pointerup','click'])document.addEventListener(kind,()=>events.push(kind))").await.unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        page.input_in_document(
            &document,
            &json!([{"mouse":{"kind":"click","x":20.,"y":20.,"delay_ms":300}}])
        )
    )
    .await
    .is_err());
    assert!(page.cancel_document_input(&document).unwrap());
    assert!(!page.cancel_document_input(&document).unwrap());
    page.input(&json!([{"wait":350}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\"]"
    );
    page.input(&json!([{"click":"#q"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\",\"pointerdown\",\"pointerup\",\"click\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_new_input_retires_an_abandoned_run_before_dispatch() {
    let mut page = open().await;
    page.eval("globalThis.clicks=0;document.addEventListener('click',()=>clicks++)")
        .await
        .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        page.input(&json!([{"mouse":{"kind":"click","x":20.,"y":20.,"delay_ms":300}}]))
    )
    .await
    .is_err());
    page.input(&json!([{"click":"#q"},{"wait":350}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=String(clicks)")
            .await
            .unwrap(),
        "1"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_foreign_document_cannot_cancel_the_owned_run() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let own = page.documents(root).unwrap().remove(0);
    let mut peer = open().await;
    let peer_root = peer.auxiliary_root_id().unwrap();
    let foreign = peer.documents(peer_root).unwrap().remove(0);
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        page.input(&json!([{"wait":300}]))
    )
    .await
    .is_err());
    assert!(!page.cancel_document_input(&foreign).unwrap());
    assert!(page.cancel_document_input(&own).unwrap());
    peer.input(&json!([{"click":"#q"}])).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn closed_document_cancellation_preserves_a_popup_held_button() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let old = page.documents(root).unwrap().remove(0);
    page.eval_expression("window.open('about:blank','peer');void 0")
        .await
        .unwrap();
    let peer = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|entry| entry.source_page.as_deref() == Some(&root.to_string()))
        .unwrap()
        .target
        .parse()
        .unwrap();
    page.eval_target_expression(peer,"document.body.innerHTML='<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>peer</button>';globalThis.buttons=[];document.addEventListener('pointermove',e=>buttons.push(e.buttons));void 0",false,false).await.unwrap();
    let popup = page.documents(peer).unwrap().remove(0);
    page.input_in_document(
        &popup,
        &json!([{"mouse":{"kind":"move","x":20.,"y":20.}},{"mouse":{"kind":"down"}}]),
    )
    .await
    .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        page.input_in_document(
            &old,
            &json!([{"mouse":{"kind":"click","x":20.,"y":20.,"delay_ms":300}}])
        )
    )
    .await
    .is_err());
    page.close_target(root).unwrap();
    assert!(page.cancel_document_input(&old).unwrap());
    page.input_in_document(&popup, &json!([{"mouse":{"kind":"move","x":21.,"y":21.}}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(&popup, "return buttons;").unwrap(),
        "[0,1]"
    );
    page.input_in_document(&popup, &json!([{"mouse":{"kind":"up"}}]))
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn a_stopped_guest_key_handler_cannot_dispatch_later_input() {
    let mut page = PageSession::open("<input id=q>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("globalThis.keys=[];document.addEventListener('keydown',e=>{keys.push(e.key);if(e.key==='a')while(true){}});document.addEventListener('keyup',e=>keys.push('up:'+e.key))").await.unwrap();
    page.set_execution_budget_for_testing(100);
    let error = page
        .input(&json!([{"focus":"#q"},{"press":"a"},{"press":"b"}]))
        .await
        .unwrap_err();
    assert!(error.contains("execution budget"), "{error}");
    page.set_execution_budget_for_testing(60000);
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"a\"]"
    );
    page.input(&json!([{"press":"c"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"a\",\"c\",\"up:c\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn mouse_delay_uses_host_time_with_the_default_accelerated_page_clock() {
    let mut page = PageSession::open(
        "<button style='width:100px;height:100px'>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.events=[];for(const kind of ['pointerdown','pointerup','click'])document.addEventListener(kind,()=>events.push(kind))").await.unwrap();
    let started = std::time::Instant::now();
    page.input(&json!([{"mouse":{"kind":"click","x":20.,"y":20.,"delay_ms":200}}]))
        .await
        .unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "mouse delay was accelerated: {:?}",
        started.elapsed()
    );
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\",\"pointerup\",\"click\"]"
    );
    page.eval("events=[]").await.unwrap();
    page.set_execution_budget_for_testing(100);
    let error = page
        .input(&json!([{"mouse":{"kind":"click","x":20.,"y":20.,"delay_ms":200}}]))
        .await
        .unwrap_err();
    assert!(error.contains("execution budget"), "{error}");
    page.set_execution_budget_for_testing(60000);
    page.input(&json!([{"press":"Escape"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cross_thread_cancel_during_sync_guest_work_stops_the_next_trusted_event() {
    use std::io::{Read, Write};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let flag = Arc::new(AtomicBool::new(false));
    let server_flag = flag.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let count = stream.read(&mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes[..count])
            .unwrap()
            .starts_with("GET /cancel HTTP/1.1"));
        server_flag.store(true, Ordering::Release);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
    });
    let mut page = PageSession::open("<input id=q>", &origin, "", "", 240000)
        .await
        .unwrap();
    page.eval("globalThis.keys=[];document.addEventListener('keydown',e=>{keys.push(e.key);if(e.key==='a'){const request=new XMLHttpRequest();request.open('GET','/cancel',false);request.send();}});document.addEventListener('keyup',e=>keys.push('up:'+e.key))").await.unwrap();
    page.set_command_cancel_flag(flag);
    let error = page
        .input(&json!([{"focus":"#q"},{"press":"a"},{"press":"b"}]))
        .await
        .unwrap_err();
    assert!(error.contains("canceled"), "{error}");
    server.join().unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"a\"]"
    );
    page.set_command_cancel_flag(Arc::new(AtomicBool::new(false)));
    page.input(&json!([{"press":"c"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"a\",\"c\",\"up:c\"]"
    );
}

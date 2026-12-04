//! A queued message in another Page cannot suppress the selected Page's timers.
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn peer_window_message_does_not_starve_root_completion_timer() {
    let mut page = PageSession::open("<body>", "https://message-timer.test/", "", "", 3000)
        .await
        .unwrap();
    page.eval_expression("globalThis.peer=window.open('about:blank','message-peer');void 0")
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let peer = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.source_page.as_deref() == Some(&root.to_string()))
        .unwrap()
        .target
        .parse::<u64>()
        .unwrap();
    page.read_target_engine(
        peer,
        "globalThis.messages=[];onmessage=event=>messages.push(event.data);return 'armed'",
    )
    .unwrap();
    let result = page.eval_expression("new Promise(resolve=>{peer.postMessage('peer-message','*');setTimeout(()=>resolve('timer-finished'),1)})")
        .await;
    assert_eq!(result.unwrap(), "timer-finished");
    assert_eq!(
        page.read_target_engine(peer, "return messages").unwrap(),
        "[]"
    );
    assert_eq!(
        page.eval_target_expression(
            peer,
            "new Promise(resolve=>setTimeout(()=>resolve(messages),1))",
            false,
            true
        )
        .await
        .unwrap(),
        "[\"peer-message\"]"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn own_window_message_still_precedes_its_timer() {
    let mut page = PageSession::open("<body>", "https://message-timer.test/", "", "", 3000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let fired = page.read_target_engine(root, "globalThis.order=[];onmessage=()=>order.push('message');postMessage('own','*');setTimeout(()=>order.push('timer'),0);__tsNs.runTimers(1);return order.includes('timer')")
        .unwrap();
    assert_eq!(fired, "false", "own queued message must hold its timer");
    let result = page
        .eval_json_expression("new Promise(resolve=>setTimeout(()=>resolve(order),1))")
        .await
        .unwrap();
    assert_eq!(result, "[\"message\",\"timer\"]");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn queued_message_for_root_still_holds_its_timer() {
    let mut page = PageSession::open("<body>", "https://message-timer.test/", "", "", 3000)
        .await
        .unwrap();
    page.eval_expression("window.open('about:blank','message-peer');void 0")
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let peer = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.source_page.as_deref() == Some(&root.to_string()))
        .unwrap()
        .target
        .parse::<u64>()
        .unwrap();
    page.read_target_engine(root, "globalThis.order=[];onmessage=()=>order.push('message');setTimeout(()=>order.push('timer'),0);return 'armed'")
        .unwrap();
    page.read_target_engine(
        peer,
        "opener.postMessage('root-message','*');return 'posted'",
    )
    .unwrap();
    assert_eq!(
        page.read_target_engine(root, "__tsNs.runTimers(1);return order")
            .unwrap(),
        "[]",
        "the root's queued message holds the root's timer"
    );
    assert_eq!(
        page.eval_json_expression("new Promise(resolve=>setTimeout(()=>resolve(order),1))")
            .await
            .unwrap(),
        "[\"timer\",\"message\"]"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn peer_message_does_not_hold_realtime_document_eval() {
    let mut page = PageSession::open_with_document_response_and_options(
        "<input id=q>",
        "https://message-timer.test/",
        "",
        "",
        3000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        turbo_surf_render::PageSessionOptions {
            window_timer_mode: turbo_surf_render::WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.eval_in_document(
        &document,
        "globalThis.peer=window.open('about:blank','message-peer');void 0",
    )
    .await
    .unwrap();
    let result = page.eval_in_document(&document, "new Promise(resolve=>{peer.postMessage('peer-message','*');setTimeout(()=>resolve('timer-finished'),1)})").await;
    assert_eq!(result.unwrap(), "\"timer-finished\"");
    page.close();
}

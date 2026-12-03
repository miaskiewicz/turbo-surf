//! Dropping a native receipt cannot commit a queued cached response later.
#[path = "support/popup_contract.rs"]
#[allow(dead_code)]
mod fixture;
use std::time::{Duration, Instant};
use turbo_surf_render::{
    BrowserStorage, DocumentHandle, DocumentNavigation, DocumentResponseMetadata, PageSession,
    PageSessionOptions, WindowTimerMode,
};

async fn open() -> PageSession {
    PageSession::open_with_document_response_and_options(
        "<p>root</p><iframe srcdoc='<p>child</p>'></iframe>",
        "https://frame.test/root",
        "",
        "",
        3000,
        "",
        Default::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            window_timer_mode: WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap()
}
async fn committed(page: &mut PageSession, navigation: &DocumentNavigation) -> DocumentHandle {
    let root_id = page.auxiliary_root_id().unwrap();
    let root = page.documents(root_id).unwrap().remove(0);
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(document) = page.document_navigation_result(navigation).unwrap() {
            return document;
        }
        assert!(Instant::now() < end, "native history failed to settle");
        page.poll_document_work(&root).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
#[tokio::test(flavor = "current_thread")]
async fn dropping_a_cached_history_receipt_keeps_the_current_document_and_cursor() {
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root_id).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page
        .begin_document_navigation(child, "about:blank")
        .unwrap();
    let blank = committed(&mut page, &navigation).await;
    drop(navigation);
    let canceled = page.begin_document_history(&blank, -1).unwrap();
    drop(canceled);
    for _ in 0..5 {
        page.poll_document_work(&docs[0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        page.read_in_document(&blank, "return location.href;")
            .unwrap(),
        "\"about:blank\""
    );
    assert!(page.begin_document_history(&blank, 1).is_err());
    let accepted = page.begin_document_history(&blank, -1).unwrap();
    let restored = committed(&mut page, &accepted).await;
    assert_ne!(restored.generation(), blank.generation());
    assert_eq!(
        page.read_in_document(&restored, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"child\""
    );
    assert!(page.read_in_document(&blank, "return true;").is_err());
    page.close();
    let mut peer = open().await;
    assert!(peer.document_navigation_result(&accepted).is_err());
    peer.close();
}

#[tokio::test(flavor = "current_thread")]
async fn canceled_local_history_task_cannot_mutate_the_current_entry_later() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(child,"globalThis.events=[];history.pushState({step:1},'');history.pushState({step:2},'');addEventListener('popstate',e=>events.push([e.state?.step,e.isTrusted]));true").await.unwrap();
    let canceled = page.begin_document_history(child, -1).unwrap();
    drop(canceled);
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,events];")
            .unwrap(),
        "[2,[]]"
    );
    let accepted = page.begin_document_history(child, -1).unwrap();
    let current = committed(&mut page, &accepted).await;
    assert_eq!(current.generation(), child.generation());
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,events];")
            .unwrap(),
        "[1,[[1,true]]]"
    );
    let flag = Arc::new(AtomicBool::new(false));
    page.set_command_cancel_flag(flag.clone());
    let canceled = page.begin_document_history(child, -1).unwrap();
    flag.store(true, Ordering::Release);
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    assert!(page
        .document_navigation_result(&canceled)
        .unwrap_err()
        .contains("canceled"));
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,events];")
            .unwrap(),
        "[1,[[1,true]]]"
    );
    page.set_command_cancel_flag(Arc::new(AtomicBool::new(false)));
    let forward = page.begin_document_history(child, 1).unwrap();
    committed(&mut page, &forward).await;
    assert_eq!(
        page.read_in_document(child, "return history.state.step;")
            .unwrap(),
        "2"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn fragment_receipts_keep_the_document_and_release_the_navigation_limit() {
    let server = fixture::Server::start().await;
    let mut page = fixture::open(&server.origin, Default::default()).await;
    page.eval("const frame=document.createElement('iframe');frame.src='/child';document.body.append(frame);true")
        .await
        .unwrap();
    fixture::settle(&mut page).await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let mut receipts = Vec::new();
    for index in 0..32 {
        let receipt = page
            .begin_document_navigation(child, &format!("#step-{index}"))
            .unwrap();
        let current = page.document_navigation_result(&receipt).unwrap().unwrap();
        assert_eq!(current.generation(), child.generation());
        receipts.push(receipt);
    }
    let error = page
        .begin_document_navigation(child, "#overflow")
        .err()
        .unwrap();
    assert!(error.contains("32 native frame navigation receipts"));
    assert_eq!(
        page.read_in_document(child, "return location.hash;")
            .unwrap(),
        "\"#step-31\""
    );
    drop(receipts.pop());
    let accepted = page.begin_document_navigation(child, "#accepted").unwrap();
    assert_eq!(
        page.document_navigation_result(&accepted)
            .unwrap()
            .unwrap()
            .generation(),
        child.generation()
    );
    assert_eq!(
        page.read_in_document(child, "return location.hash;")
            .unwrap(),
        "\"#accepted\""
    );
    drop(receipts);
    page.eval("document.querySelector('iframe').remove();true")
        .await
        .unwrap();
    assert!(page
        .document_navigation_result(&accepted)
        .unwrap_err()
        .contains("Frame detached during navigation"));
    drop(accepted);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_frame_navigation_inputs_leave_the_live_document_usable() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    for delta in [i32::MIN, -2, 2, i32::MAX] {
        assert!(page
            .begin_document_history(child, delta)
            .err()
            .unwrap()
            .contains("delta must be -1, 0, or 1"));
    }
    let long_url = format!("https://frame.test/{}", "x".repeat(16 * 1024));
    assert!(page
        .begin_document_navigation(child, &long_url)
        .err()
        .unwrap()
        .contains("URL exceeds 16 KiB"));
    for url in [
        "file:///tmp/frame",
        "data:text/html,blocked",
        "about:srcdoc",
    ] {
        assert!(page
            .begin_document_navigation(child, url)
            .err()
            .unwrap()
            .contains("supports HTTP(S) or about:blank"));
    }
    assert_eq!(
        page.read_in_document(child, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"child\""
    );
    let navigation = page
        .begin_document_navigation(child, "about:blank")
        .unwrap();
    let blank = committed(&mut page, &navigation).await;
    assert_eq!(
        page.read_in_document(&blank, "return location.href;")
            .unwrap(),
        "\"about:blank\""
    );
    page.close();
}

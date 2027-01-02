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
        30000,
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
    committed_within(page, navigation, Duration::from_secs(2)).await
}
async fn committed_within(
    page: &mut PageSession,
    navigation: &DocumentNavigation,
    timeout: Duration,
) -> DocumentHandle {
    let root_id = page.auxiliary_root_id().unwrap();
    let root = page.documents(root_id).unwrap().remove(0);
    let end = Instant::now() + timeout;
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

#[tokio::test(flavor = "current_thread")]
async fn navigation_receipt_cannot_follow_its_real_host_into_another_page() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page
        .begin_document_navigation(child, "about:blank")
        .unwrap();
    committed(&mut page, &navigation).await;
    page.eval("globalThis.peer=window.open('', 'host-peer');peer.document.body.append(document.querySelector('iframe'));true")
        .await
        .unwrap();
    assert!(page
        .document_navigation_result(&navigation)
        .unwrap_err()
        .contains("Frame navigation host moved to another Page"));
    assert_eq!(
        page.eval_json_expression("[document.querySelectorAll('iframe').length,peer.document.querySelectorAll('iframe').length]")
            .await
            .unwrap(),
        "[0,1]"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn oversized_network_frame_reloads_its_real_request_after_history_eviction() {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = Vec::new();
            loop {
                let mut chunk = [0; 1024];
                let count = socket.read(&mut chunk).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
                if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    break;
                }
            }
            let first = {
                let mut log = log.lock().unwrap();
                log.push(String::from_utf8(request).unwrap());
                log.len() == 1
            };
            let body = if first {
                format!("<p>large</p><!--{}-->", "\u{0800}".repeat(11 * 1024 * 1024))
            } else {
                "<p>reloaded</p>".into()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
        }
    });
    let mut page = PageSession::open_with_document_response_and_options(
        "<iframe src='/large?request=kept'></iframe>",
        &format!("{origin}/root"),
        "",
        "",
        180_000,
        "",
        Default::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            max_resource_bytes: Some(64 * 1024 * 1024),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    assert_eq!(
        page.read_in_document(child, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"large\""
    );
    assert!(page.begin_document_history(child, 0).is_err());
    let navigation = page.begin_document_reload(child).unwrap();
    let reloaded = committed_within(&mut page, &navigation, Duration::from_secs(30)).await;
    assert_ne!(reloaded.generation(), child.generation());
    assert_eq!(
        page.read_in_document(&reloaded, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"reloaded\""
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert!(request.starts_with("GET /large?request=kept HTTP/1.1\r\n"));
    }
    page.close();
    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn navigation_result_skips_an_earlier_live_iframe_owned_by_another_page() {
    let mut page = PageSession::open("<p>root</p>", "https://frame.test/root", "", "", 5000)
        .await
        .unwrap();
    page.eval("globalThis.peer=window.open('', 'earlier-frame-peer');const peerFrame=peer.document.createElement('iframe');peerFrame.srcdoc='<p>peer kept</p>';peer.document.body.append(peerFrame);const rootFrame=document.createElement('iframe');rootFrame.srcdoc='<p>root child</p>';document.body.append(rootFrame);true")
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page
        .begin_document_navigation(child, "about:blank")
        .unwrap();
    let replacement = committed(&mut page, &navigation).await;
    assert_eq!(replacement.page_id(), root);
    assert_ne!(replacement.generation(), child.generation());
    assert_eq!(
        page.read_in_document(&replacement, "return location.href;")
            .unwrap(),
        "\"about:blank\""
    );
    assert_eq!(
        page.eval_json_expression(
            "peer.document.querySelector('iframe').contentDocument.querySelector('p').textContent"
        )
        .await
        .unwrap(),
        "\"peer kept\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn large_history_import_deadline_keeps_parent_usable_and_complete_state_on_success() {
    async fn observe(
        page: &mut PageSession,
        root: &DocumentHandle,
        receipt: &DocumentNavigation,
    ) -> Result<DocumentHandle, String> {
        let end = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(document) = page.document_navigation_result(receipt)? {
                return Ok(document);
            }
            assert!(
                Instant::now() < end,
                "large history traversal did not settle"
            );
            page.poll_document_work(root).await?;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    for budget in [800, 10_000] {
        let mut page = open().await;
        page.set_command_budget_ms(10_000).unwrap();
        let root_id = page.auxiliary_root_id().unwrap();
        let documents = page.documents(root_id).unwrap();
        let root = &documents[0];
        let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
        page.eval_in_document(child,
            "history.pushState({rows:Array.from({length:200000},(_,id)=>({id,payload:'abcdefghijklmnopqrstuvwx'}))},'');true"
        ).await.unwrap();
        let next = page
            .begin_document_navigation(child, "about:blank")
            .unwrap();
        let blank = observe(&mut page, root, &next).await.unwrap();
        drop(next);
        let back = page.begin_document_history(&blank, -1).unwrap();
        page.set_command_budget_ms(budget).unwrap();
        let result = observe(&mut page, root, &back).await;
        page.set_command_budget_ms(10_000).unwrap();
        assert_eq!(
            page.read_in_document(root, "return document.querySelector('p').textContent;")
                .unwrap(),
            "\"root\""
        );
        match result {
            Ok(restored) => {
                assert_eq!(page.read_in_document(&restored,
                    "const rows=history.state.rows;return rows.length===200000&&rows.every((row,id)=>row.id===id&&row.payload==='abcdefghijklmnopqrstuvwx');"
                ).unwrap(), "true");
            }
            Err(error) => {
                assert_eq!(
                    budget, 800,
                    "generous history import budget failed: {error}"
                );
                assert!(error.contains("execution budget"), "{error}");
                // A failed child import must not poison its parent's native owner.
                page.eval_in_document(root,
                    "document.querySelector('iframe').remove();const next=document.createElement('iframe');next.srcdoc='<p>recovered</p>';document.body.append(next);true"
                ).await.unwrap();
                page.poll_document_work(root).await.unwrap();
                assert_eq!(page.read_in_document(root,
                    "return document.querySelector('iframe').contentDocument.querySelector('p').textContent;"
                ).unwrap(), "\"recovered\"");
            }
        }
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn error_name_getter_can_retire_its_real_frame_during_history_export() {
    let mut page = open().await;
    let target = page.auxiliary_root_id().unwrap();
    let documents = page.documents(target).unwrap();
    let root = &documents[0];
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(root, "globalThis.exportReentries=0;true")
        .await
        .unwrap();
    page.eval_in_document(child, "history.pushState(new Error(),'');true")
        .await
        .unwrap();
    // V8 re-reads Error names while serializing the private cloned history graph.
    page.eval_in_document(child,
        "Object.defineProperty(Error.prototype,'name',{configurable:true,get(){parent.exportReentries++;frameElement.remove();return 'retired'}});true"
    ).await.unwrap();
    let error = match page.begin_document_navigation(child, "about:blank") {
        Err(error) => error,
        Ok(receipt) => {
            let end = Instant::now() + Duration::from_secs(3);
            loop {
                match page.document_navigation_result(&receipt) {
                    Err(error) => break error,
                    Ok(Some(_)) => panic!("a removed frame must not commit navigation"),
                    Ok(None) => {}
                }
                assert!(Instant::now() < end, "removed frame receipt did not settle");
                page.poll_document_work(root).await.unwrap();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    };
    assert!(
        error.contains("detached") || error.contains("retired"),
        "{error}"
    );
    assert_eq!(page.read_in_document(root,
        "return [exportReentries,document.querySelectorAll('iframe').length,document.querySelector('p').textContent];"
    ).unwrap(), "[1,0,\"root\"]");
    assert!(page.read_in_document(child, "return true;").is_err());
    page.eval_in_document(root,
        "const frame=document.createElement('iframe');frame.srcdoc='<p>recovered</p>';document.body.append(frame);true"
    ).await.unwrap();
    page.poll_document_work(root).await.unwrap();
    assert_eq!(page.read_in_document(root,
        "return document.querySelector('iframe').contentDocument.querySelector('p').textContent;"
    ).unwrap(), "\"recovered\"");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn queued_local_traversals_recheck_the_selected_and_removed_entry() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(child, "globalThis.events=[];history.replaceState({step:0},'', 'about:srcdoc#zero');history.pushState({step:1},'', 'about:srcdoc#one');history.pushState({step:2},'', 'about:srcdoc#two');addEventListener('popstate',event=>events.push([event.state.step,location.hash,event.isTrusted]));history.back();history.back();true").await.unwrap();
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,location.hash,events];")
            .unwrap(),
        "[1,\"#one\",[[1,\"#one\",true]]]"
    );
    page.eval_in_document(
        child,
        "history.forward();history.pushState({step:3},'', 'about:srcdoc#three');true",
    )
    .await
    .unwrap();
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    assert_eq!(
        page.read_in_document(
            child,
            "return [history.length,history.state.step,location.hash,events];"
        )
        .unwrap(),
        "[3,3,\"#three\",[[1,\"#one\",true]]]"
    );
    let back = page.begin_document_history(child, -1).unwrap();
    assert_eq!(
        committed(&mut page, &back).await.generation(),
        child.generation()
    );
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,location.hash,events];")
            .unwrap(),
        "[1,\"#one\",[[1,\"#one\",true],[1,\"#one\",true]]]"
    );
    assert_eq!(
        page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn canceling_during_a_local_navigate_dialog_prevents_commit_and_allows_retry() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use turbo_surf_render::DialogReply;
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(child, "history.replaceState({step:0},'', 'about:srcdoc#zero');history.pushState({step:1},'', 'about:srcdoc#one');globalThis.events=[];globalThis.pause=true;navigation.addEventListener('navigate',event=>{if(pause&&event.navigationType==='traverse'){pause=false;alert('cancel while paused')}});navigation.addEventListener('navigateerror',event=>events.push(['error',event.error.name]));addEventListener('popstate',event=>events.push(['pop',event.state.step]));true").await.unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    page.set_command_cancel_flag(flag.clone());
    let log = page.network_event_log();
    log.dialogs().configure_context(true).unwrap();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let events: Vec<serde_json::Value> = serde_json::from_str(&log.drain()).unwrap();
            for event in events {
                if event["event"] == "dialog" {
                    flag.store(true, Ordering::Release);
                    log.dialogs()
                        .respond(
                            &root.to_string(),
                            event["id"].as_str().unwrap().parse().unwrap(),
                            DialogReply::dismissed(),
                        )
                        .unwrap();
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "navigate dialog was not published"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let canceled = page.begin_document_history(child, -1).unwrap();
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    worker.join().unwrap();
    assert!(page
        .document_navigation_result(&canceled)
        .unwrap_err()
        .contains("canceled"));
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,location.hash,events];")
            .unwrap(),
        "[1,\"#one\",[[\"error\",\"AbortError\"]]]"
    );
    page.set_command_cancel_flag(Arc::new(AtomicBool::new(false)));
    let retry = page.begin_document_history(child, -1).unwrap();
    assert_eq!(
        committed(&mut page, &retry).await.generation(),
        child.generation()
    );
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,location.hash,events];")
            .unwrap(),
        "[0,\"#zero\",[[\"error\",\"AbortError\"],[\"pop\",0]]]"
    );
    assert_eq!(
        page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn public_abort_controller_tampering_rejects_local_traversal_and_recovers() {
    let mut page = open().await;
    let root = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(child, "history.replaceState({step:0},'');history.pushState({step:1},'');globalThis.pops=[];addEventListener('popstate',event=>pops.push(event.state.step));globalThis.signalDescriptor=Object.getOwnPropertyDescriptor(AbortController.prototype,'signal');Object.defineProperty(AbortController.prototype,'signal',{configurable:true,get(){throw new Error('page signal getter failed')}});true").await.unwrap();
    let failed = page.begin_document_history(child, -1).unwrap();
    for _ in 0..3 {
        page.poll_document_work(&docs[0]).await.unwrap();
    }
    assert!(page
        .document_navigation_result(&failed)
        .unwrap_err()
        .contains("failed"));
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,pops];")
            .unwrap(),
        "[1,[]]"
    );
    page.eval_in_document(
        child,
        "Object.defineProperty(AbortController.prototype,'signal',signalDescriptor);true",
    )
    .await
    .unwrap();
    let retry = page.begin_document_history(child, -1).unwrap();
    assert_eq!(
        committed(&mut page, &retry).await.generation(),
        child.generation()
    );
    assert_eq!(
        page.read_in_document(child, "return [history.state.step,pops];")
            .unwrap(),
        "[0,[0]]"
    );
    assert_eq!(
        page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn reentrant_local_history_push_cannot_commit_a_removed_traversal_destination() {
    for api in ["history", "navigation", "driver"] {
        let mut page = open().await;
        let root = page.auxiliary_root_id().unwrap();
        let docs = page.documents(root).unwrap();
        let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
        page.eval_in_document(child, "history.replaceState({step:0},'');history.pushState({step:1},'');history.pushState({step:2},'');history.pushState({step:3},'');history.go(-3);true").await.unwrap();
        for _ in 0..3 {
            page.poll_document_work(&docs[0]).await.unwrap();
        }
        assert_eq!(
            page.read_in_document(
                child,
                "return [history.state.step,navigation.currentEntry.index];"
            )
            .unwrap(),
            "[0,0]"
        );
        page.eval_in_document(child, "globalThis.events=[];globalThis.once=true;addEventListener('popstate',event=>events.push(['pop',event.state.step]));navigation.addEventListener('navigateerror',event=>events.push(['error',event.error.name]));navigation.addEventListener('navigate',event=>{if(once&&event.navigationType==='traverse'){once=false;globalThis.signal=event.signal;history.pushState({step:4},'')}});true").await.unwrap();
        let driver = if api == "driver" {
            Some(page.begin_document_history(child, 1).unwrap())
        } else {
            let script = if api == "history" {
                "history.go(3);true"
            } else {
                "globalThis.finished='pending';navigation.traverseTo(navigation.entries()[3].key).finished.then(()=>finished='success',error=>finished=error.name);true"
            };
            page.eval_in_document(child, script).await.unwrap();
            None
        };
        for _ in 0..3 {
            page.poll_document_work(&docs[0]).await.unwrap();
        }
        assert_eq!(page.read_in_document(child, "return [history.length,history.state.step,navigation.currentEntry.index,signal.aborted,events];").unwrap(), "[2,4,1,true,[[\"error\",\"AbortError\"]]]", "{api}");
        if api == "navigation" {
            assert_eq!(
                page.read_in_document(child, "return finished;").unwrap(),
                "\"AbortError\""
            );
        }
        if let Some(driver) = driver {
            assert!(page
                .document_navigation_result(&driver)
                .unwrap_err()
                .contains("canceled"));
        }
        let navigation = page
            .begin_document_navigation(child, "about:blank")
            .unwrap();
        let blank = committed(&mut page, &navigation).await;
        let back = page.begin_document_history(&blank, -1).unwrap();
        let restored = committed(&mut page, &back).await;
        assert_eq!(
            page.read_in_document(
                &restored,
                "return [history.length,history.state.step,navigation.currentEntry.index];"
            )
            .unwrap(),
            "[2,4,1]"
        );
        assert_eq!(
            page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
                .unwrap(),
            "\"root\""
        );
        page.close();
    }
}

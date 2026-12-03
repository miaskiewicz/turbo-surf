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
        assert!(
            Instant::now() < end,
            "native frame navigation did not commit"
        );
        page.poll_document_work(&root).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn frame_navigation_receipts_follow_physical_host_and_reject_foreign_owner() {
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root_id).unwrap();
    let root = documents[0].clone();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page
        .begin_document_navigation(child, "about:blank")
        .unwrap();
    let mut foreign = open().await;
    assert!(foreign.document_navigation_result(&navigation).is_err());
    foreign.close();
    let new = committed(&mut page, &navigation).await;
    assert_ne!(child.generation(), new.generation());
    assert!(page.read_in_document(child, "return true;").is_err());
    assert_eq!(
        page.read_in_document(&new, "return document.URL;").unwrap(),
        "\"about:blank\""
    );
    assert_eq!(
        page.read_in_document(&root, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    let repeat = page.begin_document_navigation(&new, "about:blank").unwrap();
    assert_ne!(
        committed(&mut page, &repeat).await.generation(),
        new.generation()
    );
    page.eval_in_document(&root, "document.querySelector('iframe').remove();true")
        .await
        .unwrap();
    assert!(page
        .document_navigation_result(&repeat)
        .unwrap_err()
        .contains("detached"));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn frame_navigation_rejects_bad_inputs_before_native_mutation() {
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root_id).unwrap();
    assert!(page
        .begin_document_navigation(&docs[0], "about:blank")
        .err()
        .unwrap()
        .contains("child"));
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    for url in [
        "javascript:alert(1)".to_string(),
        "data:text/html,test".into(),
        format!("https://frame.test/{}", "x".repeat(16 * 1024)),
    ] {
        assert!(page.begin_document_navigation(child, &url).is_err());
    }
    assert_eq!(
        page.read_in_document(child, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"child\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn frame_navigation_commits_original_http_response_in_only_the_child() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/child", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let count = socket.read(&mut request).await.unwrap();
        assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /child "));
        let body = "<p>receipt</p><script>window.boots=(window.boots||0)+1</script>";
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    });
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root_id).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page.begin_document_navigation(child, &url).unwrap();
    let new = committed(&mut page, &navigation).await;
    assert_eq!(
        page.eval_in_document(&new, "[document.querySelector('p').textContent,boots]")
            .await
            .unwrap(),
        "[\"receipt\",1]"
    );
    assert_eq!(
        page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    server.await.unwrap();
    page.eval_in_document(&new, "globalThis.keptClosure=()=>42;0")
        .await
        .unwrap();
    let fragment = page.begin_document_navigation(&new, "#section").unwrap();
    let same = committed(&mut page, &fragment).await;
    assert_eq!(same.generation(), new.generation());
    assert_eq!(
        page.eval_in_document(&same, "[keptClosure(),boots,location.hash]")
            .await
            .unwrap(),
        "[42,1,\"#section\"]"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn failed_frame_fetch_never_reports_a_provisional_document_as_loaded() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/unavailable", listener.local_addr().unwrap());
    drop(listener);
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let docs = page.documents(root_id).unwrap();
    let child = docs.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page.begin_document_navigation(child, &url).unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        match page.document_navigation_result(&navigation) {
            Err(error) => {
                assert!(error.contains("failed"), "{error}");
                break;
            }
            Ok(Some(_)) => panic!("failed request published a loaded provisional document"),
            Ok(None) => {}
        }
        assert!(Instant::now() < end, "failed frame request did not settle");
        page.poll_document_work(&docs[0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        page.read_in_document(&docs[0], "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"root\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn frame_navigation_receipts_are_bounded_and_release_native_retention() {
    let mut page = open().await;
    let root_id = page.auxiliary_root_id().unwrap();
    let mut current = page
        .documents(root_id)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    let mut retained = Vec::new();
    for _ in 0..32 {
        let receipt = page
            .begin_document_navigation(&current, "about:blank")
            .unwrap();
        current = committed(&mut page, &receipt).await;
        retained.push(receipt);
    }
    assert!(page
        .begin_document_navigation(&current, "about:blank")
        .err()
        .unwrap()
        .contains("32"));
    assert_eq!(
        page.read_in_document(&current, "return document.URL;")
            .unwrap(),
        "\"about:blank\""
    );
    retained.pop();
    let receipt = page
        .begin_document_navigation(&current, "about:blank")
        .unwrap();
    committed(&mut page, &receipt).await;
    // Receipts hold weak registry leases, so dropping them after the owner is safe.
    page.close();
    drop(receipt);
    drop(retained);
}

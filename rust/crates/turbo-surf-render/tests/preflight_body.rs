use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_render::PageSession;

async fn contract(status: u16, allow: &'static str, success: bool, close: bool) {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/preflight-body-chrome156.json"
    ))
    .unwrap();
    assert_eq!(oracle["browser"]["product"], "Chrome/156.0.8078.80");
    assert_eq!(
        oracle["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/preflight-body-chrome.mjs"
            ))
        )
    );
    assert_eq!(oracle["putBeforeBody"], true);
    assert_eq!(oracle["resultBeforeBody"]["result"], "done");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/resource", listener.local_addr().unwrap());
    let admitted = Arc::new(tokio::sync::Notify::new());
    let close_ready = Arc::new(tokio::sync::Notify::new());
    let ready = close_ready.clone();
    let observed = Arc::new(AtomicBool::new(false));
    let result = observed.clone();
    let connection_held = Arc::new(AtomicBool::new(false));
    let held = connection_held.clone();
    let body_released = Arc::new(AtomicBool::new(false));
    let released = body_released.clone();
    let server = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..if success { 2 } else { 1 } {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let admitted = admitted.clone();
            let observed = observed.clone();
            let released = released.clone();
            let held = held.clone();
            let ready = ready.clone();
            tasks.spawn(async move {
                let mut request = vec![];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let mut bytes = [0; 4096];
                    let count = socket.read(&mut bytes).await.unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&bytes[..count]);
                }
                let options = request.starts_with(b"OPTIONS ");
                if options {
                    socket.write_all(format!("HTTP/1.1 {status} Status\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: {allow}\r\nContent-Length: 4\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                    observed.store(tokio::time::timeout(Duration::from_millis(500), admitted.notified()).await.is_ok(), Ordering::SeqCst);
                    if success {
                        let mut byte = [0];
                        held.store(tokio::time::timeout(Duration::from_millis(100), socket.read(&mut byte)).await.is_err(), Ordering::SeqCst);
                    }
                    if close {
                        ready.notify_one();
                        let mut byte = [0];
                        let count = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut byte)).await.expect("page close must cancel the hidden preflight body").unwrap();
                        assert_eq!(count, 0);
                    }
                    released.store(true, Ordering::SeqCst);
                    let _ = socket.write_all(b"body").await;
                } else {
                    assert!(request.starts_with(b"PUT "), "{request:?}");
                    admitted.notify_one();
                    socket.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone").await.unwrap();
                }
            });
        }
        while let Some(task) = tasks.join_next().await {
            task.unwrap();
        }
    });
    let html = format!("<!doctype html><script>fetch('{target}',{{method:'PUT',body:'abc'}}).then(r=>r.text()).then(value=>globalThis.result=value).catch(error=>globalThis.failure=String(error));</script>");
    let mut page = PageSession::open(&html, "http://127.0.0.1:1/", "", "", 5000)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(
        &page
            .eval_json_expression("({result:globalThis.result,failure:globalThis.failure})")
            .await
            .unwrap(),
    )
    .unwrap();
    if success {
        assert_eq!(value, serde_json::json!({"result":"done"}));
    } else {
        assert!(
            value["failure"]
                .as_str()
                .unwrap()
                .contains("Failed to fetch"),
            "{value}"
        );
        assert!(
            !body_released.load(Ordering::SeqCst),
            "rejection waited for the body"
        );
    }
    if close {
        close_ready.notified().await;
        page.close();
    }
    server.await.unwrap();
    assert_eq!(
        connection_held.load(Ordering::SeqCst),
        success,
        "preflight transport closed before its response body completed"
    );
    assert_eq!(
        result.load(Ordering::SeqCst),
        success,
        "PUT waited for an irrelevant OPTIONS response body"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_headers_admit_put_before_the_response_body_finishes() {
    contract(200, "PUT", true, false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn preflight_rejects_bad_status_without_waiting_for_body() {
    contract(403, "PUT", false, false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn preflight_rejects_missing_method_without_waiting_for_body() {
    contract(200, "PATCH", false, false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn closing_document_cancels_preflight_after_actual_body_was_consumed() {
    contract(200, "PUT", true, true).await;
}

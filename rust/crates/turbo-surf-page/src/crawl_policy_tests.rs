use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn navigator_preserves_real_retry_after_and_sends_the_selected_crawl_agent() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://127.0.0.1:{}/",
        listener.local_addr().unwrap().port()
    );
    let seen = Arc::new(Mutex::new(vec![]));
    let requests = seen.clone();
    let server = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = vec![0; 8192];
            let size = socket.read(&mut bytes).await.unwrap();
            requests
                .lock()
                .unwrap()
                .push(String::from_utf8(bytes[..size].to_vec()).unwrap());
            let (status, header) = if attempt == 0 {
                ("503 Service Unavailable", "Retry-After: 0\r\n")
            } else {
                ("200 OK", "")
            };
            socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{header}Content-Length: 17\r\nConnection: close\r\n\r\n<title>OK</title>").as_bytes()).await.unwrap();
        }
    });
    let nav = TurboNavigator::default().with_user_agent(Some("Crawl625/1.0".into()));
    let first = nav.goto(&url).await.unwrap();
    assert_eq!(first.status, 503);
    assert_eq!(first.retry_after.as_deref(), Some("0"));
    let second = nav.goto(&url).await.unwrap();
    assert_eq!(second.status, 200);
    assert_eq!(second.retry_after, None);
    tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    for request in seen.lock().unwrap().iter() {
        assert!(
            request
                .to_ascii_lowercase()
                .contains("user-agent: crawl625/1.0\r\n"),
            "{request}"
        );
    }
}

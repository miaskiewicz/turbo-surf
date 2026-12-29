//! Real native HTTP effect admission; no guest runtime or test-only scope unlock.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Response {
    url: String,
    task: tokio::task::JoinHandle<String>,
}
impl Drop for Response {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Response {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/app", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(3), async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut part = [0; 2048];
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    let size = socket.read(&mut part).await.unwrap();
                    assert!(size > 0 && bytes.len() + size <= 16384, "bounded native request");
                    bytes.extend_from_slice(&part[..size]);
                }
                let body = "<body><div id=app></div><script>void 0;</script></body>";
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nSet-Cookie: candidate=only; Path=/; SameSite=Lax\r\nClear-Site-Data: \"storage\"\r\nConnection: close\r\n\r\n{body}", body.len());
                socket.write_all(reply.as_bytes()).await.unwrap();
                String::from_utf8(bytes).unwrap()
            }).await.unwrap()
        });
        Self { url, task }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn real_candidate_response_clears_its_storage_copy_but_never_the_original() {
    let mut response = Response::start().await;
    let origin = strategy_profile::origin(&response.url).unwrap();
    let mut source = Session::default();
    source.load(&response.url, APP);
    let imported = json!([{"origin":origin,"localStorage":[{
        "name":[115,101,110,116,105,110,101,108],"value":[107,101,112,116]
    }]}])
    .to_string();
    source
        .browsing_storage
        .import_local_storage_state(&imported)
        .unwrap();
    source
        .jar
        .set_from_response(&response.url, &["original=kept; Path=/".into()], now_ms());
    let original_storage = source.browsing_storage.local_storage_state().unwrap();
    let original_cookies = source.jar.storage_state();
    assert_ne!(original_storage, "[]");
    let mut candidate = profile_apply::Candidate::new(&source, &origin).unwrap();
    assert_eq!(
        candidate.browsing_storage.local_storage_state().unwrap(),
        original_storage
    );
    let status = candidate
        .replay(tokio::time::Instant::now() + Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(status, 200);
    // This must change: a policy that ignored the header is not isolation proof.
    assert_eq!(
        candidate.browsing_storage.local_storage_state().unwrap(),
        "[]"
    );
    assert!(candidate
        .jar
        .cookie_header(&response.url, now_ms())
        .contains("candidate=only"));
    assert!(!profile_commit_eligible(&candidate, status, &origin).unwrap());
    assert_eq!(
        source.browsing_storage.local_storage_state().unwrap(),
        original_storage
    );
    assert_eq!(source.jar.storage_state(), original_cookies);
    drop(candidate);
    assert_eq!(
        source.browsing_storage.local_storage_state().unwrap(),
        original_storage
    );
    assert_eq!(source.jar.storage_state(), original_cookies);
    assert!(source.strategy.profiles.snapshot().is_empty());
    assert!(source.live.is_none());
    assert!((&mut response.task)
        .await
        .unwrap()
        .starts_with("GET /app HTTP/1.1\r\n"));
}

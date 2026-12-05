//! Retained Page favicon requests are owned by the Page, not child frames.
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{
    BrowserStorage, DocumentResponseMetadata, PageSession, PageSessionOptions,
};

#[tokio::test(flavor = "current_thread")]
async fn retained_page_fetches_icon_and_merges_response_cookie() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/page", listener.local_addr().unwrap());
    let mut page = PageSession::open_with_document_response_and_options(
        "<!doctype html><link rel=icon href=/icon.png><button id=change onclick=\"document.querySelector('link').href='/new.png'\">Change</button>",
        &base,
        "",
        "favicon-test/1",
        5000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            fetch_favicons: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut bytes = [0; 8192];
    let n = socket.read(&mut bytes).await.unwrap();
    let headers = String::from_utf8_lossy(&bytes[..n]);
    assert!(headers.starts_with("GET /icon.png "), "{headers}");
    assert!(headers
        .to_ascii_lowercase()
        .contains("sec-fetch-dest: image"));
    assert!(headers
        .to_ascii_lowercase()
        .contains("user-agent: favicon-test/1"));
    let image = include_bytes!("fixtures/favicon.png");
    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nSet-Cookie: icon_result=1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", image.len());
    socket.write_all(response.as_bytes()).await.unwrap();
    socket.write_all(image).await.unwrap();
    drop(socket);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !page.cookies().contains("icon_result") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(page.serialize().contains("/icon.png"));
    page.input(&serde_json::json!([{ "click": "#change" }]))
        .await
        .unwrap();
    let (mut second, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let n = second.read(&mut bytes).await.unwrap();
    assert!(String::from_utf8_lossy(&bytes[..n]).starts_with("GET /new.png "));
    second.write_all(response.as_bytes()).await.unwrap();
    second.write_all(image).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn synthetic_pages_do_not_fetch_icons_by_default() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/page", listener.local_addr().unwrap());
    let page = PageSession::open("<link rel=icon href=/icon.png>", &base, "", "", 5000)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_err()
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn synthetic_page_can_enable_icons_for_later_navigation() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/synthetic", listener.local_addr().unwrap());
    let mut page = PageSession::open(
        "<form action='/next'><button>next</button></form>",
        &base,
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_err()
    );
    page.enable_future_favicon_fetches();
    let server = tokio::spawn(async move {
        for expected in ["/next?", "/new-icon.png"] {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut bytes = [0; 8192];
            let n = socket.read(&mut bytes).await.unwrap();
            let request = String::from_utf8_lossy(&bytes[..n]);
            assert!(
                request.starts_with(&format!("GET {expected} ")),
                "{request}"
            );
            let body = if expected == "/next?" {
                b"<link rel=icon href=/new-icon.png>".as_slice()
            } else {
                include_bytes!("fixtures/favicon.png").as_slice()
            };
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
        }
    });
    page.input(&serde_json::json!([{ "click": "button" }]))
        .await
        .unwrap();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn closing_page_stops_remaining_icon_candidates() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/page", listener.local_addr().unwrap());
    let page = PageSession::open_with_document_response_and_options(
        "<link rel=icon href=/later.png><link rel=icon href=/first.png>",
        &base,
        "",
        "",
        5000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            fetch_favicons: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut bytes = [0; 8192];
    let n = socket.read(&mut bytes).await.unwrap();
    assert!(String::from_utf8_lossy(&bytes[..n]).starts_with("GET /first.png "));
    page.close();
    let _ = socket
        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_icon_scheme_does_not_trigger_a_fetch() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/page", listener.local_addr().unwrap());
    let page = PageSession::open_with_document_response_and_options(
        "<link rel=icon href='javascript:alert(1)'>",
        &base,
        "",
        "",
        5000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            fetch_favicons: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_err()
    );
    page.close();
}

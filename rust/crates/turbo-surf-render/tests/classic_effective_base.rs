//! Actual classic-script fetch must use the native effective base URL.
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_render::PageSession;

struct FixtureServer {
    root: String,
    requests: Arc<Mutex<Vec<String>>>,
    owner: tokio::task::JoinHandle<()>,
}
impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.owner.abort();
    }
}
impl FixtureServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let owner = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 1024];
                    let read =
                        tokio::time::timeout(Duration::from_secs(2), socket.read(&mut chunk))
                            .await
                            .expect("fixture request deadline")
                            .unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    assert!(request.len() <= 16 * 1024, "bounded fixture request");
                    if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                observed.lock().unwrap().push(path.to_owned());
                let source = match path {
                    "/assets/classic.js" => {
                        "globalThis.classicPath='effective-base';globalThis.classicSource=document.currentScript.src;"
                    }
                    "/doc/classic.js" => {
                        "globalThis.classicPath='wrong-document-path';globalThis.classicSource=document.currentScript.src;"
                    }
                    _ => "throw new Error('unexpected fixture path');",
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{source}",source.len());
                if socket.write_all(response.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        Self {
            root,
            requests,
            owner,
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn classic_fetch_uses_native_node_base_uri_for_actual_wire_request() {
    let server = FixtureServer::start().await;
    let document_url = format!("{}/doc/page.html", server.root);
    let expected_base = format!("{}/assets/", server.root);
    let expected_script = format!("{}/assets/classic.js", server.root);
    let html = "<!doctype html><head><base href='/assets/'><script src='classic.js'></script></head><body>Base fixture</body>";
    let mut page = PageSession::open(html, &document_url, "", "", 10_000)
        .await
        .unwrap();
    assert!(
        !page.hydration_diagnostics().budget_exceeded,
        "{:?}",
        page.hydration_diagnostics()
    );
    let actual: serde_json::Value = serde_json::from_str(&page.eval_json_expression("({base:document.baseURI,path:globalThis.classicPath,source:globalThis.classicSource})").await.unwrap()).unwrap();
    assert_eq!(
        actual["base"], expected_base,
        "native base getter must admit the authored base"
    );
    assert_eq!(
        actual["path"], "effective-base",
        "actual classic source executed: {actual}"
    );
    assert_eq!(actual["source"], expected_script);
    let paths = server.requests.lock().unwrap().clone();
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.as_str() == "/assets/classic.js")
            .count(),
        1,
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path == "/doc/classic.js"),
        "document-relative source must never be fetched: {paths:?}"
    );
    page.close();
}

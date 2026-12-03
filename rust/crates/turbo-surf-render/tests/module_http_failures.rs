//! Module downloads preserve HTTP failures, MIME checks, and redirect bases.
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn module_redirects_resolve_relative_imports_and_rejections_never_execute() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let observed = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    assert!(bytes.len() < 65536);
                }
                let request = String::from_utf8(bytes).unwrap();
                let path = request.split_whitespace().nth(1).unwrap().to_string();
                observed.lock().unwrap().push((path.clone(), request));
                let (status, mime, headers, body) = match path.as_str() {
                    "/redirect.mjs" => (302, "text/plain", "Location: /pkg/entry.mjs\r\n", "redirect"),
                    "/pkg/entry.mjs" => (200, "application/javascript", "", "import {value} from './dep.mjs';export {value};export const url=import.meta.url;"),
                    "/pkg/dep.mjs" => (200, "text/javascript; charset=utf-8", "", "export const value=42;"),
                    "/missing.mjs" => (404, "application/javascript", "", "globalThis.badStatusExecuted=true;export const value=99;"),
                    "/wrong-mime.mjs" => (200, "text/plain", "", "globalThis.badMimeExecuted=true;export const value=99;"),
                    _ => (500, "text/plain", "", "unexpected path"),
                };
                socket.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Type: {mime}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    let mut page = PageSession::open(
        r#"<script type=module>
        const rejected=async url=>{try{await import(url);return 'unexpected success'}catch(error){return String(error)}};
        globalThis.moduleResults=await Promise.all([
          import('./redirect.mjs').then(module=>({value:module.value,url:module.url})),
          rejected('./missing.mjs'),rejected('./wrong-mime.mjs')
        ]);
        </script>"#,
        &base, "", "module-download-agent", 5000,
    ).await.unwrap();
    let result = page.eval("globalThis.__RESULT=JSON.stringify({results:moduleResults,statusExecuted:globalThis.badStatusExecuted===true,mimeExecuted:globalThis.badMimeExecuted===true})").await.unwrap();
    let result: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(result["results"][0]["value"], 42, "{result}");
    assert_eq!(
        result["results"][0]["url"],
        format!("{base}pkg/entry.mjs"),
        "{result}"
    );
    assert!(
        result["results"][1].as_str().unwrap().contains("HTTP 404"),
        "{result}"
    );
    assert!(
        result["results"][2]
            .as_str()
            .unwrap()
            .contains("unsupported JavaScript MIME type text/plain"),
        "{result}"
    );
    assert_eq!(result["statusExecuted"], false);
    assert_eq!(result["mimeExecuted"], false);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 5, "{requests:?}");
    assert!(requests.iter().any(|(path, _)| path == "/pkg/dep.mjs"));
    for (_, request) in requests.iter() {
        assert!(
            request
                .lines()
                .any(|line| line.eq_ignore_ascii_case("user-agent: module-download-agent")),
            "{request}"
        );
    }
    server.abort();
}

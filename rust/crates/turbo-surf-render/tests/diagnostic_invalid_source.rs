//! A relative external source at an unusable base is explicit unavailable.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::diagnostic_request::{
    DiagnosticProfileSelection, DiagnosticRequestSnapshot,
};
use turbo_surf_render::{
    probe_document_with_context, BrowserStorage, DocumentProbeContext, PageSessionOptions,
    ProbeContext, RenderIdentity,
};
struct Server {
    root: String,
    paths: Arc<Mutex<Vec<String>>>,
    owner: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.owner.abort();
    }
}
impl Server {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let observed = paths.clone();
        let owner = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count =
                        tokio::time::timeout(Duration::from_secs(2), socket.read(&mut chunk))
                            .await
                            .unwrap()
                            .unwrap();
                    if count == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                    assert!(bytes.len() <= 16 * 1024);
                }
                let path = String::from_utf8_lossy(&bytes)
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                observed.lock().unwrap().push(path);
                let body = "navigator.vendor;";
                let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        Self { root, paths, owner }
    }
}
async fn report(
    server: &Server,
    html: String,
    headers: Vec<(String, String)>,
) -> serde_json::Value {
    probe_document_with_context(DocumentProbeContext {
        context: ProbeContext {
            html,
            url: format!("{}/doc/page", server.root),
            cookies: "[]".into(),
            ua: String::new(),
            program: String::new(),
            client_hints: ClientHints::default(),
            response_headers: headers,
            storage: BrowserStorage::default(),
            response_metadata: Default::default(),
            options: PageSessionOptions {
                identity: Some(Arc::new(RenderIdentity::default())),
                ..Default::default()
            },
            deadline: Instant::now() + Duration::from_secs(5),
            event_log: None,
        },
        requests: DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            0.0,
        )
        .unwrap(),
    })
    .await
    .unwrap()
}
fn read_vendor(value: &serde_json::Value) -> bool {
    value["reads"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .any(|read| read["target"] == "navigator" && read["prop"] == "vendor")
}
#[tokio::test]
async fn malformed_effective_base_relative_classic_and_module_are_explicit_unavailable() {
    for kind in ["", " type='module'"] {
        let mode = if kind.is_empty() { "classic" } else { "module" };
        let server = Server::start().await;
        let value=report(&server,format!("<head><base href='http://['></head><body><script{kind} src='read.js'></script></body>"),Vec::new()).await;
        assert_eq!(value["partial"], true, "{mode}: {value}");
        assert!(
            value["errors"].as_array().unwrap().iter().any(|error| error
                .as_str()
                .is_some_and(|error| error.contains("External script URL is unavailable"))),
            "{mode}: {value}"
        );
        assert!(
            !read_vendor(&value),
            "invalid relative source executed: {value}"
        );
        assert!(
            server.paths.lock().unwrap().is_empty(),
            "diagnostic must not invent a fallback target"
        );
    }
}
#[tokio::test]
async fn absolute_external_source_still_executes_once_with_malformed_effective_base() {
    for kind in ["", " type='module'"] {
        let server = Server::start().await;
        let value=report(&server,format!("<head><base href='http://['></head><body><script{kind} src='{}/read.js'></script></body>",server.root),Vec::new()).await;
        assert!(read_vendor(&value), "{value}");
        assert!(value["errors"].as_array().unwrap().is_empty(), "{value}");
        assert_eq!(&*server.paths.lock().unwrap(), &["/read.js"]);
    }
}
#[tokio::test]
async fn inline_and_valid_csp_blocked_sources_are_not_mislabeled_as_missing_urls() {
    let server = Server::start().await;
    let inline = report(
        &server,
        "<head><base href='http://['></head><body><script>navigator.vendor;</script></body>".into(),
        Vec::new(),
    )
    .await;
    assert!(read_vendor(&inline), "{inline}");
    assert!(inline["errors"].as_array().unwrap().is_empty(), "{inline}");
    let blocked = report(
        &server,
        format!(
            "<body><script src='{}/read.js'></script></body>",
            server.root
        ),
        vec![("Content-Security-Policy".into(), "script-src 'none'".into())],
    )
    .await;
    assert!(!read_vendor(&blocked), "{blocked}");
    assert!(
        !blocked["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|error| error
                .as_str()
                .is_some_and(|error| error.contains("unavailable"))),
        "{blocked}"
    );
    assert!(server.paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn enforcing_base_uri_ignores_bad_base_and_allows_document_relative_source() {
    for policy in ["base-uri 'none'", "base-uri 'self'"] {
        let server = Server::start().await;
        let value = report(
            &server,
            "<head><base href='http://['></head><body><script src='read.js'></script></body>"
                .into(),
            vec![("Content-Security-Policy".into(), policy.into())],
        )
        .await;
        assert!(read_vendor(&value), "{policy}: {value}");
        assert!(
            value["errors"].as_array().unwrap().is_empty(),
            "{policy}: {value}"
        );
        assert_eq!(
            &*server.paths.lock().unwrap(),
            &["/doc/read.js"],
            "{policy}"
        );
    }
}
#[tokio::test]
async fn base_meta_admission_keeps_native_before_base_and_frozen_after_base_timing() {
    let early = Server::start().await;
    let value=report(&early,r#"<head><meta http-equiv='Content-Security-Policy' content="base-uri 'none'"><base href='http://['></head><body><script src='read.js'></script></body>"#.into(),Vec::new()).await;
    assert!(read_vendor(&value), "{value}");
    assert!(value["errors"].as_array().unwrap().is_empty(), "{value}");
    assert_eq!(&*early.paths.lock().unwrap(), &["/doc/read.js"]);
    let late = Server::start().await;
    let value=report(&late,r#"<head><base href='http://['><meta http-equiv='Content-Security-Policy' content="base-uri 'none'"></head><body><script src='read.js'></script></body>"#.into(),Vec::new()).await;
    assert!(!read_vendor(&value), "{value}");
    assert!(
        value["errors"].as_array().unwrap().iter().any(|error| error
            .as_str()
            .is_some_and(|error| error.contains("unavailable"))),
        "{value}"
    );
    assert!(late.paths.lock().unwrap().is_empty());
}
#[tokio::test]
async fn only_first_native_light_dom_base_can_make_relative_source_unavailable() {
    let valid = Server::start().await;
    let value=report(&valid,"<head><base href='/assets/'><base href='http://['></head><body><script src='read.js'></script></body>".into(),Vec::new()).await;
    assert!(read_vendor(&value), "{value}");
    assert!(value["errors"].as_array().unwrap().is_empty(), "{value}");
    assert_eq!(&*valid.paths.lock().unwrap(), &["/assets/read.js"]);
    let invalid = Server::start().await;
    let value=report(&invalid,"<head><base href='http://['><base href='/assets/'></head><body><script src='read.js'></script></body>".into(),Vec::new()).await;
    assert!(!read_vendor(&value), "{value}");
    assert!(
        value["errors"].as_array().unwrap().iter().any(|error| error
            .as_str()
            .is_some_and(|error| error.contains("unavailable"))),
        "{value}"
    );
    assert!(invalid.paths.lock().unwrap().is_empty());
}

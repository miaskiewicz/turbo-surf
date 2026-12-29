//! Focused native policy controls. No substitute CSP evaluator is used.
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::PageSession;

struct LocalServer {
    root: String,
    paths: Arc<Mutex<Vec<String>>>,
    owner: tokio::task::JoinHandle<()>,
}
impl Drop for LocalServer {
    fn drop(&mut self) {
        self.owner.abort();
    }
}
fn route(path: &str) -> (u16, &'static str, &'static str) {
    match path {
        "/allowed.js"=>(200,"application/javascript","globalThis.externalNonce=true;"),
        "/blocked.js"=>(200,"application/javascript","globalThis.externalBlocked=true;"),
        "/assets/path.js"=>(200,"application/javascript","globalThis.actualPath='assets';"),
        "/doc/path.js"=>(200,"application/javascript","globalThis.actualPath='document';"),
        "/ignored/path.js"=>(200,"application/javascript","globalThis.actualPath='ignored';"),
        "/reported.js"=>(200,"application/javascript","globalThis.reportOnlyExternal=true;"),
        "/graph/entry.mjs"=>(200,"application/javascript","import './dep.mjs';globalThis.moduleMeta=import.meta.url;globalThis.moduleCurrentScript=document.currentScript===null;trace.push('entry');"),
        "/graph/dep.mjs"=>(200,"application/javascript","trace.push('dependency');"),
        "/wrong-mime.mjs"=>(200,"text/plain","globalThis.wrongMimeExecuted=true;"),
        _=>(404,"application/javascript","globalThis.missingExecuted=true;"),
    }
}
async fn read_path(socket: &mut tokio::net::TcpStream) -> Option<String> {
    let mut request = Vec::new();
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let mut chunk = [0; 1024];
        let read = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
        if request.len() > 16 * 1024 {
            return None;
        }
    }
    String::from_utf8_lossy(&request)
        .split_whitespace()
        .nth(1)
        .map(str::to_owned)
}
impl LocalServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let observed = paths.clone();
        let owner = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let Some(path) = read_path(&mut socket).await else {
                    continue;
                };
                observed.lock().unwrap().push(path.clone());
                let (status, mime, body) = route(&path);
                let reason = if status == 200 { "OK" } else { "Not Found" };
                let response=format!("HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self { root, paths, owner }
    }
    fn count(&self, path: &str) -> usize {
        self.paths
            .lock()
            .unwrap()
            .iter()
            .filter(|actual| actual.as_str() == path)
            .count()
    }
}
async fn open(server: &LocalServer, html: &str, headers: &[(String, String)]) -> PageSession {
    let page = PageSession::open_with_response_headers(
        html,
        &format!("{}/doc/page.html", server.root),
        "",
        "",
        10_000,
        "",
        ClientHints::default(),
        headers,
    )
    .await
    .unwrap();
    assert!(
        !page.hydration_diagnostics().budget_exceeded,
        "{:?}",
        page.hydration_diagnostics()
    );
    page
}
async fn inspect(page: &mut PageSession, source: &str) -> Value {
    serde_json::from_str(&page.eval_json_expression(source).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn native_nonce_hash_and_external_admission_keep_disallowed_scripts_off_wire() {
    let server = LocalServer::start().await;
    const HASH_BODY: &str = "globalThis.inlineHash=true;";
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(HASH_BODY));
    let headers = vec![(
        "Content-Security-Policy".into(),
        format!("script-src 'nonce-good' 'sha256-{hash}'"),
    )];
    let html=format!("<!doctype html><head><script nonce=good>globalThis.violations=[];document.addEventListener('securitypolicyviolation',e=>violations.push([e.effectiveDirective,e.disposition]));</script><script nonce=good>globalThis.inlineNonce=true;</script><script>{HASH_BODY}</script><script nonce=wrong>globalThis.inlineBlocked=true;</script><script src='/allowed.js' nonce=good></script><script src='/blocked.js'></script></head><body></body>");
    let mut page = open(&server, &html, &headers).await;
    let result=inspect(&mut page,"({nonce:globalThis.inlineNonce===true,hash:globalThis.inlineHash===true,external:globalThis.externalNonce===true,inlineBlocked:globalThis.inlineBlocked===true,externalBlocked:globalThis.externalBlocked===true,violations})").await;
    assert_eq!(result["nonce"], true);
    assert_eq!(result["hash"], true);
    assert_eq!(result["external"], true);
    assert_eq!(result["inlineBlocked"], false);
    assert_eq!(result["externalBlocked"], false);
    assert!(
        result["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row[0] == "script-src-elem" && row[1] == "enforce"),
        "{result}"
    );
    assert_eq!(server.count("/allowed.js"), 1);
    assert_eq!(server.count("/blocked.js"), 0);
    assert!(page.hydration_diagnostics().unsupported_csp.is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_report_only_policy_reports_scripts_without_enforcing_them() {
    let server = LocalServer::start().await;
    let headers = vec![(
        "Content-Security-Policy-Report-Only".into(),
        "script-src 'none'".into(),
    )];
    let html="<!doctype html><head><script>globalThis.violations=[];document.addEventListener('securitypolicyviolation',e=>violations.push([e.effectiveDirective,e.disposition]));</script><script>globalThis.reportOnlyInline=true;</script><script src='/reported.js'></script></head><body></body>";
    let mut page = open(&server, html, &headers).await;
    let result=inspect(&mut page,"({inline:globalThis.reportOnlyInline===true,external:globalThis.reportOnlyExternal===true,violations})").await;
    assert_eq!(result["inline"], true);
    assert_eq!(result["external"], true);
    assert_eq!(server.count("/reported.js"), 1);
    let rows = result["violations"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row[0] == "script-src-elem" && row[1] == "report"),
        "{result}"
    );
    assert!(rows.iter().all(|row| row[1] != "enforce"), "{result}");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_base_uri_enforcement_and_report_only_choose_actual_resource_route() {
    for (name, value, expected_base, expected_path, forbidden) in [
        (
            "Content-Security-Policy",
            "base-uri 'none'; script-src 'self'",
            "/doc/page.html",
            "document",
            "/assets/path.js",
        ),
        (
            "Content-Security-Policy",
            "base-uri 'self'; script-src 'self'",
            "/assets/",
            "assets",
            "/doc/path.js",
        ),
        (
            "Content-Security-Policy-Report-Only",
            "base-uri 'none'",
            "/assets/",
            "assets",
            "/doc/path.js",
        ),
    ] {
        let server = LocalServer::start().await;
        let headers = vec![(name.into(), value.into())];
        let html="<!doctype html><head><base href='/assets/'><base href='/ignored/'><script src='path.js'></script></head><body></body>";
        let mut page = open(&server, html, &headers).await;
        let result = inspect(
            &mut page,
            "({base:document.baseURI,path:globalThis.actualPath})",
        )
        .await;
        assert_eq!(
            result["base"],
            format!("{}{expected_base}", server.root),
            "{name} {value}"
        );
        assert_eq!(result["path"], expected_path, "{name} {value}: {result}");
        assert_eq!(server.count(forbidden), 0);
        assert_eq!(server.count("/ignored/path.js"), 0);
        assert_eq!(
            server.count(if expected_path == "assets" {
                "/assets/path.js"
            } else {
                "/doc/path.js"
            }),
            1
        );
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_module_graph_orders_dependency_once_and_reports_status_and_mime_errors() {
    let server = LocalServer::start().await;
    let html="<!doctype html><head><script>globalThis.trace=['classic'];globalThis.moduleErrors=[];document.addEventListener('DOMContentLoaded',()=>trace.push('dcl'));</script><script type=module src='/graph/entry.mjs' onload=\"trace.push('entry-load')\"></script><script type=module src='/missing.mjs' onerror=\"moduleErrors.push('status')\"></script><script type=module src='/wrong-mime.mjs' onerror=\"moduleErrors.push('mime')\"></script></head><body></body>";
    let mut page = open(&server, html, &[]).await;
    let result=inspect(&mut page,"({trace,moduleErrors,meta:globalThis.moduleMeta,currentScript:globalThis.moduleCurrentScript,missingExecuted:globalThis.missingExecuted===true,wrongMimeExecuted:globalThis.wrongMimeExecuted===true})").await;
    let trace = result["trace"].as_array().unwrap();
    let at = |value: &str| trace.iter().position(|row| row == value).unwrap();
    assert!(at("classic") < at("dependency"));
    assert!(at("dependency") < at("entry"));
    assert!(at("entry") < at("dcl"));
    assert!(trace.iter().any(|row| row == "entry-load"));
    assert_eq!(trace.iter().filter(|row| *row == "dependency").count(), 1);
    assert_eq!(result["meta"], format!("{}/graph/entry.mjs", server.root));
    assert_eq!(result["currentScript"], true);
    assert_eq!(result["missingExecuted"], false);
    assert_eq!(result["wrongMimeExecuted"], false);
    let errors = result["moduleErrors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(errors.contains(&json!("status")));
    assert!(errors.contains(&json!("mime")));
    for path in [
        "/graph/entry.mjs",
        "/graph/dep.mjs",
        "/missing.mjs",
        "/wrong-mime.mjs",
    ] {
        assert_eq!(server.count(path), 1, "{path}");
    }
    page.close();
}

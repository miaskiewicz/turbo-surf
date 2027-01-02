//! Real localhost requests prove policy admission, not merely status labels.
use crate::{call_tool, Session};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Site {
    port: u16,
    hits: Arc<Mutex<Vec<(String, String)>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Site {
    fn allowed(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
    fn foreign(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }
    fn foreign_hits(&self) -> usize {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|(host, _)| host.starts_with("localhost:"))
            .count()
    }
    async fn finish(mut self) {
        self.task.abort();
        assert!((&mut self.task).await.unwrap_err().is_cancelled());
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn site() -> Site {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(Mutex::new(Vec::new()));
    let captured = hits.clone();
    let task = tokio::spawn(async move {
        let mut children = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted=listener.accept()=>{let (mut socket,_)=accepted.unwrap();let hits=captured.clone();children.spawn(async move {
                    let mut request=Vec::new();let mut chunk=[0;4096];
                    while !request.windows(4).any(|bytes|bytes==b"\r\n\r\n") {
                        let n=tokio::time::timeout(Duration::from_secs(5),socket.read(&mut chunk)).await.unwrap().unwrap();if n==0{return;}request.extend_from_slice(&chunk[..n]);assert!(request.len()<65536);
                    }
                    let request=String::from_utf8_lossy(&request);let path=request.lines().next().unwrap().split_whitespace().nth(1).unwrap().to_owned();
                    let host=request.lines().find_map(|line|line.split_once(':').filter(|(name,_)|name.eq_ignore_ascii_case("host")).map(|(_,value)|value.trim().to_owned())).unwrap();
                    hits.lock().unwrap().push((host,path.clone()));
                    let (status,headers,body)=if path.starts_with("/redirect") {("302 Found",format!("Location: http://localhost:{port}/redirect-target\r\n"),"redirect".into())}
                    else if path.starts_with("/worker.js") {("200 OK","Content-Type: text/javascript\r\n".into(),format!("fetch('http://localhost:{port}/worker-ping').then(()=>postMessage('escaped'),()=>postMessage('blocked'));"))}
                    else if matches!(path.as_str(), "/allowed-module.js" | "/forbidden-module.js") {("200 OK","Content-Type: application/javascript\r\nAccess-Control-Allow-Origin: *\r\n".into(),"export const sentinel='real-module-sentinel';".into())}
                    else {("200 OK","Content-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\n".into(),"<p>Allowed native page</p>".into())};
                    let response=format!("HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",body.len());let _=socket.write_all(response.as_bytes()).await;
                });},
                Some(done)=children.join_next(),if !children.is_empty()=>{done.unwrap();}
            }
        }
    });
    Site { port, hits, task }
}
async fn result(session: &mut Session, name: &str, args: Value) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(10), call_tool(session, name, &args))
        .await
        .unwrap_or_else(|_| panic!("{name} exceeded bounded acceptance deadline"))
}
async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    result(session, name, args)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}
async fn denied(session: &mut Session, name: &str, args: Value) {
    let error = result(session, name, args).await.unwrap_err();
    assert!(error.contains("DOMAIN_NOT_ALLOWED"), "{name}: {error}");
}
fn named(mut args: Value) -> Value {
    args["session_name"] = json!("child");
    args
}

#[tokio::test]
async fn actual_mcp_direct_redirect_bulk_and_named_requests_keep_domain_authority() {
    let site = site().await;
    let mut session = Session::new();
    let state = tool(
        &mut session,
        "network_policy",
        json!({"allowedHosts":["127.0.0.1"]}),
    )
    .await;
    assert_eq!(state["domainRestricted"], true);
    tool(
        &mut session,
        "fetch_raw",
        json!({"url":site.allowed("/initial")}),
    )
    .await;
    denied(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/direct")}),
    )
    .await;
    denied(
        &mut session,
        "fetch_raw",
        json!({"url":site.allowed("/redirect")}),
    )
    .await;
    for (name, args) in [
        (
            "crawl",
            json!({"start":[site.allowed("/crawl"),site.foreign("/crawl-denied")],"maxDepth":0,"retryBudget":0}),
        ),
        (
            "batch",
            json!({"urls":[site.allowed("/batch"),site.foreign("/batch-denied")]}),
        ),
    ] {
        let rows = tool(&mut session, name, args).await;
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 2, "{name}: {rows:?}");
        assert!(rows.iter().any(|row| row["status"] == 200));
        assert!(
            rows.iter().any(|row| row["error"]
                .as_str()
                .is_some_and(|error| error.contains("DOMAIN_NOT_ALLOWED"))),
            "{name}: {rows:?}"
        );
    }
    tool(
        &mut session,
        "session_create",
        json!({"name":"child","allowedHosts":["localhost","127.0.0.1"]}),
    )
    .await;
    denied(
        &mut session,
        "fetch_raw",
        named(json!({"url":site.foreign("/child-denied")})),
    )
    .await;
    tool(
        &mut session,
        "fetch_raw",
        named(json!({"url":site.allowed("/child-allowed")})),
    )
    .await;
    session.client_hints.set_offline(true);
    let cloned = session.client_hints.clone();
    cloned.set_offline(false);
    denied(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/clone-reset-denied")}),
    )
    .await;
    let rejected = result(
        &mut session,
        "network_policy",
        json!({"allowedHosts":["localhost"]}),
    )
    .await
    .unwrap_err();
    assert!(rejected.contains("immutable"));
    assert_eq!(site.foreign_hits(), 0);
    assert!(site.hits.lock().unwrap().len() >= 5);
    drop(session);
    site.finish().await;
}

#[tokio::test]
async fn actual_retained_fetch_xhr_beacon_worker_and_frame_cannot_escape_domain_floor() {
    let site = site().await;
    let mut session = Session::new();
    let html = format!(
        "<p>Root stays usable</p><iframe src='{}'></iframe>",
        site.foreign("/frame-denied")
    );
    tool(
        &mut session,
        "create_page",
        json!({"url":site.allowed("/root"),"html":html,"allowedHosts":["127.0.0.1"]}),
    )
    .await;
    let foreign = serde_json::to_string(&site.foreign("/native-denied")).unwrap();
    let source = format!(
        r#"(async()=>{{const target={foreign};const fetchResult=await fetch(target).then(()=>"escaped",()=>"blocked");const xhrResult=await new Promise(resolve=>{{const xhr=new XMLHttpRequest();xhr.onload=()=>resolve("escaped");xhr.onerror=()=>resolve("blocked");xhr.open("GET",target);try{{xhr.send()}}catch(error){{resolve("blocked")}}}});navigator.sendBeacon(target,"beacon");return [fetchResult,xhrResult]}})()"#
    );
    assert_eq!(
        tool(
            &mut session,
            "eval_js",
            json!({"script":source,"timeout_ms":5000})
        )
        .await,
        json!(["blocked", "blocked"])
    );
    let worker=tool(&mut session,"eval_js",json!({"script":"new Promise((resolve,reject)=>{const worker=new Worker('/worker.js');worker.onmessage=event=>{worker.terminate();resolve(event.data)};worker.onerror=event=>{worker.terminate();reject(Error('allowed worker failed'))}})","timeout_ms":5000})).await;
    assert_eq!(worker, "blocked");
    denied(
        &mut session,
        "goto",
        json!({"url":site.foreign("/navigation-denied")}),
    )
    .await;
    assert!(tool(&mut session, "text", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("Root stays usable"));
    assert_eq!(site.foreign_hits(), 0);
    drop(session);
    site.finish().await;
}

#[tokio::test]
async fn actual_tracker_toggle_allow_override_and_sidecar_guard_are_independent() {
    let site = site().await;
    let mut session = Session::new();
    session.mode = "fast".into();
    session.ua = Some("kept-agent".into());
    session.headers.insert("x-kept".into(), "yes".into());
    let before = tool(
        &mut session,
        "network_policy",
        json!({"trackerHosts":["localhost"]}),
    )
    .await;
    assert_eq!(before["blockTrackers"], false);
    assert_eq!(before["domainRestricted"], false);
    tool(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/tracker-off")}),
    )
    .await;
    assert_eq!(site.foreign_hits(), 1);
    let enabled = tool(
        &mut session,
        "network_policy",
        json!({"blockTrackers":true}),
    )
    .await;
    assert_eq!(enabled["domainRestricted"], false);
    let enabled_access = session.client_hints.network_conditions().access();
    assert!(
        !turbo_surf_core::network_policy::scope(enabled_access, async {
            turbo_surf_core::network_policy::configured()
        })
        .await
    );

    let error = result(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/tracker-on-denied")}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("TRACKER_BLOCKED"), "{error}");
    assert_eq!(site.foreign_hits(), 1);
    let blocked = tool(&mut session, "network_policy", json!({})).await["blockedTrackers"]
        .as_u64()
        .unwrap();
    assert!(blocked > 0);
    tool(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/override"),"trackerAllowHosts":["localhost"]}),
    )
    .await;
    assert_eq!(site.foreign_hits(), 2);
    let disabled = tool(
        &mut session,
        "network_policy",
        json!({"blockTrackers":false}),
    )
    .await;
    assert_eq!(disabled["blockedTrackers"], blocked);
    tool(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/disabled-again")}),
    )
    .await;
    assert_eq!(site.foreign_hits(), 3);
    assert_eq!(session.mode, "fast");
    assert_eq!(session.ua.as_deref(), Some("kept-agent"));
    assert_eq!(session.headers["x-kept"], "yes");
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let directory = std::env::temp_dir().join(format!(
        "surf-egress-nospawn-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).unwrap();
    let setup = directory.join("setup.sh");
    std::fs::write(
        &setup,
        "#!/bin/sh\nprintf started > \"$0.started\"\nexit 37\n",
    )
    .unwrap();
    let mut restricted = Session::new();
    tool(
        &mut restricted,
        "network_policy",
        json!({"allowedHosts":["127.0.0.1"]}),
    )
    .await;
    let error = result(
        &mut restricted,
        "web_search_setup_browser",
        json!({"dir":directory.to_str().unwrap()}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("disabled"), "{error}");
    assert!(!directory.join("setup.sh.started").exists());
    let access = session.client_hints.network_conditions().access();
    assert!(
        !turbo_surf_core::network_policy::scope(access, async {
            turbo_surf_core::network_policy::configured()
        })
        .await
    );
    std::fs::remove_dir_all(&directory).unwrap();
    drop(restricted);
    drop(session);
    site.finish().await;
}

fn transport_probe(url: &str) -> String {
    format!(
        r#"(async()=>{{const transport=new WebTransport({url});return await Promise.allSettled([transport.ready,transport.closed]).then(rows=>rows.map(row=>({{status:row.status,name:row.reason?.name,source:row.reason?.source,message:row.reason?.message}})))}})()"#,
        url = json!(url)
    )
}
#[tokio::test]
async fn native_websocket_and_quic_fail_before_forbidden_connections() {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut session = Session::new();
    tool(&mut session,"create_page",json!({"url":"http://localhost/root","html":"<p>Transport policy</p>","allowedHosts":["localhost"]})).await;
    let ws = format!("ws://127.0.0.1:{}/denied", tcp.local_addr().unwrap().port());
    let script = format!(
        r#"new Promise(resolve=>{{try{{const socket=new WebSocket({url});socket.onopen=()=>{{socket.close();resolve({{opened:true}})}};socket.onerror=event=>resolve({{opened:false,state:socket.readyState,error:event.message||''}})}}catch(error){{resolve({{opened:false,state:3,error:error.message}})}}}})"#,
        url = json!(ws)
    );
    let outcome = tool(
        &mut session,
        "eval_js",
        json!({"script":script,"timeout_ms":5000}),
    )
    .await;
    assert_eq!(outcome["opened"], false, "{outcome}");
    assert_ne!(outcome["state"], 1, "{outcome}");
    let stream = format!(
        r#"(async()=>{{try{{const stream=new WebSocketStream({url});await stream.opened;return {{opened:true}}}}catch(error){{return {{opened:false,error:error.message}}}}}})()"#,
        url = json!(ws)
    );
    let stream = tool(
        &mut session,
        "eval_js",
        json!({"script":stream,"timeout_ms":5000}),
    )
    .await;
    assert_eq!(stream["opened"], false, "{stream}");
    assert_eq!(
        stream["error"], "WebSocket opening handshake failed",
        "{stream}"
    );
    // This is an accept oracle after both failure surfaces settled, not a sleep.
    assert!(
        tokio::time::timeout(Duration::from_millis(20), tcp.accept())
            .await
            .is_err()
    );
    let target = format!(
        "https://127.0.0.1:{}/denied",
        udp.local_addr().unwrap().port()
    );
    let denied = tool(
        &mut session,
        "eval_js",
        json!({"script":transport_probe(&target),"timeout_ms":5000}),
    )
    .await;
    let rows = denied.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row["status"] == "rejected" && row["name"] == "WebTransportError"),
        "{rows:?}"
    );
    let mut datagram = [0; 2048];
    assert_eq!(
        udp.try_recv_from(&mut datagram).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    // Tracker-only blocking exercises native admission while domain restriction is off.
    let mut tracker = Session::new();
    tool(&mut tracker,"create_page",json!({"url":"http://localhost/tracker","html":"<p>Tracker transport</p>","blockTrackers":true,"trackerHosts":["127.0.0.1"]})).await;
    let denied = tool(
        &mut tracker,
        "eval_js",
        json!({"script":transport_probe(&target),"timeout_ms":5000}),
    )
    .await;
    assert!(
        denied
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["status"] == "rejected"),
        "{denied}"
    );
    let state = tool(&mut tracker, "network_policy", json!({})).await;
    assert_eq!(state["domainRestricted"], false);
    assert!(state["blockedTrackers"].as_u64().unwrap() > 0);
    assert_eq!(
        udp.try_recv_from(&mut datagram).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(tracker);
    drop(session);
}

#[tokio::test]
async fn native_popup_retains_its_openers_domain_floor_after_adoption() {
    let site = site().await;
    let mut session = Session::new();
    let root=tool(&mut session,"create_page",json!({"url":site.allowed("/root"),"html":"<p>Root policy</p>","allowedHosts":["127.0.0.1"]})).await;
    tool(
        &mut session,
        "eval_js",
        json!({"script":"window.open('about:blank','policy-popup');true"}),
    )
    .await;
    let popup = tool(
        &mut session,
        "wait_for_popup",
        json!({"opener":root["target"],"url":"about:blank","timeout_ms":5000}),
    )
    .await;
    let adopted = tool(
        &mut session,
        "adopt_target",
        json!({"id":popup["target"],"label":"policy-popup"}),
    )
    .await;
    assert_ne!(adopted["target"], root["target"]);
    tool(
        &mut session,
        "goto",
        json!({"target":"policy-popup","url":site.allowed("/popup-allowed")}),
    )
    .await;
    denied(
        &mut session,
        "goto",
        json!({"target":"policy-popup","url":site.foreign("/popup-denied")}),
    )
    .await;
    let state = tool(
        &mut session,
        "network_policy",
        json!({"target":"policy-popup"}),
    )
    .await;
    assert_eq!(state["domainRestricted"], true);
    tool(&mut session, "close_target", json!({"id":"policy-popup"})).await;
    denied(
        &mut session,
        "fetch_raw",
        json!({"url":site.foreign("/after-popup-denied")}),
    )
    .await;
    assert_eq!(site.foreign_hits(), 0);
    drop(session);
    site.finish().await;
}

#[tokio::test]
async fn retained_dynamic_import_obeys_domain_authority_and_keeps_page_usable() {
    let site = site().await;
    let mut session = Session::new();
    tool(
        &mut session,
        "create_page",
        json!({
            "url":site.allowed("/module-root"),
            "html":"<p>Module page stays usable</p>",
            "allowedHosts":["127.0.0.1"]
        }),
    )
    .await;
    let allowed = tool(
        &mut session,
        "eval_js",
        json!({
            "script":"import('/allowed-module.js').then(module=>module.sentinel)",
            "timeout_ms":5000
        }),
    )
    .await;
    assert_eq!(allowed, "real-module-sentinel");
    let forbidden = serde_json::to_string(&site.foreign("/forbidden-module.js")).unwrap();
    let source = format!(
        "import({forbidden}).then(()=>({{loaded:true}}),error=>({{loaded:false,error:String(error)}}))"
    );
    let blocked = tool(
        &mut session,
        "eval_js",
        json!({"script":source,"timeout_ms":5000}),
    )
    .await;
    assert_eq!(blocked["loaded"], false, "{blocked}");
    assert!(
        blocked["error"]
            .as_str()
            .unwrap()
            .contains("DOMAIN_NOT_ALLOWED"),
        "{blocked}"
    );
    assert_eq!(site.foreign_hits(), 0);
    assert_eq!(
        site.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, path)| path == "/allowed-module.js")
            .count(),
        1
    );
    assert!(tool(&mut session, "text", json!({}))
        .await
        .as_str()
        .unwrap()
        .contains("Module page stays usable"));
    assert_eq!(
        tool(&mut session, "eval_js", json!({"script":"6 * 7"})).await,
        42
    );
    drop(session);
    site.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn static_eval_keeps_session_authority_before_synchronous_xhr() {
    let site = site().await;
    let mut session = Session::new();
    tool(
        &mut session,
        "network_policy",
        json!({"allowedHosts":["127.0.0.1"]}),
    )
    .await;
    tool(&mut session, "set_mode", json!({"mode":"no-js"})).await;
    tool(
        &mut session,
        "goto",
        json!({"url":site.allowed("/static-page")}),
    )
    .await;
    let script = |url: String| {
        format!(
        "(()=>{{try{{const x=new XMLHttpRequest();x.open('GET',{},false);x.send();return JSON.stringify({{status:x.status,body:x.responseText}});}}catch(e){{return JSON.stringify({{name:e.name,message:e.message}});}}}})()",
        json!(url)
    )
    };
    let allowed = tool(
        &mut session,
        "eval_js",
        json!({"script":script(site.allowed("/static-allowed"))}),
    )
    .await;
    let allowed: Value = serde_json::from_str(allowed.as_str().unwrap()).unwrap();
    assert_eq!(allowed["status"], 200, "{allowed}");
    assert!(site
        .hits
        .lock()
        .unwrap()
        .iter()
        .any(|(_, path)| path == "/static-allowed"));
    let denied = tool(
        &mut session,
        "eval_js",
        json!({"script":script(site.foreign("/static-denied"))}),
    )
    .await;
    let denied: Value = serde_json::from_str(denied.as_str().unwrap()).unwrap();
    assert_eq!(denied["name"], "NetworkError", "{denied}");
    assert_eq!(site.foreign_hits(), 0);
    site.finish().await;
}

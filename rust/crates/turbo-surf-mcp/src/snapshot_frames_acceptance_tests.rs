//! Actual retained-owner fixtures for composite frame snapshots.
use crate::Session;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::{JoinHandle, JoinSet};

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}
fn escaped(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;")
}
fn nested(depth: usize) -> String {
    let mut html =
        "<button onclick='window.clicked=(window.clicked||0)+1'>Deep</button>".to_string();
    for _ in 0..depth {
        html = format!("<iframe srcdoc=\"{}\"></iframe>", escaped(&html));
    }
    html
}
fn nodes(roots: &Value) -> Vec<&Value> {
    let mut output = Vec::new();
    let mut stack: Vec<_> = roots.as_array().unwrap().iter().rev().collect();
    while let Some(node) = stack.pop() {
        output.push(node);
        if let Some(children) = node["children"].as_array() {
            stack.extend(children.iter().rev());
        }
    }
    output
}
struct Origin {
    port: u16,
    task: Option<JoinHandle<()>>,
    hits: Arc<AtomicUsize>,
}
impl Drop for Origin {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
impl Origin {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let recorded = hits.clone();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted=listener.accept()=>{
                        let (socket,_)=accepted.unwrap();let hits=recorded.clone();
                        connections.spawn(async move { serve(socket,hits).await; });
                    }
                    Some(result)=connections.join_next(),if !connections.is_empty()=>{result.unwrap();}
                }
            }
        });
        Self {
            port,
            task: Some(task),
            hits,
        }
    }
    async fn finish(mut self) {
        let task = self.task.take().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
}
async fn serve(mut socket: tokio::net::TcpStream, hits: Arc<AtomicUsize>) {
    let mut head = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !head.windows(4).any(|part| part == b"\r\n\r\n") {
            let mut part = [0; 1024];
            let count = socket.read(&mut part).await.unwrap();
            assert!(count > 0 && head.len() + count <= 16384);
            head.extend_from_slice(&part[..count]);
        }
    })
    .await
    .unwrap();
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("GET /cross "), "{head}");
    hits.fetch_add(1, Ordering::SeqCst);
    let body="<button onclick='window.clicks++'>Cross Save</button><input aria-label='Cross field'><script>window.clicks=0</script>";
    let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    socket.write_all(response.as_bytes()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn localhost_cross_origin_nested_content_is_joined_at_selected_embedding_and_refs_work() {
    let origin = Origin::start().await;
    let child = format!(
        "<button>Local child</button><iframe id=cross src='http://localhost:{}/cross'></iframe>",
        origin.port
    );
    let html=format!("<button onclick='window.rootClicks++'>Root Save</button><input aria-label='Root field'><iframe id=outer srcdoc=\"{}\"></iframe><iframe srcdoc='<button>Outside selector</button>'></iframe><script>window.rootClicks=0</script>",escaped(&child));
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":format!("http://127.0.0.1:{}/",origin.port),"html":html}),
    )
    .await;
    call(
        &mut session,
        "frame_select",
        json!({"selector":"#outer","timeout_ms":3000}),
    )
    .await;
    call(
        &mut session,
        "frame_select",
        json!({"selector":"#cross","timeout_ms":3000}),
    )
    .await;
    call(&mut session, "frame_main", json!({})).await;
    let captured = call(
        &mut session,
        "snapshot",
        json!({"view":"interactive","selector":"#outer","compact":true,"max_bytes":65536}),
    )
    .await;
    assert_eq!(origin.hits.load(Ordering::SeqCst), 1);
    let controls = captured["controls"].as_array().unwrap();
    assert_eq!(controls.len(), 3);
    assert!(controls
        .iter()
        .all(|row| row["name"] != "Outside selector" && row["name"] != "Root Save"));
    let cross = controls
        .iter()
        .find(|row| row["name"] == "Cross Save")
        .unwrap();
    let field = controls
        .iter()
        .find(|row| row["name"] == "Cross field")
        .unwrap();
    assert_eq!(cross["scope"], field["scope"]);
    call(&mut session, "click", json!({"ref":cross["ref"]})).await;
    call(
        &mut session,
        "fill",
        json!({"ref":field["ref"],"value":"cross-value"}),
    )
    .await;
    assert_eq!(call(&mut session,"evaluate",json!({"frame":cross["scope"]["frame"],"script":"[window.clicks,document.querySelector('input').value]"})).await,json!([1,"cross-value"]));
    let tree = nodes(&captured["tree"]);
    assert_eq!(tree[0]["tag"], "IFRAME");
    assert!(tree.iter().any(|node| node["text"] == "Cross Save"));
    let all = call(
        &mut session,
        "snapshot",
        json!({"view":"interactive","max_bytes":65536}),
    )
    .await;
    let root = all["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Root Save")
        .unwrap();
    assert!(root.get("scope").is_none());
    call(&mut session, "click", json!({"ref":root["ref"]})).await;
    let field = all["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Root field")
        .unwrap();
    call(
        &mut session,
        "fill",
        json!({"ref":field["ref"],"value":"root-value"}),
    )
    .await;
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"[window.rootClicks,document.querySelector('input').value]"})
        )
        .await,
        json!([1, "root-value"])
    );
    call(&mut session, "close_session", json!({})).await;
    origin.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_four_level_cap_empty_frames_and_composite_output_budget_are_honest() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://depth.test/","html":format!("{}<iframe id=empty srcdoc=''></iframe>",nested(4))})).await;
    let result = call(
        &mut session,
        "snapshot",
        json!({"inline_frames":true,"compact":true,"max_bytes":65536}),
    )
    .await;
    let controls = result["controls"].as_array().unwrap();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0]["name"], "Deep");
    assert!(controls[0]["scope"]["frame"].is_string());
    call(&mut session, "click", json!({"ref":controls[0]["ref"]})).await;
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":controls[0]["scope"]["frame"],"script":"window.clicked"})
        )
        .await,
        1
    );
    let limited = call(
        &mut session,
        "snapshot",
        json!({"inline_frames":true,"frame_depth":3,"compact":true}),
    )
    .await;
    assert!(limited["controls"].as_array().unwrap().is_empty());
    assert_eq!(limited["source_truncated"], true);
    let empty = call(
        &mut session,
        "snapshot",
        json!({"inline_frames":true,"selector":"#empty"}),
    )
    .await;
    let tree = nodes(&empty["tree"]);
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0]["tag"], "IFRAME");
    assert!(empty["controls"].as_array().unwrap().is_empty());
    call(&mut session, "evaluate", json!({"script":"document.body.appendChild(document.createTextNode('budget text '.repeat(256)));true"})).await;
    let bounded = call(
        &mut session,
        "snapshot",
        json!({"inline_frames":true,"max_bytes":1024}),
    )
    .await;
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= 1024);
    assert_eq!(bounded["truncated"], true);
    call(&mut session, "close_session", json!({})).await;
    call(
        &mut session,
        "create_page",
        json!({"url":"https://depth.test/","html":nested(5)}),
    )
    .await;
    let result = call(
        &mut session,
        "snapshot",
        json!({"inline_frames":true,"compact":true}),
    )
    .await;
    assert!(result["controls"].as_array().unwrap().is_empty());
    assert_eq!(result["source_truncated"], true);
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_composite_refs_reject_frame_navigation_and_named_session_lookalikes() {
    let mut session = Session::new();
    let html="<iframe id=child srcdoc=\"<button onclick='window.clicked=(window.clicked||0)+1'>Same</button>\"></iframe>";
    call(
        &mut session,
        "create_page",
        json!({"url":"https://stale.test/","html":html}),
    )
    .await;
    let before = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = before["controls"][0]["ref"].clone();
    call(&mut session, "session_create", json!({"name":"other"})).await;
    call(
        &mut session,
        "create_page",
        json!({"session_name":"other","url":"https://stale.test/","html":html}),
    )
    .await;
    let error = crate::call_tool(
        &mut session,
        "click",
        &json!({"session_name":"other","ref":reference}),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("unknown or expired snapshot reference"),
        "{error}"
    );
    call(&mut session,"evaluate",json!({"script":"document.querySelector('#child').srcdoc=\"<button onclick='window.clicked=100'>Same</button>\";true"})).await;
    let after = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    assert_ne!(
        before["controls"][0]["scope"],
        after["controls"][0]["scope"]
    );
    let error = crate::call_tool(&mut session, "click", &json!({"ref":reference}))
        .await
        .unwrap_err();
    assert!(error.contains("stale snapshot reference"), "{error}");
    call(
        &mut session,
        "click",
        json!({"ref":after["controls"][0]["ref"]}),
    )
    .await;
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":after["controls"][0]["scope"]["frame"],"script":"window.clicked"})
        )
        .await,
        100
    );
    call(
        &mut session,
        "close_session",
        json!({"session_name":"other"}),
    )
    .await;
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_intrinsics_keep_frame_join_and_refs_safe_after_public_prototype_poisoning() {
    let mut session = Session::new();
    let html="<iframe srcdoc=\"<button onclick='window.clicked=1'>Child</button>\"></iframe><script>Object.keys=()=>{throw Error('poison keys')};Math.min=()=>{throw Error('poison min')};String.prototype.toWellFormed=()=>{throw Error('poison string')};Reflect.apply=()=>{throw Error('poison apply')};</script>";
    call(
        &mut session,
        "create_page",
        json!({"url":"https://poison.test/","html":html}),
    )
    .await;
    let result = call(
        &mut session,
        "snapshot",
        json!({"view":"interactive","compact":true}),
    )
    .await;
    assert_eq!(result["controls"].as_array().unwrap().len(), 1);
    let control = &result["controls"][0];
    assert_eq!(control["name"], "Child");
    call(&mut session, "click", json!({"ref":control["ref"]})).await;
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":control["scope"]["frame"],"script":"window.clicked"})
        )
        .await,
        1
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_document_baselines_never_claim_uncaptured_frame_controls_were_removed() {
    let mut session = Session::new();
    call(&mut session, "create_page", json!({"html":"<button>Root</button><iframe srcdoc=\"<input aria-label='Email'><button>Child</button>\"></iframe>"})).await;
    let before = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    assert_eq!(before["controls"].as_array().unwrap().len(), 3);
    let child_frame = before["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|control| control["name"] == "Child")
        .unwrap()["scope"]["frame"]
        .clone();
    for args in [
        json!({"view":"interactive","inline_frames":false}),
        json!({"view":"interactive","inline_frames":false,"compact":true}),
    ] {
        let narrowed = call(&mut session, "snapshot", args).await;
        let diff = call(
            &mut session,
            "snapshot_diff",
            json!({"baseline":before["id"],"current":narrowed["id"]}),
        )
        .await;
        assert_eq!(diff["removed"], json!([]));
        assert_eq!(diff["complete"], false);
    }
    call(
        &mut session,
        "evaluate",
        json!({"frame":child_frame,"script":"document.querySelector('button').remove();true"}),
    )
    .await;
    let after = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let diff = call(
        &mut session,
        "snapshot_diff",
        json!({"baseline":before["id"],"current":after["id"]}),
    )
    .await;
    assert_eq!(diff["complete"], true);
    assert_eq!(diff["removed"].as_array().unwrap().len(), 1);
    assert_eq!(diff["removed"][0]["name"], "Child");
    call(&mut session, "close_session", json!({})).await;
}

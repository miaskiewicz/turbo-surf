//! The real stdio main must initialize JS through the automatic crawl service.
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

struct Fixture {
    base: String,
    paths: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fixture() -> Fixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let observed = paths.clone();
    let task = tokio::spawn(async move {
        let mut children = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            children.spawn(async move {
                let mut request = Vec::new();
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let mut chunk = [0; 2048];
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 { return; }
                    assert!(request.len() + read <= 32768);
                    request.extend_from_slice(&chunk[..read]);
                }
                let request = String::from_utf8(request).unwrap();
                let path = request.split_whitespace().nth(1).unwrap().to_string();
                observed.lock().unwrap().push(path.clone());
                let html = match path.as_str() {
                    "/spa" => "<div id=app></div><script>document.getElementById('app').innerHTML='<main>Real native script content for the crawl frontier.</main><a href=\"/first\">First</a><a href=\"/second\">Second</a>';</script>",
                    "/first" => "<title>First</title><main>First page has meaningful static content.</main>",
                    "/second" => "<title>Second</title><main>Second page has meaningful static content.</main>",
                    _ => "<title>Other</title>",
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    Fixture { base, paths, task }
}

async fn rpc(
    input: &mut tokio::process::ChildStdin,
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    request: Value,
    stderr: &Arc<Mutex<Vec<u8>>>,
) -> Value {
    let mut line = serde_json::to_vec(&request).unwrap();
    line.push(b'\n');
    input.write_all(&line).await.unwrap();
    input.flush().await.unwrap();
    let line = tokio::time::timeout(Duration::from_secs(30), output.next_line())
        .await
        .expect("stdio request deadline")
        .unwrap()
        .expect("main closed stdout");
    let response: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
        panic!(
            "main wrote non-JSON stdout: {line:?}; {error}; stderr: {}",
            String::from_utf8_lossy(&stderr.lock().unwrap())
        )
    });
    assert_eq!(response["id"], request["id"]);
    assert!(response.get("error").is_none(), "{response}");
    assert_ne!(response["result"]["isError"], true, "{response}");
    response["result"].clone()
}

#[tokio::test(flavor = "current_thread")]
async fn fresh_stdio_auto_crawl_runs_native_spa_and_keeps_jsonrpc_alive() {
    let fixture = fixture().await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_turbo-surf-mcp"))
        .kill_on_drop(true)
        .env_remove("RUST_MIN_STACK")
        .env("RUST_BACKTRACE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut error = child.stderr.take().unwrap();
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let captured = stderr.clone();
    let errors = tokio::spawn(async move {
        let mut chunk = [0; 4096];
        while let Ok(count) = error.read(&mut chunk).await {
            if count == 0 {
                break;
            }
            let mut bytes = captured.lock().unwrap();
            let remaining = (64usize * 1024).saturating_sub(bytes.len());
            bytes.extend_from_slice(&chunk[..count.min(remaining)]);
        }
    });
    rpc(
        &mut input,
        &mut output,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        &stderr,
    )
    .await;
    // No render, evaluate or recon call may warm up V8 before this crawl.
    rpc(
        &mut input,
        &mut output,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
        "name":"set_mode","arguments":{"mode":"auto","probe":true,"allowBrowser":false}}}),
        &stderr,
    )
    .await;
    let result=rpc(&mut input,&mut output,json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
        "name":"crawl","arguments":{"url":format!("{}/spa",fixture.base),"maxPages":3,"maxDepth":1,"concurrency":3}}}),&stderr).await;
    let rows: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    for path in ["/spa", "/first", "/second"] {
        let expected = format!("{}{path}", fixture.base);
        let row = rows
            .iter()
            .find(|row| row["url"] == expected)
            .unwrap_or_else(|| panic!("missing {path}: {rows:?}"));
        assert_eq!(row["status"], 200, "{row}");
        assert!(fixture
            .paths
            .lock()
            .unwrap()
            .iter()
            .any(|value| value == path));
    }
    rpc(
        &mut input,
        &mut output,
        json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
        &stderr,
    )
    .await;
    drop(input);
    let status = tokio::time::timeout(Duration::from_secs(30), child.wait())
        .await
        .expect("stdio EOF deadline")
        .unwrap();
    assert!(
        status.success(),
        "{}",
        String::from_utf8_lossy(&stderr.lock().unwrap())
    );
    errors.await.unwrap();
}

struct BusyMain {
    child: tokio::process::Child,
    input: Option<tokio::process::ChildStdin>,
    output: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    errors: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for BusyMain {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if let Some(errors) = self.errors.take() {
            errors.abort();
        }
    }
}
impl BusyMain {
    fn start() -> Self {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_turbo-surf-mcp"))
            .kill_on_drop(true)
            .env_remove("RUST_MIN_STACK")
            .env("RUST_BACKTRACE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut error = child.stderr.take().unwrap();
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&stderr);
        let errors = tokio::spawn(async move {
            let mut part = [0; 4096];
            while let Ok(count) = error.read(&mut part).await {
                if count == 0 {
                    break;
                }
                let mut bytes = captured.lock().unwrap();
                let room = (64usize * 1024).saturating_sub(bytes.len());
                bytes.extend_from_slice(&part[..count.min(room)]);
            }
        });
        Self {
            child,
            input,
            output,
            stderr,
            errors: Some(errors),
        }
    }
    async fn send(&mut self, request: Value) {
        let mut bytes = serde_json::to_vec(&request).unwrap();
        bytes.push(b'\n');
        let input = self.input.as_mut().unwrap();
        input.write_all(&bytes).await.unwrap();
        input.flush().await.unwrap();
    }
    async fn response(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.output.next_line())
            .await
            .expect("busy stdio reply deadline")
            .unwrap()
            .unwrap_or_else(|| {
                panic!(
                    "main closed stdout: {}",
                    String::from_utf8_lossy(&self.stderr.lock().unwrap())
                )
            });
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["jsonrpc"], "2.0");
        assert!(response.get("error").is_none(), "{response}");
        response
    }
    async fn finish(&mut self) {
        drop(self.input.take());
        let status = tokio::time::timeout(Duration::from_secs(30), self.child.wait())
            .await
            .expect("busy stdio EOF deadline")
            .unwrap();
        self.errors.take().unwrap().await.unwrap();
        assert!(
            status.success(),
            "{}",
            String::from_utf8_lossy(&self.stderr.lock().unwrap())
        );
    }
}

async fn gated_fixture() -> (
    Fixture,
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&paths);
    let (started, requested) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut part = [0; 2048];
            let count = socket.read(&mut part).await.unwrap();
            assert!(count > 0 && request.len() + count <= 32768);
            request.extend_from_slice(&part[..count]);
        }
        let request = String::from_utf8(request).unwrap();
        observed
            .lock()
            .unwrap()
            .push(request.split_whitespace().nth(1).unwrap().to_string());
        started.send(()).unwrap();
        released.await.unwrap();
        let body =
            "<title>Released</title><main>The HTTP gate now permits real native navigation.</main>";
        let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    (Fixture { base, paths, task }, requested, release)
}

#[tokio::test(flavor = "current_thread")]
async fn real_stdio_task_controls_reply_while_http_waits_and_ping_stays_queued() {
    let (fixture, requested, release) = gated_fixture().await;
    let mut main = BusyMain::start();
    main.send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})).await;
    let initialized = main.response().await;
    assert_eq!(initialized["id"], 1);
    assert_eq!(initialized["result"]["protocolVersion"], "2025-11-25");
    assert!(initialized["result"]["capabilities"]["tasks"].is_object());
    main.send(json!({"id":2,"method":"tools/call","params":{"name":"goto","arguments":{"url":format!("{}/gated",fixture.base)}}})).await;
    tokio::time::timeout(Duration::from_secs(10), requested)
        .await
        .expect("main must begin actual HTTP")
        .unwrap();
    main.send(json!({"id":3,"method":"tasks/list"})).await;
    let during = main.response().await;
    assert_eq!(
        during["id"], 3,
        "task controls must reply before the held HTTP operation"
    );
    assert_eq!(during["result"]["tasks"], json!([]));
    main.send(json!({"id":4,"method":"ping"})).await;
    // This second control proves the reader passed the queued ping while HTTP stayed held.
    main.send(json!({"id":5,"method":"tasks/list"})).await;
    let barrier = main.response().await;
    assert_eq!(
        barrier["id"], 5,
        "ordinary ping must stay queued behind the active call"
    );
    assert_eq!(barrier["result"]["tasks"], json!([]));
    assert_eq!(*fixture.paths.lock().unwrap(), vec!["/gated".to_string()]);
    release.send(()).unwrap();
    let navigation = main.response().await;
    assert_eq!(navigation["id"], 2);
    assert_ne!(navigation["result"]["isError"], true);
    let payload: Value =
        serde_json::from_str(navigation["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let page = payload.get("data").unwrap_or(&payload);
    assert_eq!(page["status"], 200);
    assert_eq!(page["title"], "Released");
    let ping = main.response().await;
    assert_eq!(ping["id"], 4);
    assert_eq!(ping["result"], json!({}));
    main.finish().await;
}

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use turbo_surf_render::PageSession;

#[derive(Default)]
struct State {
    module_requested: bool,
    module_requests: usize,
    style_released: bool,
    module_before_style: bool,
    executed_before_style: bool,
}

fn serve(mut stream: std::net::TcpStream, state: Arc<(Mutex<State>, Condvar)>) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let mut bytes = [0; 4096];
        let count = stream.read(&mut bytes).unwrap();
        assert!(count > 0);
        request.extend_from_slice(&bytes[..count]);
    }
    let request = String::from_utf8(request).unwrap();
    let path = request.split_whitespace().nth(1).unwrap();
    let (mime, body) = match path {
        "/style" => {
            let (lock, changed) = &*state;
            let current = lock.lock().unwrap();
            let (mut current, _) = changed
                .wait_timeout_while(current, Duration::from_secs(1), |state| {
                    !state.module_requested
                })
                .unwrap();
            current.module_before_style = current.module_requested;
            // Give the downloaded script time to expose premature execution.
            drop(current);
            std::thread::sleep(Duration::from_millis(100));
            lock.lock().unwrap().style_released = true;
            ("text/css", "#q { color: rgb(12, 34, 56) }")
        }
        "/script" => {
            ("text/javascript", "globalThis.results=[getComputedStyle(document.getElementById('q')).color];fetch('/ran');")
        }
        "/module" => {
            let (lock, changed) = &*state;
            { let mut state = lock.lock().unwrap(); state.module_requested = true; state.module_requests += 1; }
            changed.notify_all();
            ("text/javascript", "results.push('module');fetch('/module-ran');")
        }
        "/ran" => ("text/plain", "ok"),
        "/module-ran" => {
            let mut current = state.0.lock().unwrap();
            current.executed_before_style = !current.style_released;
            ("text/plain", "ok")
        }
        _ => panic!("unexpected request {path}"),
    };
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn module_prefetch_overlaps_classic_style_gate_without_eager_evaluation() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/module-prefetch-chrome156.json"
    ))
    .unwrap();
    assert_eq!(oracle["browser"]["product"], "Chrome/156.0.8078.80");
    assert_eq!(
        oracle["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/module-prefetch-chrome.mjs"
            ))
        )
    );
    assert_eq!(oracle["scriptBeforeStyle"], true);
    assert_eq!(oracle["moduleBeforeStyle"], true);
    assert_eq!(oracle["ranWhileStyleHeld"], false);
    assert_eq!(oracle["executedBeforeStyle"], false);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
    let observed = state.clone();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut tasks = Vec::new();
        while tasks.len() < 5 {
            match listener.accept() {
                Ok((stream, _)) => {
                    let state = observed.clone();
                    tasks.push(std::thread::spawn(move || serve(stream, state)));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "expected resource did not start");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("accept: {error}"),
            }
        }
        for task in tasks {
            task.join().unwrap();
        }
    });
    let mut page = PageSession::open(oracle["html"].as_str().unwrap(), &base, "", "", 10000)
        .await
        .unwrap();
    server.join().unwrap();
    {
        let current = state.0.lock().unwrap();
        assert!(
            current.module_before_style,
            "module prefetch waited for stylesheet completion"
        );
        assert_eq!(
            current.module_requests, 1,
            "preloaded source must be consumed once"
        );
        assert!(
            !current.executed_before_style,
            "script executed before its blocking stylesheet"
        );
    }
    assert_eq!(
        page.eval_json_expression("results").await.unwrap(),
        "[\"rgb(12, 34, 56)\",\"after\",\"module\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn classic_mutation_cannot_reuse_source_under_old_integrity() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let fetched = Arc::new(tokio::sync::Semaphore::new(0));
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let fetched = fetched.clone();
            let requests = observed.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count = socket.read(&mut chunk).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8(bytes).unwrap();
                let body = match request.split_whitespace().nth(1).unwrap() {
                    "/mutate" => {
                        fetched.acquire().await.unwrap().forget();
                        "document.getElementById('m').integrity='sha256-YQ==';"
                    }
                    "/entry" => {
                        requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        fetched.add_permits(1);
                        "globalThis.executed=true;"
                    }
                    other => panic!("unexpected path {other}"),
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    let mut page=PageSession::open("<script src=/mutate></script><script id=m type=module src=/entry onerror='globalThis.failed=true'></script>",&base,"","",10000).await.unwrap();
    assert_eq!(
        page.eval_json_expression("[globalThis.executed===true,globalThis.failed===true]")
            .await
            .unwrap(),
        "[false,true]"
    );
    assert_eq!(
        requests.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "changed integrity must follow the normal fetch/check path"
    );
    server.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn non_network_and_invalid_entries_keep_normal_preparation_behavior() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/invalid-module-url-chrome156.json"
    ))
    .unwrap();
    assert_eq!(
        oracle["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/invalid-module-url-chrome.mjs"
            ))
        )
    );
    let mut page = PageSession::open(
        oracle["html"].as_str().unwrap(),
        "http://example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("events").await.unwrap()).unwrap();
    assert_eq!(events, oracle["results"]);
}

#[tokio::test(flavor = "current_thread")]
async fn document_replacement_aborts_unused_module_prefetch() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let started = Arc::new(tokio::sync::Semaphore::new(0));
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = closed.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let started = started.clone();
            let closed = observed.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count = socket.read(&mut chunk).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8(bytes).unwrap();
                match request.split_whitespace().nth(1).unwrap() {
                    "/replace" => {
                        started.acquire().await.unwrap().forget();
                        let body =
                            "document.open();document.write('<body>replacement');document.close();";
                        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                    }
                    "/pending" => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: 10000\r\nConnection: close\r\n\r\nglobalThis.unused=true;").await.unwrap();
                        started.add_permits(1);
                        let mut byte = [0; 1];
                        let ended =
                            tokio::time::timeout(Duration::from_secs(3), socket.read(&mut byte))
                                .await;
                        closed.store(
                            matches!(ended, Ok(Ok(0)) | Ok(Err(_))),
                            std::sync::atomic::Ordering::SeqCst,
                        );
                    }
                    path => panic!("unexpected path {path}"),
                }
            });
        }
    });
    let mut page = PageSession::open(
        "<script src=/replace></script><script type=module src=/pending></script>",
        &base,
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval_json_expression("[document.body.textContent,globalThis.unused===true]")
            .await
            .unwrap(),
        "[\"replacement\",false]"
    );
    for _ in 0..100 {
        if closed.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        closed.load(std::sync::atomic::Ordering::SeqCst),
        "retired prefetch retained its response stream"
    );
    server.abort();
}

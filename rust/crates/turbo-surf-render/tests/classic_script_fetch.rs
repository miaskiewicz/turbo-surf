use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use turbo_surf_render::PageSession;

#[derive(Default)]
struct State {
    script_requested: bool,
    style_released: bool,
    script_before_style: bool,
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
                    !state.script_requested
                })
                .unwrap();
            current.script_before_style = current.script_requested;
            // Give the downloaded script time to expose premature execution.
            drop(current);
            std::thread::sleep(Duration::from_millis(100));
            lock.lock().unwrap().style_released = true;
            ("text/css", "#q { color: rgb(12, 34, 56) }")
        }
        "/script" => {
            let (lock, changed) = &*state;
            lock.lock().unwrap().script_requested = true;
            changed.notify_all();
            ("text/javascript", "globalThis.results=[getComputedStyle(document.getElementById('q')).color];fetch('/ran');")
        }
        "/ran" => {
            let mut current = state.0.lock().unwrap();
            current.executed_before_style = !current.style_released;
            ("text/plain", "ok")
        }
        _ => panic!("unexpected request {path}"),
    };
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn classic_download_overlaps_blocking_style_but_execution_waits() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/classic-script-fetch-chrome156.json"
    ))
    .unwrap();
    assert_eq!(oracle["browser"]["product"], "Chrome/156.0.8078.80");
    assert_eq!(
        oracle["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/classic-script-fetch-chrome.mjs"
            ))
        )
    );
    assert_eq!(oracle["scriptBeforeStyle"], true);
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
        while tasks.len() < 3 {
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
            current.script_before_style,
            "external script fetch waited for stylesheet completion"
        );
        assert!(
            !current.executed_before_style,
            "script executed before its blocking stylesheet"
        );
    }
    assert_eq!(
        page.eval_json_expression("results").await.unwrap(),
        "[\"rgb(12, 34, 56)\",\"after\"]"
    );
}

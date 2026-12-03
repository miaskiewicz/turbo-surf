use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use turbo_surf_render::PageSession;

#[derive(Default)]
struct State {
    module_requested: bool,
    iframe_before_style: bool,
    image_before_style: bool,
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
    if path == "/image" {
        let mut current = state.0.lock().unwrap();
        current.image_before_style = !current.style_released;
        drop(current);
        image_response(&mut stream);
        return;
    }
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
            ("text/javascript", "globalThis.classicRan=true;globalThis.results=[getComputedStyle(document.getElementById('q')).color];fetch('/ran');")
        }
        "/module" => {
            let (lock, changed) = &*state;
            { let mut state = lock.lock().unwrap(); state.module_requested = true; state.module_requests += 1; }
            changed.notify_all();
            ("text/javascript", "results.push('module');fetch('/module-ran');")
        }
        "/frame" => {
            let mut current = state.0.lock().unwrap();
            current.iframe_before_style = !current.style_released;
            ("text/html", "<!doctype html><body>child")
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

async fn check_parser_frame_admission(html: &str, before_style: bool) {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/parser-frame-admission-chrome156.json"
    ))
    .unwrap();
    assert_eq!(oracle["browser"]["product"], "Chrome/156.0.8078.80");
    assert_eq!(
        oracle["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/parser-frame-admission-chrome.mjs"
            ))
        )
    );
    assert_eq!(oracle["scriptBeforeStyle"], true);
    assert_eq!(oracle["moduleBeforeStyle"], true);
    assert_eq!(oracle["ranWhileStyleHeld"], false);
    assert_eq!(oracle["executedBeforeStyle"], false);
    assert_eq!(oracle["iframeBeforeStyle"], false);
    assert_eq!(oracle["imageBeforeStyle"], true);
    assert_eq!(oracle["imageAfterClassic"], true);
    assert_eq!(oracle["secondClassicRan"], true);
    assert_eq!(oracle["legacyClassicRan"], false);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
    let observed = state.clone();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut tasks = Vec::new();
        while tasks.len() < 7 {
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
    let mut page = PageSession::open(html, &base, "", "", 10000).await.unwrap();
    server.join().unwrap();
    {
        let current = state.0.lock().unwrap();
        assert_eq!(
            current.iframe_before_style, before_style,
            "frame admission must follow its parser position relative to a blocking classic"
        );
        assert!(
            current.image_before_style,
            "image discovery waited for parser execution"
        );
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
        page.eval_json_expression("imageAfterClassic")
            .await
            .unwrap(),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("!!secondClassicRan && !globalThis.legacyClassicRan")
            .await
            .unwrap(),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("results").await.unwrap(),
        "[\"rgb(12, 34, 56)\",\"after\",\"module\"]"
    );
}

fn fixture_html() -> String {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/parser-frame-admission-chrome156.json"
    ))
    .unwrap();
    oracle["html"].as_str().unwrap().to_owned()
}
#[tokio::test(flavor = "current_thread")]
async fn parser_iframe_waits_for_preceding_blocking_script() {
    check_parser_frame_admission(&fixture_html(), false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn iframe_before_the_blocking_script_can_load_while_style_is_held() {
    let frame = "<iframe src=/frame></iframe>";
    let html = fixture_html()
        .replace(frame, "")
        .replacen("<body>", &format!("<body>{frame}"), 1);
    check_parser_frame_admission(&html, true).await;
}

fn image_response(stream: &mut std::net::TcpStream) {
    use base64::Engine;
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/parser-frame-admission-chrome156.json"
    ))
    .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(oracle["imageBase64"].as_str().unwrap())
        .unwrap();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
    stream.write_all(&bytes).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn foreign_script_does_not_hold_parser_resource_completion() {
    let html = fixture_html().replacen(
        "<body>",
        "<body><svg><script src='/never.js'></script></svg>",
        1,
    );
    check_parser_frame_admission(&html, false).await;
}

#[test]
fn parser_gate_coverage_receipt_pins_the_production_source() {
    let receipt: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/parser_resource_gates_js_coverage.json"
    ))
    .unwrap();
    assert_eq!(
        receipt["sourceSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!("../src/parser_resource_gates.js"))
        )
    );
    assert_eq!(
        receipt["rawFunctionAudit"]["neverExecutedIdentities"],
        serde_json::json!([])
    );
}

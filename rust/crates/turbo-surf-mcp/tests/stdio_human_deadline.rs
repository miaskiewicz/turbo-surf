//! One advertised deadline bounds setup, input and navigation in static MCP.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

// Deadline assertions need a single V8-backed fixture at a time.
static DEADLINE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Rpc {
    child: Child,
    responses: Receiver<String>,
    sequence: u64,
    stderr: std::sync::Arc<std::sync::Mutex<String>>,
}
impl Rpc {
    fn open() -> Self {
        let binary = std::env::var("TURBO_SURF_MCP_BIN")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_turbo-surf-mcp").into());
        let mut child = Command::new(binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let stderr = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let captured = stderr.clone();
        let mut errors = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(size) = errors.read(&mut buffer) {
                if size == 0 {
                    break;
                }
                captured
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buffer[..size]));
            }
        });
        let (sender, responses) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            responses,
            sequence: 0,
            stderr,
        }
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.sequence += 1;
        let request = json!({"jsonrpc":"2.0","id":self.sequence,"method":method,"params":params});
        self.send(&request);
        let response = self.response();
        assert_eq!(response["id"], self.sequence);
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
    fn send(&mut self, request: &Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.child.stdin.as_mut().unwrap().flush().unwrap();
    }
    fn response(&self) -> Value {
        let line = self
            .responses
            .recv_timeout(Duration::from_secs(60))
            .expect("stdio response deadline");
        serde_json::from_str(&line).expect(&line)
    }
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let result = self.request("tools/call", json!({"name":name,"arguments":args}));
        let text = result["content"][0]["text"]
            .as_str()
            .expect("tool text response");
        if result["isError"] == true {
            return Err(text.into());
        }
        Ok(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into())))
    }
    fn finish(mut self) {
        self.child.stdin.take();
        // Clean-EOF liveness, not a perf bound: coverage instrumentation flushes
        // the child's profraw on exit, so allow the same slack as the RPC recv.
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "retained actor blocked stdio EOF"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        // Close stdin so the server exits on EOF and the coverage-instrumented
        // child flushes its profraw; SIGKILL only if it overstays the budget.
        drop(self.child.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct StagedSite {
    url: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl StagedSite {
    fn open(delays: [u64; 4]) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            for socket in listener.incoming() {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let mut socket = socket.unwrap();
                let seen = seen.clone();
                workers.push(std::thread::spawn(move||{
                    let mut request=[0;8192];let size=socket.read(&mut request).unwrap();
                    let request=String::from_utf8_lossy(&request[..size]);
                    let path=request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    seen.lock().unwrap().push(path.clone());
                    let (delay,mime,body)=if path=="/setup.js" {
                        (delays[0],"text/javascript","const q=document.querySelector('textarea');q.onblur=()=>{if(q.value==='probe'){document.querySelectorAll=()=>{console.log('deadline-probe-entered');while(true){}};document.body.setAttribute=()=>console.log('deadline-late-marker')}if(q.value==='marker'){document.body.setAttribute=()=>{console.log('deadline-marker-entered');while(true){}};document.body.setAttribute('data-marker','yes')}};q.oninput=()=>fetch('/hold');q.onkeydown=e=>{if(e.key==='~'){console.log('deadline-key-entered');while(true){}}if(e.key==='Enter'){e.preventDefault();q.form.requestSubmit()}};")
                    } else if path=="/hold"{(delays[1],"text/plain","ok")}
                    else if path=="/slow.css"{(delays[2],"text/css","body{color:black}")}
                    else if path.starts_with("/next?"){(delays[3],"text/html","<link rel=stylesheet href=/slow.css><h1>Pending resources</h1><script>window.onload=()=>location.href='/challenge'</script>")}
                    else if path=="/challenge"{(0,"text/html","<h1>Local challenge</h1>")}
                    else{(0,"text/html","<form action=/next role=search><textarea name=q></textarea><button>Search</button></form><script src=/setup.js></script>")};
                    std::thread::sleep(Duration::from_millis(delay));
                    let _=write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            url: format!("http://{address}/"),
            requests,
            stop,
            thread: Some(thread),
        }
    }
    fn count(&self, prefix: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.starts_with(prefix))
            .count()
    }
}
impl Drop for StagedSite {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(
            self.url.trim_start_matches("http://").trim_end_matches('/'),
        );
        self.thread.take().unwrap().join().unwrap();
    }
}
fn open(site: &StagedSite) -> Rpc {
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    rpc
}
fn timeout_error(error: &str) {
    assert!(
        error.contains("timeout") || error.contains("budget") || error.contains("deadline"),
        "{error}"
    );
}

#[test]
fn stdio_human_deadline_stops_setup_and_larger_deadline_keeps_real_challenge() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([250, 0, 50, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":40}),
        )
        .unwrap_err();
    timeout_error(&error);
    assert!(began.elapsed() < Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(site.count("/next"), 0);
    let result = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":30000}),
        )
        .unwrap();
    assert_eq!(result["navigated"], true, "{result}");
    assert!(
        result["navigated_to"]
            .as_str()
            .unwrap()
            .ends_with("/challenge"),
        "{result}"
    );
    assert!(rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("Local challenge"));
    rpc.finish();
}

#[test]
fn stdio_human_deadline_stops_active_input_without_late_click() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([0, 0, 0, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error=rpc.call("human_interact",json!({"steps":[{"focus":"textarea"},{"type":"~"},{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":2000})).unwrap_err();
    timeout_error(&error);
    assert!(began.elapsed() < Duration::from_secs(10));
    let until = Instant::now() + Duration::from_secs(10);
    while !rpc.stderr.lock().unwrap().contains("deadline-key-entered") {
        assert!(Instant::now() < until, "handler entry missing: {error}");
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(site.count("/next"), 0);
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

#[test]
fn stdio_human_deadline_stops_navigation_and_keeps_committed_document() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([3000, 0, 3000, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":5000}),
        )
        .unwrap_err();
    timeout_error(&error);
    assert!(began.elapsed() < Duration::from_secs(6));
    assert_eq!(site.count("/next"), 1);
    std::thread::sleep(Duration::from_millis(3100));
    assert_eq!(site.count("/challenge"), 0);
    assert!(rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("Pending resources"));
    let requests = rpc.call("requests", json!({})).unwrap();
    assert!(requests
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap()
        .contains("/next?"));
    rpc.finish();
}

#[test]
fn stdio_human_deadline_caller_override_wins_saved_routine_budget() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([250, 0, 0, 0]);
    let mut rpc = open(&site);
    let error = rpc
        .call(
            "human_interact",
            json!({"routine":"google-serp","params":{"query":"local"},"timeout_ms":40}),
        )
        .unwrap_err();
    timeout_error(&error);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(site.count("/next"), 0);
    rpc.finish();
}

#[test]
fn stdio_human_deadline_explicit_cancel_releases_setup_without_late_input() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([500, 0, 0, 0]);
    let mut rpc = open(&site);
    rpc.sequence += 1;
    let id = rpc.sequence;
    rpc.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"human_interact","arguments":{"steps":[{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":30000}}}));
    let until = Instant::now() + Duration::from_secs(10);
    while site.count("/setup.js") == 0 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(1));
    }
    rpc.send(
        &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}),
    );
    let response = rpc.response();
    assert_eq!(response["error"]["code"], -32800, "{response}");
    std::thread::sleep(Duration::from_millis(550));
    assert_eq!(site.count("/next"), 0);
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

#[test]
fn stdio_human_deadline_cancels_input_waiting_for_navigation_commit() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([0, 0, 0, 3000]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"button"}],"startDelay":0,"startJitter":0,"timeout_ms":1500}),
        )
        .unwrap_err();
    timeout_error(&error);
    assert!(began.elapsed() < Duration::from_secs(3));
    assert_eq!(site.count("/next"), 1);
    std::thread::sleep(Duration::from_millis(3100));
    assert_eq!(site.count("/challenge"), 0);
    assert!(!rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("Pending resources"));
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

#[test]
fn stdio_human_deadline_saved_routine_gets_its_declared_total_budget() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([6000, 0, 6000, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let result = rpc.call("human_interact", json!({"routine":"google-serp","params":{"query":"local"},"startDelay":0,"startJitter":0})).unwrap();
    assert!(began.elapsed() > Duration::from_secs(10));
    assert!(began.elapsed() < Duration::from_secs(30));
    assert!(
        result["navigated_to"]
            .as_str()
            .unwrap()
            .ends_with("/challenge"),
        "{result}"
    );
    assert_eq!(site.count("/next?"), 1);
    assert_eq!(site.count("/challenge"), 1);
    rpc.finish();
}

#[test]
fn stdio_human_deadline_probe_cannot_hide_expiry_or_run_late_marker() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([0, 0, 0, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error = rpc.call("human_interact", json!({"steps":[{"focus":"textarea"},{"type":"probe"}],"startDelay":0,"startJitter":0,"timeout_ms":5000})).unwrap_err();
    timeout_error(&error);
    // Allow runner scheduling and cleanup after the five-second deadline.
    assert!(began.elapsed() < Duration::from_secs(12));
    let until = Instant::now() + Duration::from_secs(10);
    while !rpc
        .stderr
        .lock()
        .unwrap()
        .contains("deadline-probe-entered")
    {
        assert!(Instant::now() < until, "probe entry missing: {error}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!rpc.stderr.lock().unwrap().contains("deadline-late-marker"));
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

#[test]
fn stdio_human_deadline_marker_cannot_hide_expiry() {
    let _guard = DEADLINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let site = StagedSite::open([0, 0, 0, 0]);
    let mut rpc = open(&site);
    let began = Instant::now();
    let error = rpc.call("human_interact", json!({"steps":[{"focus":"textarea"},{"type":"marker"}],"startDelay":0,"startJitter":0,"timeout_ms":5000})).unwrap_err();
    timeout_error(&error);
    // Allow runner scheduling and cleanup after the five-second deadline.
    assert!(began.elapsed() < Duration::from_secs(12));
    let until = Instant::now() + Duration::from_secs(10);
    while !rpc
        .stderr
        .lock()
        .unwrap()
        .contains("deadline-marker-entered")
    {
        assert!(Instant::now() < until, "marker entry missing: {error}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

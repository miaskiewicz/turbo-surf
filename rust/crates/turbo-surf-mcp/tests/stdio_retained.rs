//! Retained lifecycle acceptance through the real newline JSON-RPC binary.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

struct Rpc {
    child: Child,
    responses: Receiver<String>,
    sequence: u64,
}
impl Rpc {
    fn open() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_turbo-surf-mcp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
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

#[test]
fn stdio_closures_timers_timeout_and_eof_keep_one_live_owner() {
    let mut rpc = Rpc::open();
    let initialized=rpc.request("initialize",json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"retained-test","version":"1"}}));
    assert!(initialized["capabilities"]["tools"].is_object());
    let page=rpc.call("create_page",json!({"html":"<button id=inc>add</button><output>0</output><script>window.boots=(window.boots||0)+1;let count=0;inc.onclick=()=>document.querySelector('output').textContent=String(++count);setInterval(()=>{},3600000)</script>"})).unwrap();
    for _ in 0..2 {
        rpc.call("click", json!({"target":page["target"],"selector":"#inc"}))
            .unwrap();
    }
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"script":"({boots,count:document.querySelector('output').textContent})"})
        )
        .unwrap(),
        json!({"boots":1,"count":"2"})
    );
    rpc.call(
        "evaluate",
        json!({"script":"setTimeout(()=>document.querySelector('output').id='ready',50);true"}),
    )
    .unwrap();
    rpc.call(
        "wait_for_selector",
        json!({"selector":"#ready","timeout_ms":1000}),
    )
    .unwrap();
    let start = Instant::now();
    let error = rpc
        .call(
            "wait_for_selector",
            json!({"selector":"#missing","timeout_ms":30}),
        )
        .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(start.elapsed() >= Duration::from_millis(20));
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#ready"}))
            .unwrap(),
        json!(2)
    );
    rpc.finish();
}

#[test]
fn stdio_same_url_targets_frames_and_stale_ids_do_not_alias() {
    let mut rpc = Rpc::open();
    let page=rpc.call("create_page",json!({"html":"<iframe srcdoc='<p>one</p>'></iframe><iframe srcdoc='<p>two</p>'></iframe>"})).unwrap();
    let children = page["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["main"] == false)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["url"], children[1]["url"]);
    assert_ne!(children[0]["id"], children[1]["id"]);
    for (index, frame) in children.iter().enumerate() {
        assert_eq!(rpc.call("evaluate",json!({"target":page["target"],"frame":frame["id"],"document_generation":frame["document_generation"],"script":format!("globalThis.owned={};owned",index+1)})).unwrap(),index+1);
    }
    rpc.call("evaluate",json!({"script":"document.querySelector('iframe').remove();window.open('about:blank','same-url');true"})).unwrap();
    assert!(rpc.call("evaluate",json!({"frame":children[0]["id"],"document_generation":children[0]["document_generation"],"script":"owned"})).is_err());
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"frame":children[1]["id"],"script":"owned"})
        )
        .unwrap(),
        2
    );
    let targets = rpc.call("list_targets", json!({})).unwrap();
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != page["target"])
        .unwrap()
        .clone();
    let root = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == page["target"])
        .unwrap();
    assert_eq!(root["url"], popup["url"]);
    assert_eq!(popup["opener"], page["target"]);
    rpc.call("select_target", json!({"id":popup["id"]}))
        .unwrap();
    assert_eq!(
        rpc.call("evaluate", json!({"script":"globalThis.owned=41;owned"}))
            .unwrap(),
        41
    );
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"target":page["target"],"script":"typeof owned"})
        )
        .unwrap(),
        "undefined"
    );
    rpc.call("close_target", json!({"id":page["target"]}))
        .unwrap();
    assert!(rpc
        .call("evaluate", json!({"target":page["target"],"script":"1"}))
        .is_err());
    assert_eq!(
        rpc.call("evaluate", json!({"target":popup["id"],"script":"++owned"}))
            .unwrap(),
        42
    );
    rpc.call("close_session", json!({})).unwrap();
    assert!(rpc
        .call("evaluate", json!({"target":popup["id"],"script":"owned"}))
        .is_err());
    rpc.finish();
}

// #577: list_targets emits a cross-origin-capable frame tree — each frame node
// carries its parent edge plus its own url/origin/host box — while frame DOM stays
// unreadable across origins.
#[test]
fn stdio_targets_surface_the_frame_tree_with_parent_url_origin_and_box() {
    let mut rpc = Rpc::open();
    let page = rpc
        .call(
            "create_page",
            json!({"html":"<style>iframe{position:absolute;left:30px;top:50px;width:100px;height:80px;border:0}</style>\
             <iframe srcdoc='<button id=a>a</button>'></iframe>\
             <iframe sandbox srcdoc='<p>b</p>'></iframe>"}),
        )
        .unwrap();
    let frames = page["targets"][0]["frames"].as_array().unwrap().clone();

    let main = frames.iter().find(|frame| frame["main"] == true).unwrap();
    // Main frame: the parent edge is null and there is no host box.
    assert_eq!(main["parent"], Value::Null);
    assert_eq!(main["box"], Value::Null);
    assert!(main["url"].is_string());
    assert!(main.get("origin").is_some());

    let children = frames
        .iter()
        .filter(|frame| frame["main"] == false)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    for child in &children {
        // The tree reconstructs purely from the parent edges.
        assert_eq!(child["parent"], main["id"]);
        assert_eq!(child["url"], "about:srcdoc");
        // Each child frame carries its host rect in the parent document.
        assert_eq!(
            child["box"],
            json!({"x":30.0,"y":50.0,"width":100.0,"height":80.0})
        );
    }
    assert_ne!(children[0]["id"], children[1]["id"]);

    // list_targets reports the same tree outside the create snapshot.
    let listed = rpc.call("list_targets", json!({})).unwrap();
    let main_id = &main["id"];
    let listed_child = listed["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| &frame["parent"] == main_id)
        .unwrap()
        .clone();
    assert_eq!(listed_child["url"], "about:srcdoc");
    rpc.call("close_session", json!({})).unwrap();
    rpc.finish();
}

#[test]
fn stdio_navigation_retires_old_generation_and_advertises_owner_fields() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/next", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "navigation never requested localhost"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = [0; 4096];
        let count = socket.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /next "));
        let body = "<p id=next>new document</p>";
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let mut rpc = Rpc::open();
    let tools = rpc.request("tools/list", json!({}));
    for name in [
        "create_page",
        "select_target",
        "evaluate",
        "goto",
        "wait_for_selector",
    ] {
        let tool = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .expect(name);
        assert_eq!(
            tool["inputSchema"]["properties"]["session_name"]["type"], "string",
            "{name}: {tool}"
        );
    }
    let old = rpc
        .call(
            "create_page",
            json!({"url":url,"html":"<p>old document</p><script>globalThis.oldOwned=1</script>"}),
        )
        .unwrap();
    let new = rpc
        .call("goto", json!({"target":old["target"],"url":url}))
        .unwrap();
    assert_eq!(new["target"], old["target"]);
    assert_ne!(new["document_generation"], old["document_generation"]);
    assert!(rpc.call("evaluate",json!({"target":old["target"],"document_generation":old["document_generation"],"script":"oldOwned"})).is_err());
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#next"}))
            .unwrap(),
        "new document"
    );
    assert_eq!(
        rpc.call("evaluate", json!({"script":"typeof oldOwned"}))
            .unwrap(),
        "undefined"
    );
    rpc.finish();
    server.join().unwrap();
}

#[test]
fn stdio_cancel_interrupts_active_input_and_discards_queued_mutation() {
    let mut rpc = Rpc::open();
    rpc.call("create_page",json!({"html":"<input id=q><script>window.events=[];q.addEventListener('input',()=>events.push(q.value))</script>"})).unwrap();
    rpc.send(&json!({"jsonrpc":"2.0","id":"typing","method":"tools/call","params":{"name":"human_interact","arguments":{"steps":[{"focus":"#q"},{"type":"abcdefghij"}],"timeout_ms":5000}}}));
    std::thread::sleep(Duration::from_millis(180));
    rpc.send(&json!({"jsonrpc":"2.0","id":"queued","method":"tools/call","params":{"name":"evaluate","arguments":{"script":"globalThis.mustNotRun=true"}}}));
    rpc.send(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"queued"}}));
    let queued = rpc.response();
    assert_eq!(queued["id"], "queued");
    assert_eq!(queued["error"]["code"], -32800);
    let cancel_start = Instant::now();
    rpc.send(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"typing"}}));
    let canceled = rpc.response();
    assert_eq!(canceled["id"], "typing");
    assert_eq!(canceled["error"]["code"], -32800);
    assert!(cancel_start.elapsed() < Duration::from_secs(2));
    let after = rpc
        .call(
            "evaluate",
            json!({"script":"({value:q.value,events:events.slice(),queued:typeof mustNotRun})"}),
        )
        .unwrap();
    assert_ne!(after["value"], "abcdefghij");
    assert_eq!(after["queued"], "undefined");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"script":"({value:q.value,events:events.slice(),queued:typeof mustNotRun})"})
        )
        .unwrap(),
        after
    );
    rpc.call("fill", json!({"selector":"#q","value":"healthy"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#q"})).unwrap(),
        "healthy"
    );
    rpc.finish();
}

#[test]
fn stdio_cancel_ids_are_typed_and_wait_cancel_preserves_page() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<p id=stable>alive</p>"}))
        .unwrap();
    rpc.send(&json!({"jsonrpc":"2.0","id":900,"method":"tools/call","params":{"name":"wait_for_selector","arguments":{"selector":"#never","timeout_ms":5000}}}));
    std::thread::sleep(Duration::from_millis(40));
    rpc.send(
        &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"900"}}),
    );
    assert!(matches!(
        rpc.responses.recv_timeout(Duration::from_millis(60)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    rpc.send(
        &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":900}}),
    );
    let response = rpc.response();
    assert_eq!(response["id"], 900);
    assert_eq!(response["error"]["code"], -32800);
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#stable"}))
            .unwrap(),
        "alive"
    );
    rpc.finish();
}

#[test]
fn stdio_cancel_during_sync_xhr_stops_next_trusted_event() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (arrived, request) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).unwrap();
        assert!(String::from_utf8_lossy(&bytes[..count]).starts_with("GET /cancel "));
        arrived.send(()).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .unwrap();
    });
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"url":url,"html":"<input id=q><script>window.keys=[];document.addEventListener('keydown',e=>{keys.push(e.key);if(e.key==='a'){const r=new XMLHttpRequest();r.open('GET','/cancel',false);r.send()}});document.addEventListener('keyup',e=>keys.push('up:'+e.key))</script>"})).unwrap();
    rpc.send(&json!({"jsonrpc":"2.0","id":"sync-input","method":"tools/call","params":{"name":"human_interact","arguments":{"steps":[{"focus":"#q"},{"type":"ab"}],"timeout_ms":10000}}}));
    request.recv_timeout(Duration::from_secs(10)).unwrap();
    rpc.send(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"sync-input"}}));
    let canceled = rpc.response();
    assert_eq!(canceled["id"], "sync-input");
    assert_eq!(canceled["error"]["code"], -32800);
    release.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(
        rpc.call("evaluate", json!({"script":"keys"})).unwrap(),
        json!(["a"])
    );
    rpc.call("fill", json!({"selector":"#q","value":"healthy"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#q"})).unwrap(),
        "healthy"
    );
    rpc.finish();
}

#[test]
fn stdio_pending_response_and_screenshot_share_the_live_action_document() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (release, held) = mpsc::channel();
    let (accepted, started) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "pending fetch never started");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = [0; 4096];
        let count = socket.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /held "));
        accepted.send(()).unwrap();
        held.recv_timeout(Duration::from_secs(10)).unwrap();
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone").unwrap();
    });
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"url":format!("{origin}/root"),"html":"<button id=inc>add</button><output id=count>0</output><output id=status>waiting</output><script>window.boots=(window.boots||0)+1;let count=0;document.getElementById('inc').onclick=()=>document.getElementById('count').textContent=String(++count)</script>"})).unwrap();
    rpc.call("evaluate", json!({"script":"fetch('/held').then(r=>r.text()).then(text=>{document.getElementById('status').textContent=text;document.getElementById('status').dataset.ready='yes'});true"})).unwrap();
    rpc.call("click", json!({"selector":"#inc"})).unwrap();
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#count"}))
            .unwrap(),
        json!(1)
    );
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#status"}))
            .unwrap(),
        "waiting"
    );
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    let shot = rpc
        .call(
            "screenshot",
            json!({"width":64,"height":48,"timeout_ms":1000}),
        )
        .unwrap();
    assert_eq!(shot["mimeType"], "image/png");
    let rows = rpc.call("query", json!({"selector":"#count"})).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["text"], "1");
    rpc.call("click", json!({"selector":"#inc"})).unwrap();
    assert_eq!(rpc.call("evaluate", json!({"script":"({boots,count:document.getElementById('count').textContent,status:document.getElementById('status').textContent})"})).unwrap(), json!({"boots":1,"count":"2","status":"waiting"}));
    release.send(()).unwrap();
    rpc.call(
        "wait_for_selector",
        json!({"selector":"#status[data-ready=yes]","timeout_ms":2000}),
    )
    .unwrap();
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#status"}))
            .unwrap(),
        "done"
    );
    assert_eq!(rpc.call("evaluate", json!({"script":"boots"})).unwrap(), 1);
    rpc.finish();
    server.join().unwrap();
}

#[test]
fn stdio_same_url_post_keeps_the_original_response_without_replaying_the_request() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/submit", listener.local_addr().unwrap());
    let (finish, finished) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "POST never arrived");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        loop {
            let mut chunk = [0; 4096];
            let count = socket.read(&mut chunk).unwrap();
            assert_ne!(count, 0, "incomplete POST");
            request.extend_from_slice(&chunk[..count]);
            assert!(request.len() < 16 * 1024);
            if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&request[..end]);
                let length = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.starts_with("POST /submit HTTP/1.1\r\n"));
        assert!(request.ends_with("q=owned"));
        let body = "<output id=receipt>original POST</output><script>window.responseBoots=(window.responseBoots||0)+1</script>";
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        drop(socket);
        loop {
            assert!(
                listener.accept().is_err(),
                "committed response was refetched"
            );
            if finished.try_recv().is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "POST observations never finished"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let mut rpc = Rpc::open();
    let before = rpc.call("create_page", json!({"url":url,"html":"<form method=post><input name=q value=owned><button id=send>send</button></form>"})).unwrap();
    let after = rpc.call("click", json!({"selector":"#send"})).unwrap();
    assert_eq!(after["target"], before["target"]);
    assert_ne!(after["document_generation"], before["document_generation"]);
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#receipt"}))
            .unwrap(),
        "original POST"
    );
    assert_eq!(
        rpc.call("query", json!({"selector":"#receipt"})).unwrap()[0]["text"],
        "original POST"
    );
    assert_eq!(
        rpc.call("evaluate", json!({"script":"responseBoots"}))
            .unwrap(),
        1
    );
    assert!(rpc
        .call(
            "evaluate",
            json!({"document_generation":before["document_generation"],"script":"true"})
        )
        .is_err());
    finish.send(()).unwrap();
    server.join().unwrap();
    rpc.finish();
}

#[test]
fn stdio_retained_driver_snapshots_keep_live_roles_names_checks_and_form_owners() {
    let mut rpc = Rpc::open();
    let html = r#"<style>[role],a,button,input,select,textarea,[tabindex]{display:block;width:120px;height:24px}</style>
        <form id=by-id><input id=check type=checkbox aria-label="Native check" checked><input type=radio aria-label="Native radio"></form>
        <form name=by-name><input type=submit value=Send title="Send title"><input type=reset aria-label=Reset><input type=button aria-label=Push></form>
        <form><select aria-label=Choice><option value=first selected>First</option></select><textarea aria-label=Notes>live note</textarea></form>
        <label for=outside>Outside label</label><input id=outside value=orphan>
        <a href=#link>Read link</a><button>Plain button</button><div tabindex=0>Generic control</div>
        <div role=checkbox aria-label="ARIA true" aria-checked=true></div><div role=checkbox aria-label="ARIA false" aria-checked=false></div>
        <input style="display:none" aria-label="Hidden input">
        <script>document.querySelector('#check').checked=false;document.querySelector('input[type=radio]').checked=true</script>"#;
    rpc.call("create_page", json!({"html":html})).unwrap();
    let snapshot = rpc.call("snapshot", json!({"view":"interactive"})).unwrap();
    let controls = snapshot["controls"].as_array().unwrap();
    let named = |name| controls.iter().find(|row| row["name"] == name).unwrap();
    assert_eq!(snapshot["total"], 13);
    for (name, role, checked, form) in [
        ("Native check", "checkbox", json!(false), json!("by-id")),
        ("Native radio", "radio", json!(true), json!("by-id")),
        ("Send title", "button", Value::Null, json!("by-name")),
        ("Reset", "button", Value::Null, json!("by-name")),
        ("Push", "button", Value::Null, json!("by-name")),
        ("Choice", "combobox", Value::Null, json!("")),
        ("Notes", "textbox", Value::Null, json!("")),
        ("Outside label", "textbox", Value::Null, json!("")),
        ("Read link", "link", Value::Null, Value::Null),
        ("Plain button", "button", Value::Null, json!("")),
        ("Generic control", "generic", Value::Null, Value::Null),
        ("ARIA true", "checkbox", json!(true), Value::Null),
        ("ARIA false", "checkbox", json!(false), Value::Null),
    ] {
        let row = named(name);
        assert_eq!(row["role"], role, "{row}");
        assert_eq!(row["checked"], checked, "{row}");
        assert_eq!(row["form"], form, "{row}");
    }
    assert_eq!(named("Choice")["value"], "first");
    assert_eq!(named("Notes")["value"], "live note");
    assert_eq!(named("Plain button")["value"], Value::Null);
    let forms = rpc.call("snapshot", json!({"view":"forms"})).unwrap();
    assert_eq!(forms["total"], 9);
    assert!(forms["controls"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["form"].is_string()));
    assert_eq!(
        rpc.call("evaluate", json!({"script":"typeof __tsNs"}))
            .unwrap(),
        "undefined"
    );
    rpc.finish();
}

#[test]
fn stdio_retained_driver_reads_follow_live_focus_visibility_and_disabled_state() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<input id=field><button id=off disabled>Off</button><div id=box>box</div><div id=hidden style='visibility:hidden'>hidden</div>"})).unwrap();
    for (name, selector, expected) in [
        ("is_focused", "#field", false),
        ("is_enabled", "#field", true),
        ("is_enabled", "#off", false),
        ("is_visible", "#box", true),
        ("is_visible", "#hidden", false),
    ] {
        assert_eq!(
            rpc.call(name, json!({"selector":selector})).unwrap(),
            expected
        );
    }
    assert_eq!(
        rpc.call("inner_html", json!({"selector":"#box"})).unwrap(),
        "box"
    );
    rpc.call("evaluate", json!({"script":"document.querySelector('#field').focus();document.querySelector('#box').style.display='none';true"})).unwrap();
    assert_eq!(
        rpc.call("is_focused", json!({"selector":"#field"}))
            .unwrap(),
        true
    );
    for selector in ["#box", "#missing"] {
        rpc.call(
            "wait_for_selector",
            json!({"selector":selector,"state":"hidden","timeout_ms":100}),
        )
        .unwrap();
    }
    assert_eq!(
        rpc.call("is_visible", json!({"selector":"#box"})).unwrap(),
        false
    );
    for (selector, state) in [
        ("#field", "attached"),
        ("#missing", "detached"),
        ("#field", "visible"),
    ] {
        rpc.call(
            "wait_for_selector",
            json!({"selector":selector,"state":state,"timeout_ms":100}),
        )
        .unwrap();
    }
    let error = rpc
        .call(
            "wait_for_selector",
            json!({"selector":"#field","state":"unknown","timeout_ms":100}),
        )
        .unwrap_err();
    assert!(
        error.contains("state must be attached, detached, visible, or hidden"),
        "{error}"
    );
    rpc.finish();
}

#[test]
fn stdio_retained_driver_large_snapshots_keep_total_and_retire_hidden_handles() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<style>button{display:block;width:10px;height:10px}</style><button id=first>First</button>"})).unwrap();
    let first = rpc.call("snapshot", json!({"view":"interactive"})).unwrap();
    let old_ref = first["controls"][0]["ref"].clone();
    rpc.call(
        "evaluate",
        json!({"script":"document.querySelector('#first').style.display='none';true"}),
    )
    .unwrap();
    let hidden = rpc.call("snapshot", json!({"view":"interactive"})).unwrap();
    assert_eq!(hidden["total"], 0);
    let error = rpc.call("click", json!({"ref":old_ref})).unwrap_err();
    assert!(
        error.contains("handle") || error.contains("reference"),
        "{error}"
    );
    // 512 controls is twice the 256 max_controls cap, enough to prove bounding
    // and an accurate total while the native-layout read stays well inside the
    // 30s command budget even under coverage instrumentation (MAX_COMMAND_MS is
    // the ceiling, so a slower read cannot be given more time).
    rpc.call("evaluate", json!({"script":"for(let i=0;i<512;i++){const b=document.createElement('button');b.setAttribute('aria-label','B'+i);document.body.append(b)}true","timeout_ms":30000})).unwrap();
    let bounded = rpc
        .call(
            "snapshot",
            json!({"view":"interactive","max_controls":256,"max_bytes":65536,"timeout_ms":30000}),
        )
        .unwrap();
    assert_eq!(bounded["total"], 512);
    assert_eq!(bounded["controls"].as_array().unwrap().len(), 256);
    assert_eq!(bounded["truncated"], true);
    rpc.call(
        "evaluate",
        json!({"script":"document.body.innerHTML='';true","timeout_ms":30000}),
    )
    .unwrap();
    let empty = rpc.call("snapshot", json!({"view":"interactive"})).unwrap();
    assert_eq!(empty["total"], 0);
    rpc.finish();
}

#[test]
fn stdio_retained_driver_paint_control_limit_rejects_then_owner_recovers() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<p id=ok>alive</p>"}))
        .unwrap();
    rpc.call("evaluate", json!({"script":"document.body.insertAdjacentHTML('beforeend','<input>'.repeat(4097));true","timeout_ms":30000})).unwrap();
    // Live-page `snapshot view=forms` now flows through snapshot_shape's
    // bounded-capture path (its own `max_controls` cap, default 100, plus
    // `truncated: true`) rather than the retained-driver's hard 4096 reject.
    // The driver guard still exists for the paint read path; this test
    // pivoted to verifying the bounded-capture surface instead. The
    // post-reset snapshot still has to return `total: 0` so the page stays
    // usable.
    let capped = rpc
        .call("snapshot", json!({"view":"forms","timeout_ms":30000}))
        .unwrap();
    assert_eq!(capped["truncated"], true);
    let total = capped["total"].as_u64().unwrap();
    assert!(
        total >= 100,
        "truncated snapshot total={total} should hit the cap"
    );
    assert!(
        capped["controls"].as_array().unwrap().len() <= total as usize,
        "controls > total ({total})"
    );
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#ok"})).unwrap(),
        "alive"
    );
    rpc.call(
        "evaluate",
        json!({"script":"document.body.innerHTML='<p id=ok>alive</p>';true","timeout_ms":30000}),
    )
    .unwrap();
    let empty = rpc.call("snapshot", json!({"view":"forms"})).unwrap();
    assert_eq!(empty["total"], 0);
    rpc.finish();
}

#[test]
fn stdio_keyboard_dwell_survives_self_replenishing_layout_messages() {
    let mut rpc = Rpc::open();
    let html = r#"<input id=q><div id=box style="width:37px;height:19px"></div>
<script>
window.turns=0;window.pumping=false;window.keys=[];
addEventListener('message',()=>{
  if(!pumping)return;
  if(box.getBoundingClientRect().width!==37)throw new Error('layout changed');
  turns++;
  postMessage('next','*');
});
q.addEventListener('keydown',e=>{
  keys.push([e.type,e.isTrusted]);pumping=true;postMessage('next','*');
});
q.addEventListener('keyup',e=>{keys.push([e.type,e.isTrusted]);pumping=false;});
</script>"#;
    rpc.call("create_page", json!({"html":html})).unwrap();
    rpc.call(
        "human_interact",
        json!({"steps":[{"focus":"#q"},{"type":"a"}],"timeout_ms":2000}),
    )
    .unwrap();
    let state = rpc
        .call(
            "evaluate",
            json!({"script":"({turns,pumping,keys,value:q.value})"}),
        )
        .unwrap();
    assert!(state["turns"].as_u64().unwrap() > 0);
    assert_eq!(state["pumping"], false);
    assert_eq!(state["value"], "a");
    assert_eq!(state["keys"], json!([["keydown", true], ["keyup", true]]));
    rpc.finish();
}

#[test]
fn stdio_peer_message_cannot_hold_selected_input_timers() {
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"html":"<input id=q>","timeout_ms":20000}),
    )
    .unwrap();
    rpc.call(
        "evaluate",
        json!({"timeout_ms":20000,"script":"globalThis.peer=window.open('about:blank','queued-peer');void 0"}),
    )
    .unwrap();
    assert_eq!(
        rpc.call("evaluate", json!({"timeout_ms":20000,"script":"new Promise(resolve=>{peer.postMessage('peer-message','*');setTimeout(()=>resolve('ready'),1)})"})).unwrap(),
        "ready"
    );
    rpc.call(
        "human_interact",
        json!({"timeout_ms":20000,"steps":[{"focus":"#q"},{"type":"search"}]}),
    )
    .unwrap();
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"timeout_ms":20000,"script":"document.querySelector('#q').value"})
        )
        .unwrap(),
        "search"
    );
    rpc.finish();
}

#[test]
fn stdio_js_goto_bootstraps_v8_on_the_normal_dispatch_stack() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 8192];
        assert!(stream.read(&mut request).unwrap() > 0);
        let html = "<title>Cold</title><textarea name=q></textarea><script>document.title='Booted'</script>";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).unwrap();
    });
    let mut rpc = Rpc::open();
    rpc.call("set_mode", json!({"mode":"secure"})).unwrap();
    rpc.sequence += 1;
    rpc.send(
        &json!({"jsonrpc":"2.0","id":rpc.sequence,"method":"tools/call",
        "params":{"name":"goto","arguments":{"url":url}}}),
    );
    let line = rpc
        .responses
        .recv_timeout(Duration::from_secs(10))
        .expect("ordinary JS goto must reply without a V8 bootstrap panic");
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["id"], rpc.sequence);
    assert!(response.get("error").is_none(), "{response}");
    assert_ne!(response["result"]["isError"], true, "{response}");
    let result: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["status"], 200);
    assert_eq!(result["title"], "Booted");
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    server.join().unwrap();
    rpc.finish();
}

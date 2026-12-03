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
            .recv_timeout(Duration::from_secs(15))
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
        let deadline = Instant::now() + Duration::from_secs(3);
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

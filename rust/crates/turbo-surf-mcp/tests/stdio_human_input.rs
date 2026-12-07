//! Native human input through the real newline JSON-RPC binary.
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
        let binary = std::env::var("TURBO_SURF_MCP_BIN")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_turbo-surf-mcp").into());
        let mut child = Command::new(binary)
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

struct Site {
    url: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Site {
    fn open(html: &'static str) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let join = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                let mut input = [0; 8192];
                let size = stream.read(&mut input).unwrap();
                let request = String::from_utf8_lossy(&input[..size]);
                let body = if request.starts_with("GET /search?") {
                    "<h1>Native results</h1>"
                } else {
                    html
                };
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        Self {
            url: format!("http://{address}/"),
            stop,
            join: Some(join),
        }
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let address = self.url.trim_start_matches("http://").trim_end_matches('/');
        let _ = std::net::TcpStream::connect(address);
        self.join.take().unwrap().join().unwrap();
    }
}

#[test]
fn stdio_human_input_focus_trust_and_enter_commit_the_real_form() {
    let site = Site::open(
        r#"<form role=search action=/search><textarea name=q></textarea><button>Search</button></form><script>
    const q=document.querySelector('textarea');
    q.onkeydown=event=>{if(event.key==='Enter'&&event.isTrusted&&document.activeElement===q){event.preventDefault();q.form.requestSubmit()}};
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("set_mode", json!({"mode":"secure"})).unwrap();
    rpc.call("goto", json!({"url":site.url})).unwrap();
    let result=rpc.call("human_interact",json!({"routine":"google-serp","params":{"query":"turbo dom rust"},"startDelay":0,"startJitter":0})).unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["steps"], 6, "{result}");
    assert_eq!(result["navigated"], true, "{result}");
    let url = url::Url::parse(result["navigated_to"].as_str().unwrap()).unwrap();
    assert_eq!(url.path(), "/search");
    assert!(url
        .query_pairs()
        .any(|(key, value)| key == "q" && value == "turbo dom rust"));
    assert!(rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("Native results"));
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    rpc.finish();
}

#[test]
fn stdio_human_input_keeps_inline_state_cancellation_and_error_recovery() {
    let site = Site::open(
        r#"<input id=q><button id=b>Count</button><script>
    const q=document.querySelector('input');
    q.onkeydown=event=>{if(event.key==='x')event.preventDefault()};
    q.oninput=()=>document.body.setAttribute('data-value',q.value);
    q.onblur=()=>document.body.setAttribute('data-blur',String(document.activeElement!==q));
    document.querySelector('button').onclick=()=>document.body.setAttribute('data-count',String(+(document.body.getAttribute('data-count')||0)+1));
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    for _ in 0..2 {
        let result=rpc.call("human_interact",json!({"steps":[{"focus":"#q"},{"type":"xy"},{"blur":true},{"click":"#b"}],"startDelay":0,"startJitter":0})).unwrap();
        assert_eq!(result["completed"], true);
        assert_eq!(result["navigated"], false);
    }
    let html = rpc.call("html", json!({})).unwrap();
    let html = html.as_str().unwrap();
    assert!(html.contains("data-count=\"2\""), "{html}");
    assert!(html.contains("data-value=\"y\""), "{html}");
    assert!(html.contains("data-blur=\"true\""), "{html}");
    for step in [
        json!({"focus":true}),
        json!({"move":{"selector":"#missing"}}),
        json!({"unknown":1}),
    ] {
        assert!(rpc
            .call(
                "human_interact",
                json!({"steps":[step],"startDelay":0,"startJitter":0})
            )
            .is_err());
    }
    assert_eq!(
        rpc.call(
            "human_interact",
            json!({"steps":[{"click":"#b"}],"startDelay":0,"startJitter":0})
        )
        .unwrap()["completed"],
        true
    );
    assert!(rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("data-count=\"3\""));
    rpc.finish();
}

#[test]
fn stdio_human_input_click_true_keeps_pointer_offsets_path_delay_and_dwell() {
    let site = Site::open(
        r#"<button style='position:absolute;left:40px;top:50px;width:100px;height:40px'>Hit</button><script>
    let first=null,down=0,moves=0;
    document.onpointermove=e=>{if(!first)first=[e.clientX,e.clientY];moves++};
    document.onmousedown=()=>down=performance.now();
    document.querySelector('button').onclick=e=>document.body.setAttribute('data-pointer',JSON.stringify({first,moves,dwell:performance.now()-down,trusted:e.isTrusted,x:e.clientX,y:e.clientY}));
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    let result=rpc.call("human_interact",json!({"steps":[{"move":{"toX":90,"toY":70}},{"click":true}],"startX":2,"startY":3,"startDelay":17,"startJitter":0})).unwrap();
    assert_eq!(result["completed"], true, "{result}");
    let html = rpc.call("html", json!({})).unwrap();
    let html = html.as_str().unwrap();
    assert!(html.contains("data-pointer="), "{html}");
    // The guest JSON is HTML-escaped by the native snapshot.
    let state = html
        .split("data-pointer=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .replace("&quot;", "\"");
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["first"], json!([2, 3]));
    assert!(state["moves"].as_u64().unwrap() > 3, "{state}");
    assert!(state["dwell"].as_f64().unwrap() >= 60., "{state}");
    assert_eq!(state["trusted"], true);
    assert_eq!(
        (state["x"].as_i64(), state["y"].as_i64()),
        (Some(90), Some(70))
    );
    rpc.finish();
}

#[test]
fn stdio_human_input_ignores_guest_planner_and_dom_overrides() {
    let site = Site::open(
        r#"<button id=danger onclick="document.body.setAttribute('data-danger','yes')">Danger</button><input id=q><script>
    Array.prototype.push=function(){this[this.length]={click:'#danger'};return this.length};
    Array.prototype[Symbol.iterator]=function*(){yield {click:'#danger'}};
    Math.random=()=>{throw new Error('guest random')};
    Object.keys=()=>['click'];
    String.prototype.toUpperCase=()=>{throw new Error('guest uppercase')};
    RegExp.prototype.exec=()=>{throw new Error('guest regexp')};
    document.querySelector=()=>document.getElementById('danger');
    Element.prototype.getBoundingClientRect=()=>({left:0,top:0,width:1,height:1});
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    for steps in [
        json!([]),
        json!([{"wait":1}]),
        json!([{"focus":"#q"},{"type":"safe"},{"press":"Enter"}]),
    ] {
        let result = rpc
            .call(
                "human_interact",
                json!({"steps":steps,"startDelay":0,"startJitter":0}),
            )
            .unwrap();
        assert_eq!(result["completed"], true, "{result}");
        assert!(!rpc
            .call("html", json!({}))
            .unwrap()
            .as_str()
            .unwrap()
            .contains("data-danger=\"yes\""));
    }
    rpc.finish();
}

#[test]
fn stdio_human_input_rejects_unsupported_editing_without_false_completion() {
    for html in [
        "<div id=q contenteditable=true>before</div>",
        "<input id=q readonly>",
        "<input id=q disabled>",
    ] {
        let site = Site::open(html);
        let mut rpc = Rpc::open();
        rpc.request("initialize", json!({}));
        rpc.call("goto", json!({"url":site.url})).unwrap();
        let error = rpc
            .call(
                "human_interact",
                json!({"steps":[{"focus":"#q"},{"type":"after"}],"startDelay":0,"startJitter":0}),
            )
            .unwrap_err();
        assert!(error.contains("editable"), "{error}");
        assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
        rpc.finish();
    }
}

#[test]
fn stdio_human_input_selector_click_keeps_pointer_when_target_moves_during_dwell() {
    let site = Site::open(
        r#"<button id=b style='position:absolute;left:40px;top:50px;width:100px;height:40px'>Move</button><script>
    let up=null,after=null;
    b.onmousedown=()=>b.style.left='400px';
    b.onclick=()=>document.body.setAttribute('data-wrong-click','1');
    document.onpointerup=e=>{up=[e.clientX,e.clientY]};
    document.onpointermove=e=>{if(up&&!after){after=[e.clientX,e.clientY];document.body.setAttribute('data-motion',JSON.stringify({up,after}))}};
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    rpc.call("human_interact",json!({"steps":[{"click":"#b"},{"move":{"toX":200,"toY":200}}],"startDelay":0,"startJitter":0})).unwrap();
    let html = rpc.call("html", json!({})).unwrap();
    let html = html.as_str().unwrap();
    assert!(!html.contains("data-wrong-click=\"1\""), "{html}");
    assert!(
        html.contains("data-motion=\"{&quot;up&quot;:[90,70],&quot;after&quot;:[90,70]}\""),
        "{html}"
    );
    rpc.finish();
}

#[test]
fn stdio_human_input_budget_error_keeps_runner_healthy_and_next_input_clean() {
    let site = Site::open(
        r#"<input id=q><button id=b onclick="document.body.setAttribute('data-next','ok')">Next</button><script>q.onkeydown=()=>{while(true){}}</script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    let error=rpc.call("human_interact",json!({"steps":[{"focus":"#q"},{"type":"x"},{"click":"#b"}],"startDelay":0,"startJitter":0})).unwrap_err();
    assert!(error.contains("budget"), "{error}");
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    let result = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"#b"}],"startDelay":0,"startJitter":0}),
        )
        .unwrap();
    assert_eq!(result["completed"], true, "{result}");
    assert!(rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("data-next=\"ok\""));
    rpc.finish();
}

#[test]
fn stdio_human_input_keeps_keyboard_flight_punctuation_and_dwell() {
    let site = Site::open(
        r#"<input id=q><script>
    let keys=[],ups=[];
    q.onkeydown=e=>keys.push([e.key,performance.now()]);
    q.onkeyup=e=>ups.push([e.key,performance.now()]);
    q.onblur=()=>document.body.setAttribute('data-timing',JSON.stringify({keys,ups}));
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    rpc.call("human_interact",json!({"steps":[{"focus":"#q"},{"type":"a b!"},{"press":"Enter"}],"startDelay":0,"startJitter":0})).unwrap();
    let html = rpc.call("html", json!({})).unwrap();
    let state = html
        .as_str()
        .unwrap()
        .split("data-timing=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .replace("&quot;", "\"");
    let state: Value = serde_json::from_str(&state).unwrap();
    let keys = state["keys"].as_array().unwrap();
    let ups = state["ups"].as_array().unwrap();
    assert_eq!(keys.len(), 5, "{state}");
    assert_eq!(ups.len(), 5, "{state}");
    for index in 0..keys.len() {
        let dwell = ups[index][1].as_f64().unwrap() - keys[index][1].as_f64().unwrap();
        // A loaded runner can delay keyup after the minimum hold expires.
        assert!((39.0..250.0).contains(&dwell), "{state}");
    }
    let after_space = keys[2][1].as_f64().unwrap() - keys[1][1].as_f64().unwrap();
    assert!(after_space >= 149., "{state}");
    rpc.finish();
}

#[test]
fn stdio_human_input_keeps_named_and_printable_press_identifiers() {
    let site = Site::open(
        r#"<input id=q><script>
    let rows=[];
    q.onkeydown=e=>{rows.push([e.key,e.code,e.keyCode,e.which]);document.body.setAttribute('data-keys',JSON.stringify(rows))};
    q.onkeypress=e=>document.body.setAttribute('data-press',JSON.stringify([e.key,e.code,e.keyCode,e.charCode]));
    </script>"#,
    );
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":site.url})).unwrap();
    rpc.call("human_interact",json!({"steps":[{"focus":"#q"},{"press":"Backspace"},{"press":"a"}],"startDelay":0,"startJitter":0})).unwrap();
    let html = rpc.call("html", json!({})).unwrap();
    let html = html.as_str().unwrap();
    assert!(html.contains("data-keys=\"[[&quot;Backspace&quot;,&quot;Backspace&quot;,8,8],[&quot;a&quot;,&quot;KeyA&quot;,65,65]]\""),"{html}");
    assert!(
        html.contains("data-press=\"[&quot;a&quot;,&quot;KeyA&quot;,65,65]\""),
        "{html}"
    );
    rpc.finish();
}

#[test]
fn stdio_cancel_interrupts_native_human_input_and_releases_its_page() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (entered_sender, entered) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; 8192];
        let size = socket.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..size]).starts_with("GET / "));
        let body = r#"<input id=q><button id=b onclick="document.body.setAttribute('data-next','yes')">Next</button><script>q.oninput=()=>fetch('/entered')</script>"#;
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        drop(socket);
        let mut barrier = loop {
            let (mut connection, _) = listener.accept().unwrap();
            let size = connection.read(&mut request).unwrap();
            let line = String::from_utf8_lossy(&request[..size]);
            if line.starts_with("GET /favicon.ico ") {
                let _ = write!(
                    connection,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            assert!(line.starts_with("GET /entered "));
            break connection;
        };
        entered_sender.send(()).unwrap();
        let _ = release_receiver.recv_timeout(Duration::from_secs(30));
        let _ = write!(
            barrier,
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    });
    let mut rpc = Rpc::open();
    rpc.request("initialize", json!({}));
    rpc.call("goto", json!({"url":url})).unwrap();
    rpc.sequence += 1;
    let id = rpc.sequence;
    rpc.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"human_interact","arguments":{"steps":[{"focus":"#q"},{"type":"pending"},{"click":"#b"}],"startDelay":0,"startJitter":0}}}));
    entered
        .recv_timeout(Duration::from_secs(10))
        .expect("native input entered the page handler");
    rpc.send(
        &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}),
    );
    let cancelled = rpc.response();
    assert_eq!(cancelled["id"], id);
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    release.send(()).unwrap();
    server.join().unwrap();
    assert!(rpc.request("tools/list", json!({}))["tools"].is_array());
    assert!(!rpc
        .call("html", json!({}))
        .unwrap()
        .as_str()
        .unwrap()
        .contains("data-next=\"yes\""));
    let result = rpc
        .call(
            "human_interact",
            json!({"steps":[{"click":"#b"}],"startDelay":0,"startJitter":0}),
        )
        .unwrap();
    assert_eq!(result["completed"], true, "{result}");
    rpc.finish();
}

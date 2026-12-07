//! Persistent native mouse/drag acceptance through the real JSON-RPC binary (#539).
//!
//! Proves the retained owner keeps one trusted pointer device across separate
//! stdio calls: a move in one call, then an independent down/up, acts at the
//! retained cursor; a mixed batch and a native HTML5 drag run against the same
//! live heap; and an invalid request dispatches no input before EOF frees the
//! actor. Deterministic and offline: an inline app records its own trusted events.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const APP: &str = "<div id=src draggable=true style='position:absolute;left:0;top:0;width:150px;height:150px'></div><div id=dst style='position:absolute;left:200px;top:0;width:150px;height:150px'></div><script>window.events=[];for(const t of['pointermove','pointerdown','pointerup','wheel'])document.addEventListener(t,e=>events.push([t,Math.round(e.clientX),Math.round(e.clientY),e.buttons,e.isTrusted]),{passive:true});window.drops=[];dst.addEventListener('dragover',e=>e.preventDefault());dst.addEventListener('drop',e=>drops.push(e.dataTransfer.getData('text/plain')))</script>";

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
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.child.stdin.as_mut().unwrap().flush().unwrap();
        let line = self
            .responses
            .recv_timeout(Duration::from_secs(60))
            .expect("stdio response deadline");
        let response: Value = serde_json::from_str(&line).expect(&line);
        assert_eq!(response["id"], self.sequence);
        response["result"].clone()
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
    fn eval(&mut self, script: &str) -> Value {
        self.call("evaluate", json!({ "script": script })).unwrap()
    }
    fn finish(mut self) {
        self.child.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(5);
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

fn find<'a>(events: &'a Value, kind: &str) -> &'a Value {
    events
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry[0] == kind)
        .unwrap_or_else(|| panic!("missing {kind} event"))
}

#[test]
fn native_mouse_tools_persist_cursor_and_drive_the_live_app() {
    let mut rpc = Rpc::open();
    let initialized = rpc.request(
        "initialize",
        json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"mouse-test","version":"1"}}),
    );
    assert!(initialized["capabilities"]["tools"].is_object());

    // Schema discovery: the three typed tools are registered with strict shapes.
    let listing = rpc.request("tools/list", json!({}));
    let tools = listing["tools"].as_array().unwrap();
    let schema = |name: &str| {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("missing {name}"))["inputSchema"]
            .clone()
    };
    assert_eq!(schema("mouse")["required"], json!(["action"]));
    assert_eq!(schema("mouse")["additionalProperties"], false);
    assert_eq!(schema("mouse_actions")["required"], json!(["actions"]));
    assert_eq!(schema("drag")["required"], json!(["source"]));

    rpc.call("create_page", json!({ "html": APP })).unwrap();

    // Separate calls retain the cursor: a move in one call, then an independent
    // down and up, press at the retained (40,40) with trusted events.
    rpc.call("mouse", json!({"action":"move","x":40,"y":40}))
        .unwrap();
    rpc.call("mouse", json!({"action":"down"})).unwrap();
    rpc.call("mouse", json!({"action":"up"})).unwrap();
    let events = rpc.eval("window.events");
    let down = find(&events, "pointerdown");
    assert_eq!(down[1], 40, "cursor x retained across calls: {events}");
    assert_eq!(down[2], 40, "cursor y retained across calls: {events}");
    assert_eq!(down[3], 1, "left button held on down");
    assert_eq!(down[4], true, "trusted native event");
    assert_eq!(find(&events, "pointerup")[3], 0, "button released on up");

    // A mixed batch is one atomic turn against the same device/heap.
    rpc.call(
        "mouse_actions",
        json!({"actions":[{"action":"move","x":60,"y":60},{"action":"wheel","delta_x":0,"delta_y":50}]}),
    )
    .unwrap();
    assert_eq!(find(&rpc.eval("window.events"), "wheel")[4], true);

    // Native HTML5 drag moves application data into the drop target.
    rpc.call(
        "drag",
        json!({"source":"#src","destination":"#dst","data":[{"type":"text/plain","value":"dropped"}]}),
    )
    .unwrap();
    assert_eq!(rpc.eval("window.drops"), json!(["dropped"]));

    // An invalid request is rejected before any input: the event log is unchanged.
    let before = rpc.eval("window.events.length");
    assert!(rpc.call("mouse", json!({"action":"move","x":40})).is_err());
    assert!(rpc.call("drag", json!({"destination":"#dst"})).is_err());
    assert_eq!(rpc.eval("window.events.length"), before);

    rpc.finish();
}

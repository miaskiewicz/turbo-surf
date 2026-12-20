//! Direct MCP acceptance for the existing trusted double-click count (#590).
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const APP: &str = "<style>body{margin:0}button{position:absolute;top:0;width:100px;height:80px}#enabled{left:0}#disabled{left:150px}</style><button id=enabled>Enabled</button><button id=disabled disabled>Disabled</button><script>window.events=[];for(const type of ['mousedown','mouseup','click','dblclick'])document.addEventListener(type,e=>events.push([e.type,e.detail,e.isTrusted,e.target.id,e.buttons]));</script>";
const CHILD: &str = "<style>body{margin:0}button{width:100px;height:80px}</style><button id=child>Child</button><script>window.events=[];for(const type of ['mousedown','mouseup','click','dblclick'])document.addEventListener(type,e=>events.push([e.type,e.detail,e.isTrusted,e.target.id,e.buttons]));</script>";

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
        let (sender, responses) = mpsc::channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut rpc = Self {
            child,
            responses,
            sequence: 0,
        };
        let result = rpc.request("initialize", json!({}));
        assert!(result["capabilities"]["tools"].is_object());
        rpc
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.sequence += 1;
        let request = json!({"jsonrpc":"2.0","id":self.sequence,"method":method,"params":params});
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.child.stdin.as_mut().unwrap().flush().unwrap();
        let line = self
            .responses
            .recv_timeout(Duration::from_secs(30))
            .expect("MCP response deadline");
        let response: Value = serde_json::from_str(&line).expect(&line);
        assert_eq!(response["id"], self.sequence, "{response}");
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let result = self.request("tools/call", json!({"name":name,"arguments":args}));
        let text = result["content"][0]["text"].as_str().expect("tool text");
        if result["isError"] == true {
            return Err(text.into());
        }
        Ok(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into())))
    }
    fn eval(&mut self, script: &str) -> Value {
        self.call("evaluate", json!({"script":script})).unwrap()
    }
    fn finish(mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "stdio exit: {status}");
                return;
            }
            assert!(
                Instant::now() < deadline,
                "stdio EOF did not retire native owner"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn double_events(id: &str) -> Value {
    json!([
        ["mousedown", 1, true, id, 1],
        ["mouseup", 1, true, id, 0],
        ["click", 1, true, id, 0],
        ["mousedown", 2, true, id, 1],
        ["mouseup", 2, true, id, 0],
        ["click", 2, true, id, 0],
        ["dblclick", 2, true, id, 0]
    ])
}
fn click(x: u32) -> Value {
    json!({"action":"click","x":x,"y":40,"click_count":2})
}

#[test]
fn mcp_double_click_has_two_native_sequences_and_one_trusted_double() {
    let mut rpc = Rpc::open();
    let listing = rpc.request("tools/list", json!({}));
    let mouse = listing["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "mouse")
        .unwrap();
    assert_eq!(
        mouse["inputSchema"]["properties"]["click_count"]["maximum"],
        3
    );
    rpc.call("create_page", json!({"html":APP})).unwrap();
    rpc.call("mouse", click(40)).unwrap();
    assert_eq!(rpc.eval("window.events"), double_events("enabled"));
    rpc.eval("window.events=[];true");
    rpc.call("mouse_actions", json!({"actions":[click(40)]}))
        .unwrap();
    assert_eq!(rpc.eval("window.events"), double_events("enabled"));
    rpc.eval("window.events=[];true");
    rpc.call("mouse", json!({"action":"click","x":40,"y":40}))
        .unwrap();
    assert_eq!(
        rpc.eval("window.events"),
        json!([
            ["mousedown", 1, true, "enabled", 1],
            ["mouseup", 1, true, "enabled", 0],
            ["click", 1, true, "enabled", 0]
        ])
    );
    rpc.finish();
}

#[test]
fn mcp_double_click_rejects_invalid_admission_and_suppresses_disabled_clicks() {
    let mut rpc = Rpc::open();
    let opened = rpc.call("create_page", json!({"html":APP})).unwrap();
    for count in [
        json!(0),
        json!(4),
        json!(-1),
        json!(1.5),
        json!("2"),
        Value::Null,
    ] {
        let mut args = click(40);
        args["click_count"] = count;
        assert!(rpc.call("mouse", args.clone()).is_err(), "accepted {args}");
        assert_eq!(rpc.eval("window.events"), json!([]));
    }
    for (field, value) in [
        ("target", json!("foreign")),
        ("frame", json!("foreign")),
        ("document_generation", json!(999999)),
    ] {
        let mut args = click(40);
        args[field] = value;
        assert!(rpc.call("mouse", args.clone()).is_err(), "accepted {args}");
        assert_eq!(rpc.eval("window.events"), json!([]));
    }
    let mut bad = click(40);
    bad["click_count"] = json!(0);
    assert!(rpc
        .call("mouse_actions", json!({"actions":[click(40),bad]}))
        .is_err());
    assert_eq!(
        rpc.eval("window.events"),
        json!([]),
        "batch must prevalidate before its first click"
    );
    rpc.call("mouse", click(190)).unwrap();
    assert_eq!(
        rpc.eval("events.filter(e=>e[0]==='click'||e[0]==='dblclick')"),
        json!([])
    );
    rpc.eval("window.events=[];true");
    let mut args = click(40);
    args["target"] = opened["target"].clone();
    rpc.call("mouse", args).unwrap();
    assert_eq!(rpc.eval("window.events"), double_events("enabled"));
    rpc.call("close_session", json!({})).unwrap();
    assert!(rpc.call("mouse", click(40)).is_err());
    rpc.finish();
}

#[test]
fn mcp_double_click_routes_child_coordinates_and_rejects_retired_frames() {
    let mut rpc = Rpc::open();
    let html = format!("{APP}<iframe style='position:absolute;left:300px;top:0;width:160px;height:120px;border:0' srcdoc=\"{}\"></iframe>", CHILD.replace('&', "&amp;").replace('"', "&quot;"));
    let opened = rpc
        .call(
            "create_page",
            json!({"url":"https://double.test/","html":html}),
        )
        .unwrap();
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["main"] == false)
        .unwrap()["id"]
        .clone();
    let mut args = click(340);
    args["frame"] = frame.clone();
    rpc.call("mouse", args.clone()).unwrap();
    assert_eq!(
        rpc.eval("document.querySelector('iframe').contentWindow.events"),
        double_events("child")
    );
    assert_eq!(
        rpc.eval("window.events"),
        json!([]),
        "child input leaked into parent"
    );
    rpc.eval("document.querySelector('iframe').remove();true");
    assert!(rpc.call("mouse", args).is_err());
    rpc.call("mouse", click(40)).unwrap();
    assert_eq!(rpc.eval("window.events"), double_events("enabled"));
    rpc.finish();
}

//! #543 acceptance: the `gestures` and `input_profile` tools over the real newline
//! JSON-RPC binary. Proves the strict schemas, a mixed move→click→type→press batch
//! that bootstraps once, session-default profile persistence by Page, per-action
//! overrides and secret-safe errors — all offline on an inline document.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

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
        let mut rpc = Self {
            child,
            responses,
            sequence: 0,
        };
        rpc.request(
            "initialize",
            json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"gest","version":"1"}}),
        );
        rpc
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
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let result = self.request("tools/call", json!({"name":name,"arguments":args}));
        let text = result["content"][0]["text"]
            .as_str()
            .expect("tool text")
            .to_owned();
        if result["isError"] == true {
            return Err(text);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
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

const PAGE: &str = "<body style='margin:0'>\
<button id=b style='position:absolute;left:0;top:0;width:200px;height:50px'>add</button>\
<input id=f style='position:absolute;left:0;top:60px;width:200px;height:30px'>\
<output id=o>0</output>\
<script>window.boots=(window.boots||0)+1;let n=0;b.onclick=()=>{o.textContent=String(++n)};</script>\
</body>";

#[test]
fn tools_list_exposes_strict_gesture_and_profile_schemas() {
    let mut rpc = Rpc::open();
    let tools = rpc.request("tools/list", json!({}));
    let find = |name: &str| {
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} listed"))
            .clone()
    };
    let gestures = find("gestures");
    assert_eq!(gestures["inputSchema"]["additionalProperties"], false);
    let item = &gestures["inputSchema"]["properties"]["actions"]["items"];
    assert_eq!(item["additionalProperties"], false);
    let actions = item["properties"]["action"]["enum"].as_array().unwrap();
    for action in [
        "move_to",
        "click",
        "hover",
        "pointer_drag",
        "wheel",
        "focus",
        "type",
        "key_down",
        "key_up",
        "press",
        "wait",
    ] {
        assert!(actions.contains(&json!(action)), "missing {action}");
    }
    let profile = find("input_profile");
    assert_eq!(
        profile["inputSchema"]["properties"]["operation"]["default"],
        "get"
    );
    let modes = profile["inputSchema"]["properties"]["profile"]["properties"]["mode"]["enum"]
        .as_array()
        .unwrap();
    assert!(modes.contains(&json!("human-v1")) && modes.contains(&json!("direct")));
}

#[test]
fn gestures_and_input_profile_require_a_retained_page_first() {
    let mut rpc = Rpc::open();
    assert!(rpc
        .call("gestures", json!({"actions":[{"action":"wait","ms":0}]}))
        .unwrap_err()
        .contains("create_page first"));
    assert!(rpc
        .call("input_profile", json!({"operation":"get"}))
        .unwrap_err()
        .contains("create_page first"));
}

#[test]
fn input_profile_persists_a_session_default_by_page() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<p>ready</p>"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_profile", json!({})).unwrap()["has_session_default"],
        false
    );
    let set = rpc
        .call(
            "input_profile",
            json!({"operation":"set","profile":{"mode":"direct","overshoot_px":3}}),
        )
        .unwrap();
    assert_eq!(set["has_session_default"], true);
    assert_eq!(set["profile"]["path"], "linear");
    assert_eq!(set["profile"]["overshoot_px"], 3.0);
    // A later, separate call still sees the stored Page default.
    assert_eq!(
        rpc.call("input_profile", json!({"operation":"get"}))
            .unwrap()["profile"]["path"],
        "linear"
    );
    // An invalid set is rejected atomically without disturbing the stored default.
    assert!(rpc
        .call(
            "input_profile",
            json!({"operation":"set","profile":{"curvature":9}})
        )
        .unwrap_err()
        .contains("range"));
    assert_eq!(
        rpc.call("input_profile", json!({"operation":"get"}))
            .unwrap()["profile"]["path"],
        "linear"
    );
    assert_eq!(
        rpc.call("input_profile", json!({"operation":"reset"}))
            .unwrap()["has_session_default"],
        false
    );
}

#[test]
fn gestures_runs_a_mixed_batch_that_bootstraps_once() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":PAGE})).unwrap();
    rpc.call(
        "gestures",
        json!({
            "profile": {"mode":"direct"},
            "actions": [
                {"action":"move_to","x":100,"y":25},
                {"action":"click"},
                {"action":"click","x":100,"y":75},
                {"action":"type","text":"hi"},
                {"action":"press","code":"Enter"}
            ]
        }),
    )
    .unwrap();
    // The button click handler ran exactly once; the input received the typed text.
    assert_eq!(
        rpc.call("text_content", json!({"selector":"#o"})).unwrap(),
        json!(1)
    );
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#f"})).unwrap(),
        json!("hi")
    );
    // One native bootstrap backs the whole batch and the earlier click.
    assert_eq!(
        rpc.call("evaluate", json!({"script":"window.boots"}))
            .unwrap(),
        json!(1)
    );
    assert_eq!(
        rpc.call("evaluate", json!({"script":"document.activeElement.id"}))
            .unwrap(),
        json!("f")
    );
}

#[test]
fn gestures_reject_bad_batches_without_echoing_text() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":PAGE})).unwrap();
    assert!(rpc
        .call("gestures", json!({"actions":[]}))
        .unwrap_err()
        .contains("not be empty"));
    assert!(rpc
        .call("gestures", json!({"actions":[{"action":"spin"}]}))
        .unwrap_err()
        .contains("unknown gesture action"));
    // A per-action human move still respects the viewport bound.
    assert!(rpc
        .call(
            "gestures",
            json!({"actions":[{"action":"move_to","x":999999,"y":1}]})
        )
        .unwrap_err()
        .contains("viewport"));
    // Secret text never appears in a rejection.
    let secret = rpc
        .call(
            "gestures",
            json!({"actions":[{"action":"type","text":"a\u{1f511}b"}]}),
        )
        .unwrap_err();
    assert!(!secret.contains('\u{1f511}'));
}

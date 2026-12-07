//! #543 acceptance: the native `keyboard` tool over the real newline JSON-RPC binary.
//! Proves the strict tools/list schema, persistent cross-call modifier state shared
//! with the mouse/click device, real editing on the focused control, the honest
//! `insert_text` unsupported-capability rejection, and secret-safe errors.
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
            json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"kbd","version":"1"}}),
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

#[test]
fn tools_list_exposes_the_strict_keyboard_schema() {
    let mut rpc = Rpc::open();
    let tools = rpc.request("tools/list", json!({}));
    let keyboard = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "keyboard")
        .expect("keyboard tool listed");
    let schema = &keyboard["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    let actions = schema["properties"]["action"]["enum"].as_array().unwrap();
    for action in ["down", "up", "press", "type", "insert_text"] {
        assert!(actions.contains(&json!(action)), "missing {action}");
    }
    assert_eq!(schema["properties"]["location"]["maximum"], 2);
    assert_eq!(schema["properties"]["hold_ms"]["maximum"], 10000);
    // conditional required: code for edges/press, text for type/insert_text.
    assert!(schema["allOf"].is_array());
    assert_eq!(schema["properties"]["session_name"]["type"], "string");
}

#[test]
fn keyboard_requires_a_retained_page_first() {
    let mut rpc = Rpc::open();
    let error = rpc
        .call("keyboard", json!({"action":"down","code":"KeyA"}))
        .unwrap_err();
    assert!(error.contains("create_page first"), "{error}");
}

#[test]
fn keyboard_holds_modifiers_across_calls_and_edits_the_focused_control() {
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"html":"<input id=f style='position:absolute;left:0;top:0;width:200px;height:30px'>"}),
    )
    .unwrap();
    // Focus the control through the shared pointer device.
    rpc.call("click", json!({"selector":"#f"})).unwrap();

    // Shift held across separate calls makes the next key uppercase.
    rpc.call("keyboard", json!({"action":"down","code":"ShiftLeft"}))
        .unwrap();
    rpc.call("keyboard", json!({"action":"press","code":"KeyA"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#f"})).unwrap(),
        json!("A")
    );

    // Releasing Shift in a later call restores lowercase.
    rpc.call("keyboard", json!({"action":"up","code":"ShiftLeft"}))
        .unwrap();
    rpc.call("keyboard", json!({"action":"press","code":"KeyA"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#f"})).unwrap(),
        json!("Aa")
    );

    // type dispatches real key events with its own temporary Shift per character.
    rpc.call("keyboard", json!({"action":"type","text":"Bc"}))
        .unwrap();
    assert_eq!(
        rpc.call("input_value", json!({"selector":"#f"})).unwrap(),
        json!("AaBc")
    );

    // evaluate sees the same live focus/selection the keyboard device drove.
    assert_eq!(
        rpc.call("evaluate", json!({"script":"document.activeElement.id"}))
            .unwrap(),
        json!("f")
    );
}

#[test]
fn keyboard_rejects_insert_text_and_never_echoes_key_text() {
    let mut rpc = Rpc::open();
    rpc.call("create_page", json!({"html":"<input id=f>"}))
        .unwrap();
    let unsupported = rpc
        .call(
            "keyboard",
            json!({"action":"insert_text","text":"TOPSECRET"}),
        )
        .unwrap_err();
    assert!(unsupported.contains("not an admitted native capability"));
    assert!(!unsupported.contains("TOPSECRET"));

    // An unmappable character rejects by position, never by its character.
    let bad = rpc
        .call("keyboard", json!({"action":"type","text":"a\u{1f600}b"}))
        .unwrap_err();
    assert!(!bad.contains('\u{1f600}'));
    assert!(bad.to_lowercase().contains("position") || bad.contains("character"));
}

//! Real stdio controls must wake the owner, not queue behind its guest entry.
use super::*;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
type Input = BufReader<ReadHalf<DuplexStream>>;
type Output = WriteHalf<DuplexStream>;
const MARKER: &str = "native-opening-entry-reached";

fn tool(id: u64, name: &str, mut args: Value, named: bool) -> Value {
    if named {
        args["session_name"] = "opening-session".into();
    }
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}
async fn send(output: &mut Output, request: Value) {
    write(output, &request).await.unwrap();
}
async fn reply(input: &mut Input) -> Value {
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_secs(5), input.read_line(&mut line))
        .await
        .expect("native control stdio reply timed out")
        .unwrap();
    assert!(n > 0, "stdio ended before requested reply");
    serde_json::from_str(&line).unwrap()
}
fn value(response: &Value) -> Value {
    assert!(response.get("error").is_none(), "{response}");
    assert_ne!(response["result"]["isError"], true, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn failed(response: &Value) {
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], true, "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_lowercase();
    assert!(
        text.contains("cancel") || text.contains("closed") || text.contains("interrupt"),
        "unexpected native failure: {response}"
    );
}
async fn ask(
    output: &mut Output,
    input: &mut Input,
    id: u64,
    name: &str,
    args: Value,
    named: bool,
) -> Value {
    send(output, tool(id, name, args, named)).await;
    let response = reply(input).await;
    assert_eq!(
        response["id"], id,
        "unrelated native operation replied first: {response}"
    );
    response
}
async fn named_setup(output: &mut Output, input: &mut Input, named: bool) {
    send(
        output,
        json!({"jsonrpc":"2.0","id":90000,"method":"tools/list","params":{}}),
    )
    .await;
    let discovery = reply(input).await;
    assert_eq!(discovery["id"], 90000);
    let tools = discovery["result"]["tools"].as_array().unwrap();
    for name in ["opening_state", "close_opening_target", "close_actor"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .expect("new host lifecycle tool missing from discovery");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            tool["inputSchema"]["properties"]["timeout_ms"]["maximum"],
            30000
        );
        if name != "opening_state" {
            assert_eq!(tool["inputSchema"]["required"], json!(["id"]));
        }
    }
    if named {
        value(
            &ask(
                output,
                input,
                0,
                "session_create",
                json!({"name":"opening-session"}),
                false,
            )
            .await,
        );
    }
}
async fn opening(output: &mut Output, input: &mut Input, named: bool) -> Value {
    for id in 10..1010 {
        let response = ask(output, input, id, "opening_state", json!({}), named).await;
        if response["result"]["isError"] != true {
            let state = value(&response);
            assert_eq!(state["phase"], "opening");
            assert_eq!(state["ready"], false);
            assert!(state["id"].as_str().unwrap().starts_with("opening-"));
            return state["id"].clone();
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("opening lifecycle registration never appeared");
}
async fn entered(output: &mut Output, input: &mut Input, named: bool) {
    for id in 2000..3000 {
        let events = value(&ask(output, input, id, "events_read", json!({}), named).await);
        if events["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "console"
                && event["body"]["args"].as_array().is_some_and(|args| {
                    args.iter().any(|arg| {
                        arg["text"]
                            .as_str()
                            .is_some_and(|text| text.contains(MARKER))
                    })
                })
        }) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("authored console marker was never observed; test must not cancel before native entry");
}
async fn closed_replies(
    output: &mut Output,
    input: &mut Input,
    name: &str,
    token: &Value,
    named: bool,
    action: u64,
) {
    send(
        output,
        tool(5000, name, json!({"id":token,"timeout_ms":3000}), named),
    )
    .await;
    let replies = [reply(input).await, reply(input).await];
    let close = replies
        .iter()
        .find(|reply| reply["id"] == 5000)
        .expect("missing close acknowledgement");
    assert_eq!(
        value(close),
        json!({"id":token,"closed":true,"phase":"closed"})
    );
    failed(
        replies
            .iter()
            .find(|reply| reply["id"] == action)
            .expect("missing failed original action"),
    );
    let state = value(&ask(output, input, 5001, "opening_state", json!({}), named).await);
    assert_eq!(state["phase"], "closed");
    assert_eq!(state["id"], *token);
}
async fn reopen(output: &mut Output, input: &mut Input, old: &Value, named: bool) {
    let fresh = value(
        &ask(
            output,
            input,
            6000,
            "create_page",
            json!({"html":"<button id=fresh>Fresh</button>","label":"fresh","timeout_ms":3000}),
            named,
        )
        .await,
    );
    assert!(fresh["target"].is_string());
    let state = value(&ask(output, input, 6001, "opening_state", json!({}), named).await);
    assert_eq!(state["phase"], "ready");
    assert_ne!(state["id"], *old);
    let stale = ask(output, input, 6002, "close_actor", json!({"id":old}), named).await;
    assert_eq!(stale["result"]["isError"], true);
    assert!(stale["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Stale"));
    assert_eq!(
        value(
            &ask(
                output,
                input,
                6003,
                "evaluate",
                json!({"script":"6*7"}),
                named
            )
            .await
        ),
        42
    );
    assert_eq!(
        value(
            &ask(
                output,
                input,
                6004,
                "close_actor",
                json!({"id":state["id"]}),
                named
            )
            .await
        )["closed"],
        true
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_closes_actual_runaway_opening_and_reopens_root_and_named_owners() {
    for named in [false, true] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let (read, output) = tokio::io::split(server);
        let server = serve(BufReader::new(read), output);
        let client = async move {
            let (read, mut output) = tokio::io::split(client);
            let mut input = BufReader::new(read);
            named_setup(&mut output, &mut input, named).await;
            let html = format!("<script>console.log('{MARKER}');while(true){{}}</script>");
            send(
                &mut output,
                tool(
                    1,
                    "create_page",
                    json!({"html":html,"timeout_ms":30000,"initial_hydration_budget_ms":30000}),
                    named,
                ),
            )
            .await;
            let token = opening(&mut output, &mut input, named).await;
            entered(&mut output, &mut input, named).await;
            closed_replies(
                &mut output,
                &mut input,
                "close_opening_target",
                &token,
                named,
                1,
            )
            .await;
            reopen(&mut output, &mut input, &token, named).await;
        };
        let (result, ()) = tokio::join!(server, client);
        result.unwrap();
    }
}
async fn pending_prompt(output: &mut Output, input: &mut Input, named: bool) {
    for id in 100..1100 {
        let pending = value(&ask(output, input, id, "dialog_pending", json!({}), named).await);
        if let Some(dialog) = pending["dialogs"].as_array().unwrap().first() {
            assert_eq!(dialog["type"], "prompt");
            assert_eq!(
                dialog["messageUnits"],
                json!("close waiting prompt".encode_utf16().collect::<Vec<_>>())
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("real prompt never became pending");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_close_actor_releases_real_prompt_and_rejects_stale_root_and_named_tokens() {
    for named in [false, true] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let (read, output) = tokio::io::split(server);
        let server = serve(BufReader::new(read), output);
        let client = async move {
            let (read, mut output) = tokio::io::split(client);
            let mut input = BufReader::new(read);
            named_setup(&mut output, &mut input, named).await;
            value(
                &ask(
                    &mut output,
                    &mut input,
                    1,
                    "create_page",
                    json!({"html":"<button>Prompt</button>","label":"dialogs"}),
                    named,
                )
                .await,
            );
            value(
                &ask(
                    &mut output,
                    &mut input,
                    2,
                    "dialog_configure",
                    json!({"enabled":true}),
                    named,
                )
                .await,
            );
            let ready = value(
                &ask(
                    &mut output,
                    &mut input,
                    3,
                    "opening_state",
                    json!({}),
                    named,
                )
                .await,
            );
            assert_eq!(ready["phase"], "ready");
            send(
                &mut output,
                tool(
                    4,
                    "evaluate",
                    json!({"script":"prompt('close waiting prompt','default')","timeout_ms":30000}),
                    named,
                ),
            )
            .await;
            pending_prompt(&mut output, &mut input, named).await;
            closed_replies(
                &mut output,
                &mut input,
                "close_actor",
                &ready["id"],
                named,
                4,
            )
            .await;
            reopen(&mut output, &mut input, &ready["id"], named).await;
        };
        let (result, ()) = tokio::join!(server, client);
        result.unwrap();
    }
}

use super::*;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

type Input = BufReader<ReadHalf<DuplexStream>>;
type Output = WriteHalf<DuplexStream>;

async fn send(output: &mut Output, request: Value) {
    write(output, &request).await.unwrap();
}

async fn reply(input: &mut Input) -> Value {
    let mut line = String::new();
    let size = tokio::time::timeout(Duration::from_secs(3), input.read_line(&mut line))
        .await
        .expect("stdio response timed out")
        .unwrap();
    assert!(size > 0, "stdio closed before reply");
    serde_json::from_str(&line).unwrap()
}

fn tool(id: u64, name: &str, mut args: Value, named: bool) -> Value {
    if named {
        args["session_name"] = json!("dialog-session");
    }
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}

fn value(response: &Value) -> Value {
    assert_ne!(response["result"]["isError"], true, "{response}");
    assert!(response.get("error").is_none(), "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn setup(output: &mut Output, input: &mut Input, named: bool) {
    if named {
        send(
            output,
            tool(0, "session_create", json!({"name":"dialog-session"}), false),
        )
        .await;
        assert_eq!(reply(input).await["id"], 0);
    }
    send(
        output,
        tool(
            1,
            "create_page",
            json!({"url":"https://dialog.test/","html":"<button>Dialog</button>"}),
            named,
        ),
    )
    .await;
    assert_eq!(reply(input).await["id"], 1);
    send(
        output,
        tool(2, "dialog_configure", json!({"enabled":true}), named),
    )
    .await;
    assert_eq!(value(&reply(input).await), json!({"configured":true}));
}

async fn pending(output: &mut Output, input: &mut Input, named: bool) -> Value {
    for id in 10..110 {
        send(output, tool(id, "dialog_pending", json!({}), named)).await;
        let response = reply(input).await;
        assert_eq!(
            response["id"], id,
            "guest action completed before its dialog was read: {response}"
        );
        if let Some(dialog) = value(&response)["dialogs"].as_array().unwrap().first() {
            return dialog.clone();
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("native pending dialog never reached stdio");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_events_remain_live_while_confirm_is_paused_and_do_not_steal_dialog_control() {
    for named in [false, true] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let (read, write) = tokio::io::split(server);
        let server = serve(BufReader::new(read), write);
        let client = async move {
            let (read, mut output) = tokio::io::split(client);
            let mut input = BufReader::new(read);
            setup(&mut output, &mut input, named).await;
            send(
                &mut output,
                tool(
                    3,
                    "evaluate",
                    json!({"script":"console.warn('before-dialog',7);confirm('native?')"}),
                    named,
                ),
            )
            .await;
            let dialog = pending(&mut output, &mut input, named).await;
            send(&mut output, tool(120, "events_read", json!({}), named)).await;
            let response = reply(&mut input).await;
            assert_eq!(response["id"], 120, "{response}");
            let first = value(&response);
            let events = first["events"].as_array().unwrap();
            assert!(
                events.iter().any(|event| event["kind"] == "console"
                    && event["body"]["args"][0]["text"] == "before-dialog"),
                "{first}"
            );
            assert!(
                events
                    .iter()
                    .any(|event| event["kind"] == "dialog" && event["body"]["id"] == dialog["id"]),
                "{first}"
            );
            let cursor = first["nextCursor"].clone();
            send(
                &mut output,
                tool(121, "events_read", json!({"after":cursor}), named),
            )
            .await;
            assert_eq!(value(&reply(&mut input).await)["events"], json!([]));
            send(&mut output, tool(122, "events_clear", json!({}), named)).await;
            assert_eq!(value(&reply(&mut input).await)["ok"], true);
            send(&mut output, tool(123, "events_read", json!({}), named)).await;
            assert_eq!(value(&reply(&mut input).await)["events"], json!([]));
            send(
                &mut output,
                tool(
                    124,
                    "dialog_respond",
                    json!({"target":dialog["target"],"dialog":dialog["id"],"accepted":true}),
                    named,
                ),
            )
            .await;
            let first = reply(&mut input).await;
            let second = reply(&mut input).await;
            let action = [first, second]
                .into_iter()
                .find(|response| response["id"] == 3)
                .unwrap();
            assert_eq!(value(&action), true);
            send(
                &mut output,
                tool(
                    125,
                    "evaluate",
                    json!({"script":"console.log('after-dialog');true"}),
                    named,
                ),
            )
            .await;
            assert_eq!(reply(&mut input).await["id"], 125);
            send(
                &mut output,
                tool(126, "events_read", json!({"after":cursor}), named),
            )
            .await;
            assert!(value(&reply(&mut input).await)["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["body"]["args"][0]["text"] == "after-dialog"));
            drop(output);
        };
        let (served, ()) = tokio::join!(server, client);
        served.unwrap();
    }
}

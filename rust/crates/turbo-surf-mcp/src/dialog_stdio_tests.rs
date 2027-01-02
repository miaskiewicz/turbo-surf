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
async fn stdio_answers_a_paused_native_prompt_and_named_sessions_without_queue_deadlock() {
    for named in [false, true] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let (server_read, server_write) = tokio::io::split(server);
        let server = serve(BufReader::new(server_read), server_write);
        let client = async move {
            let (read, mut output) = tokio::io::split(client);
            let mut input = BufReader::new(read);
            setup(&mut output, &mut input, named).await;
            send(&mut output,tool(3,"evaluate",json!({"script":"window.dialogRuns=(window.dialogRuns||0)+1;prompt('native?', 'default')"}),named)).await;
            let mut malformed = tool(8, "dialog_pending", json!({}), named);
            malformed["params"]["arguments"] = json!([]);
            send(&mut output, malformed).await;
            assert_eq!(reply(&mut input).await["error"]["code"], -32602);
            let dialog = pending(&mut output, &mut input, named).await;
            assert_eq!(dialog["type"], "prompt");
            assert_eq!(
                dialog["messageUnits"],
                json!("native?".encode_utf16().collect::<Vec<_>>())
            );
            send(&mut output,tool(200,"dialog_respond",json!({"target":dialog["target"],"dialog":dialog["id"],"accepted":true,"prompt_text":"host reply"}),named)).await;
            let first = reply(&mut input).await;
            let second = reply(&mut input).await;
            let responses = [first, second];
            let accepted = responses
                .iter()
                .find(|response| response["id"] == 200)
                .unwrap();
            assert_eq!(value(accepted), json!({"responded":true}));
            let action = responses
                .iter()
                .find(|response| response["id"] == 3)
                .unwrap();
            assert_eq!(action["result"]["content"][0]["text"], "host reply");
            send(
                &mut output,
                tool(
                    201,
                    "dialog_respond",
                    json!({"dialog":dialog["id"],"accepted":false}),
                    named,
                ),
            )
            .await;
            assert_eq!(reply(&mut input).await["result"]["isError"], true);
            send(
                &mut output,
                tool(
                    202,
                    "evaluate",
                    json!({"script":"window.dialogRuns"}),
                    named,
                ),
            )
            .await;
            assert_eq!(value(&reply(&mut input).await), 1);
            let mut notification = tool(203, "dialog_pending", json!({}), named);
            notification.as_object_mut().unwrap().remove("id");
            send(&mut output, notification).await;
            send(
                &mut output,
                json!({"jsonrpc":"2.0","id":204,"method":"ping"}),
            )
            .await;
            assert_eq!(
                reply(&mut input).await["id"],
                204,
                "notification emitted a response"
            );
        };
        let (result, ()) = tokio::join!(server, client);
        result.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_cancellation_releases_the_paused_native_dialog_and_preserves_page() {
    let (client, server) = tokio::io::duplex(128 * 1024);
    let (server_read, server_write) = tokio::io::split(server);
    let server = serve(BufReader::new(server_read), server_write);
    let client = async move {
        let (read, mut output) = tokio::io::split(client);
        let mut input = BufReader::new(read);
        setup(&mut output, &mut input, false).await;
        send(
            &mut output,
            tool(
                3,
                "evaluate",
                json!({"script":"prompt('cancel this')"}),
                false,
            ),
        )
        .await;
        pending(&mut output, &mut input, false).await;
        send(
            &mut output,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}),
        )
        .await;
        let canceled = reply(&mut input).await;
        assert_eq!(canceled["id"], 3);
        assert_eq!(canceled["error"]["code"], -32800);
        for id in 300..400 {
            send(&mut output, tool(id, "dialog_pending", json!({}), false)).await;
            let rows = value(&reply(&mut input).await);
            if rows["dialogs"].as_array().unwrap().is_empty() {
                break;
            }
            assert!(id < 399, "canceled dialog metadata stayed pending");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        send(
            &mut output,
            tool(400, "evaluate", json!({"script":"6*7"}), false),
        )
        .await;
        assert_eq!(value(&reply(&mut input).await), 42);
    };
    let (result, ()) = tokio::join!(server, client);
    result.unwrap();
}

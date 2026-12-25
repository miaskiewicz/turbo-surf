use super::{handle, json, Session};

#[tokio::test]
async fn required_provision_tool_never_returns_plain_tool_result_without_task() {
    for protocol in ["2024-11-05", "2025-11-25"] {
        let mut session = Session::default();
        let initialized = handle(
            &mut session,
            &json!({
                "jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":protocol,"capabilities":{}}
            }),
        )
        .await
        .unwrap();
        assert_eq!(initialized["result"]["protocolVersion"], protocol);
        assert_eq!(
            initialized["result"]["capabilities"].get("tasks").is_some(),
            protocol == "2025-11-25"
        );
        let response = handle(
            &mut session,
            &json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":"provision_browser_sidecar","arguments":{}}
            }),
        )
        .await
        .unwrap();
        assert_eq!(response["id"], 2);
        assert_eq!(response["error"]["code"], -32601, "{protocol}: {response}");
        assert!(
            response.get("result").is_none(),
            "required task failure belongs to the RPC envelope"
        );
        assert!(
            session.background_tasks.access().list(None).unwrap()["tasks"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let ping = handle(&mut session, &json!({"id":3,"method":"ping"}))
            .await
            .unwrap();
        assert_eq!(ping["result"], json!({}));
    }
}

#[tokio::test]
async fn task_guard_keeps_notifications_bad_task_and_ordinary_tool_errors_distinct() {
    let mut session = Session::default();
    handle(
        &mut session,
        &json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
    )
    .await
    .unwrap();
    let notification = handle(
        &mut session,
        &json!({
            "jsonrpc":"2.0","method":"tools/call",
            "params":{"name":"provision_browser_sidecar","arguments":{}}
        }),
    )
    .await;
    assert!(notification.is_none());
    let malformed = handle(
        &mut session,
        &json!({
            "id":2,"method":"tools/call","params":{
                "name":"provision_browser_sidecar","arguments":{},"task":null
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(malformed["error"]["code"], -32602);
    let ordinary = handle(
        &mut session,
        &json!({
            "id":3,"method":"tools/call","params":{"name":"goto","arguments":{}}
        }),
    )
    .await
    .unwrap();
    assert!(ordinary.get("error").is_none());
    assert_eq!(ordinary["result"]["isError"], true);
    assert!(ordinary["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("missing"));
    assert!(
        session.background_tasks.access().list(None).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn task_augmentation_rejects_unnegotiated_and_forbidden_tools_in_rpc() {
    for (protocol, name) in [
        ("2024-11-05", "provision_browser_sidecar"),
        ("2025-11-25", "goto"),
    ] {
        let mut session = Session::default();
        handle(
            &mut session,
            &json!({"id":1,"method":"initialize","params":{"protocolVersion":protocol}}),
        )
        .await
        .unwrap();
        let response = handle(
            &mut session,
            &json!({"id":2,"method":"tools/call","params":{"name":name,"arguments":{},"task":{}}}),
        )
        .await
        .unwrap();
        assert_eq!(
            response["error"]["code"], -32601,
            "{protocol}/{name}: {response}"
        );
        assert!(response.get("result").is_none());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn internal_task_dispatch_guard_rejects_owner_or_tool_without_mutation() {
    for (negotiated, name) in [(false, "provision_browser_sidecar"), (true, "goto")] {
        let mut session = Session {
            task_protocol: negotiated,
            ..Default::default()
        };
        let result = super::tools_call(
            &mut session,
            &json!({
                "name":name,"arguments":{},"task":{}
            }),
        )
        .await;
        assert!(result.unwrap_err().contains("Task support requires"));
        assert!(session.url.is_empty());
        assert!(session.requests.is_empty());
        assert!(
            session.background_tasks.access().list(None).unwrap()["tasks"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn default_or_null_task_ttl_reaches_argument_validation_without_starting_work() {
    let mut session = Session::default();
    handle(
        &mut session,
        &json!({
            "id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}
        }),
    )
    .await
    .unwrap();
    for task in [json!({}), json!({"ttl":null})] {
        let response = handle(&mut session,&json!({
            "id":2,"method":"tools/call","params":{
                "name":"provision_browser_sidecar","arguments":{"channel":"not-a-channel"},"task":task
            }
        })).await.unwrap();
        assert_eq!(response["error"]["code"], -32602, "{response}");
        assert!(response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("channel"));
        assert!(session.url.is_empty());
        assert!(session.requests.is_empty());
        assert!(
            session.background_tasks.access().list(None).unwrap()["tasks"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}

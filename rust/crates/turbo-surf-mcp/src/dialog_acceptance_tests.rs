//! Real MCP dialog behavior for the overlapping #586 exposure contract.
use crate::{call_tool, Session};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn scoped(mut args: Value, named: bool) -> Value {
    if named {
        args["session_name"] = json!("dialog-acceptance");
    }
    args
}

async fn open(named: bool) -> Session {
    let mut session = Session::new();
    if named {
        call_tool(
            &mut session,
            "session_create",
            &json!({"name":"dialog-acceptance"}),
        )
        .await
        .unwrap();
    }
    call_tool(
        &mut session,
        "create_page",
        &scoped(json!({"html":"<p>Dialogs</p>"}), named),
    )
    .await
    .unwrap();
    session
}

struct Case {
    kind: &'static str,
    source: &'static str,
    accepted: bool,
    text: Option<&'static str>,
    expected: Value,
}
fn cases() -> Vec<Case> {
    vec![
        Case {
            kind: "alert",
            source: "alert('msg\\uD800💬');'returned'",
            accepted: true,
            text: None,
            expected: json!("returned"),
        },
        Case {
            kind: "alert",
            source: "alert('msg\\uD800💬');'returned'",
            accepted: false,
            text: None,
            expected: json!("returned"),
        },
        Case {
            kind: "confirm",
            source: "confirm('msg\\uD800💬')",
            accepted: true,
            text: None,
            expected: json!(true),
        },
        Case {
            kind: "confirm",
            source: "confirm('msg\\uD800💬')",
            accepted: false,
            text: None,
            expected: json!(false),
        },
        Case {
            kind: "prompt",
            source: "prompt('msg\\uD800💬','seed')",
            accepted: true,
            text: None,
            expected: json!("seed"),
        },
        Case {
            kind: "prompt",
            source: "prompt('msg\\uD800💬','seed')",
            accepted: true,
            text: Some(""),
            expected: json!(""),
        },
        Case {
            kind: "prompt",
            source: "prompt('msg\\uD800💬','seed')",
            accepted: true,
            text: Some("host💬"),
            expected: json!("host💬"),
        },
        Case {
            kind: "prompt",
            source: "prompt('msg\\uD800💬','seed')",
            accepted: false,
            text: None,
            expected: Value::Null,
        },
    ]
}

async fn answer(access: crate::dialog_tools::DialogAccess, case: &Case, named: bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let dialog = loop {
        let pending = access
            .call("dialog_pending", &scoped(json!({}), named))
            .unwrap();
        if let Some(dialog) = pending["dialogs"].as_array().unwrap().first() {
            break dialog.clone();
        }
        assert!(
            Instant::now() < deadline,
            "real {} did not reach host broker",
            case.kind
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    assert_eq!(dialog["type"], case.kind);
    assert_eq!(
        dialog["messageUnits"],
        json!([109, 115, 103, 0xd800, 0xd83d, 0xdcac])
    );
    let defaults: Vec<u16> = if case.kind == "prompt" {
        "seed".encode_utf16().collect()
    } else {
        vec![]
    };
    assert_eq!(dialog["defaultValueUnits"], json!(defaults));
    let mut response = scoped(
        json!({"target":dialog["target"],"dialog":dialog["id"],"accepted":case.accepted}),
        named,
    );
    if let Some(text) = case.text {
        response["prompt_text"] = json!(text);
    }
    access.call("dialog_respond", &response).unwrap();
    assert!(
        access.call("dialog_respond", &response).is_err(),
        "a native response cannot replay"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_alert_confirm_prompt_types_utf16_replies_and_defaults_reach_root_and_named_mcp() {
    for named in [false, true] {
        let mut session = open(named).await;
        call_tool(
            &mut session,
            "dialog_configure",
            &scoped(json!({"enabled":true}), named),
        )
        .await
        .unwrap();
        for (index, case) in cases().iter().enumerate() {
            let access = session.dialog_access();
            let script = format!(
                "window.acceptanceRuns=(window.acceptanceRuns||0)+1;{}",
                case.source
            );
            let args = scoped(json!({"script":script}), named);
            let operation = call_tool(&mut session, "evaluate", &args);
            let (result, ()) = tokio::join!(operation, answer(access, case, named));
            assert_eq!(
                result.unwrap(),
                case.expected,
                "named={named}, kind={}",
                case.kind
            );
            assert_eq!(
                call_tool(
                    &mut session,
                    "evaluate",
                    &scoped(json!({"script":"window.acceptanceRuns"}), named)
                )
                .await
                .unwrap(),
                index + 1
            );
            assert_eq!(
                call_tool(&mut session, "dialog_pending", &scoped(json!({}), named))
                    .await
                    .unwrap(),
                json!({"dialogs":[]})
            );
        }
        call_tool(&mut session, "close_session", &scoped(json!({}), named))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unhandled_and_disabled_manual_dialogs_use_real_native_default_policy() {
    for named in [false, true] {
        let mut session = open(named).await;
        for enabled in [None, Some(false)] {
            if let Some(enabled) = enabled {
                call_tool(
                    &mut session,
                    "dialog_configure",
                    &scoped(json!({"enabled":enabled}), named),
                )
                .await
                .unwrap();
            }
            let value = call_tool(&mut session,"evaluate",&scoped(json!({"script":"[(alert('quiet'),true),confirm('quiet'),prompt('quiet','seed')]"}),named)).await.unwrap();
            assert_eq!(value, json!([true, false, null]));
            assert_eq!(
                call_tool(&mut session, "dialog_pending", &scoped(json!({}), named))
                    .await
                    .unwrap(),
                json!({"dialogs":[]})
            );
        }
        call_tool(&mut session, "close_session", &scoped(json!({}), named))
            .await
            .unwrap();
    }
}

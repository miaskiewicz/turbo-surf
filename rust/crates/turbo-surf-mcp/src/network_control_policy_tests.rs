//! Policy configuration cannot be silently skipped by busy host controls.
use crate::{network_config, Session};
use serde_json::{json, Value};

const POLICY_KEYS: &[&str] = &[
    "allowedHosts",
    "blockTrackers",
    "trackerHosts",
    "extraTrackerHosts",
    "trackerAllowHosts",
];
const ENTRY_TOOLS: &[&str] = &[
    "network_policy",
    "session_create",
    "session_restore",
    "create_page",
    "goto",
    "load",
    "render",
    "eval_js",
    "crawl",
    "batch",
    "fetch_raw",
    "fetch_json",
    "web_search",
];
fn request(name: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}})
}
fn error_text(reply: &Value) -> &str {
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    reply["result"]["content"][0]["text"].as_str().unwrap()
}
#[test]
fn policy_key_validation_is_typed_presence_based_and_keeps_other_arguments() {
    for name in ENTRY_TOOLS {
        for key in POLICY_KEYS {
            assert!(network_config::validate_tool(name, &json!({(*key):null})).is_ok());
        }
    }
    for name in ["dialog_pending", "events_clear", "opening_state", "unknown"] {
        assert!(network_config::validate_tool(name, &json!({"after":3,"unrelated":true})).is_ok());
        for key in POLICY_KEYS {
            for value in [Value::Null, json!(true), json!(["only.test"])] {
                let error =
                    network_config::validate_tool(name, &json!({(*key):value})).unwrap_err();
                assert!(error.contains("configure network_policy"), "{error}");
            }
        }
    }
}
#[test]
fn schema_fields_only_appear_on_supported_network_entries() {
    let tool = |name| json!({"name":name,"inputSchema":{"type":"object","additionalProperties":false,"properties":{"kept":{"type":"integer"}}}});
    let mut tools: Vec<_> = ENTRY_TOOLS.iter().map(|name| tool(*name)).collect();
    let untouched = [
        tool("dialog_pending"),
        tool("events_clear"),
        tool("opening_state"),
        tool("unknown"),
        tool(""),
        json!({"inputSchema":{"properties":{}}}),
    ];
    tools.extend(untouched.clone());
    network_config::schemas(&mut tools);
    for entry in &tools[..ENTRY_TOOLS.len()] {
        let properties = &entry["inputSchema"]["properties"];
        assert_eq!(properties["kept"]["type"], "integer");
        assert_eq!(entry["inputSchema"]["additionalProperties"], false);
        for key in POLICY_KEYS {
            assert!(properties.get(*key).is_some(), "{entry}");
        }
    }
    assert_eq!(&tools[ENTRY_TOOLS.len()..], &untouched);
}
#[tokio::test(flavor = "current_thread")]
async fn normal_and_three_busy_routes_reject_policy_before_control_side_effects() {
    let mut session = Session::default();
    session.event_hub.record("kept", None, None);
    let before = session.event_hub.response(None);
    let access = session.client_hints.network_conditions().access();
    for key in POLICY_KEYS {
        let args = json!({(*key):if *key=="blockTrackers" {json!(true)}else{json!(["only.test"])}});
        for name in ["dialog_configure", "events_clear", "close_actor"] {
            let error = crate::call_tool(&mut session, name, &args)
                .await
                .unwrap_err();
            assert!(
                error.contains("configure network_policy"),
                "{name}: {error}"
            );
        }
        let replies = [
            session
                .dialog_access()
                .rpc(&request("dialog_configure", args.clone()))
                .unwrap(),
            session
                .event_access()
                .rpc(&request("events_clear", args.clone()))
                .unwrap(),
            session
                .opening_access()
                .rpc(&request("close_actor", args.clone()))
                .await
                .unwrap(),
        ];
        for reply in replies {
            assert!(
                error_text(&reply).contains("configure network_policy"),
                "{reply}"
            );
        }
        assert_eq!(session.event_hub.response(None), before);
        assert!(!access.domain_restricted());
        assert!(!access.tracker_config().enabled);
        assert_eq!(access.blocked_tracker_count(), 0);
    }
    assert!(crate::call_tool(&mut session, "events_clear", &json!({}))
        .await
        .is_ok());
    assert!(session.event_hub.read(None).0.is_empty());
}

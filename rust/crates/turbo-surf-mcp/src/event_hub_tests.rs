use super::*;
#[test]
fn cloned_hub_reads_and_clears_one_monotonic_cursor_without_mutable_session() {
    let hub = EventHub::default();
    let other = hub.clone();
    assert_eq!(hub.read(None).1, 0);
    assert_eq!(hub.response(Some(0))["oldestCursor"], Value::Null);
    hub.record(
        "console",
        Some("page-a".into()),
        Some(json!({"text":"hello"})),
    );
    assert_eq!(other.read(None).0[0].kind, "console");
    assert_eq!(other.response(Some(0))["cursorGap"], false);
    assert_eq!(other.read(Some(1)).0.len(), 0);
    other.clear();
    assert!(hub.read(None).0.is_empty());
    hub.record("pageerror", None, None);
    assert_eq!(hub.response(None)["nextCursor"], 2);
    assert_eq!(hub.response(Some(0))["cursorGap"], true);
}
#[test]
fn count_byte_and_single_row_quotas_are_explicit() {
    let hub = EventHub::default();
    for _ in 0..MAX_EVENTS + 2 {
        hub.record("request", None, None);
    }
    assert_eq!(hub.read(None).0.len(), MAX_EVENTS);
    assert_eq!(hub.response(Some(0))["oldestCursor"], 3);
    hub.clear();
    for _ in 0..700 {
        hub.record("console", None, Some(json!({"text":"a".repeat(16000)})));
    }
    assert!(hub.read(None).0.len() < 700);
    assert!(hub.state().bytes <= MAX_BYTES);
    hub.record(
        &"e".repeat(65),
        Some("t".repeat(1025)),
        Some(json!({"text":"a".repeat(40000)})),
    );
    let rows = hub.read(None).0;
    let last = rows.last().unwrap();
    assert_eq!(last.kind.len(), 64);
    assert_eq!(last.target.as_ref().unwrap().len(), 1024);
    assert_eq!(last.body.as_ref().unwrap()["truncated"], true);
}
#[test]
fn poisoned_hub_remains_readable() {
    let hub = EventHub::default();
    let other = hub.clone();
    let _ = std::thread::spawn(move || {
        let _guard = other.0.lock().unwrap();
        panic!("fixture");
    })
    .join();
    hub.record("pageerror", None, None);
    assert_eq!(hub.read(None).1, 1);
    hub.clear();
}
#[test]
fn access_handles_rpc_validation_and_named_session_isolation() {
    let root = EventHub::default();
    let named = EventHub::default();
    root.record("root", None, None);
    named.record("named", None, None);
    let access = crate::event_access::EventAccess::new(
        root.clone(),
        std::collections::BTreeMap::from([("n".into(), named)]),
    );
    for request in [
        json!({}),
        json!({"id":1,"method":"initialize"}),
        json!({"id":1,"method":"tools/call","params":{"name":"evaluate"}}),
    ] {
        assert!(access.rpc(&request).is_none());
    }
    let call = |name: &str, args: Value| {
        access
            .rpc(&json!({"id":1,"method":"tools/call","params":{"name":name,"arguments":args}}))
            .unwrap()
    };
    for args in [
        json!({"after":-1}),
        json!({"target":"a"}),
        json!({"session_name":1}),
        json!({"session_name":"absent"}),
    ] {
        assert_eq!(call("events_read", args)["result"]["isError"], true);
    }
    assert_eq!(call("events_read", json!([]))["error"]["code"], -32602);
    let response = call("events_read", json!({"session_name":"n"}));
    let body: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["events"][0]["kind"], "named");
    assert!(call("events_read", Value::Null)["result"]["isError"].is_null());
    assert!(access
        .rpc(&json!({"id":1,"method":"tools/call","params":{"name":"events_read"}}))
        .is_some());
    call("events_clear", json!({}));
    assert!(root.read(None).0.is_empty());
}

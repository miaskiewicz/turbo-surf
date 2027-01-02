use super::*;

#[test]
fn layer_stack_schema_and_exact_options_are_discoverable() {
    let schema = schema();
    assert_eq!(schema["name"], "layer_stack");
    assert_eq!(schema["inputSchema"]["additionalProperties"], false);
    let properties = &schema["inputSchema"]["properties"];
    assert_eq!(properties["include_descendant_frames"]["default"], true);
    assert_eq!(properties["max_items"]["maximum"], 10000);
    assert_eq!(properties["max_content_units"]["maximum"], 65536);
    assert_eq!(properties["max_bytes"]["maximum"], 16777216);
    let options = validate(&json!({})).unwrap();
    assert!(options.include_descendant_frames);
    assert_eq!(serde_json::to_value(options).unwrap()["detail"], "geometry");
    for detail in ["structural", "geometry", "content"] {
        let value = validate(&json!({"detail":detail,"include_descendant_frames":false})).unwrap();
        assert!(!value.include_descendant_frames);
        assert_eq!(serde_json::to_value(value).unwrap()["detail"], detail);
    }
    for space in ["frame_viewport", "root_viewport", "root_document"] {
        validate(&json!({"point":{"x":-1.25,"y":0.0,"coordinate_space":space}})).unwrap();
    }
    validate(&json!({"point":{"x":0.0,"y":0.0}})).unwrap();
    validate(
        &json!({"target":"page-1","frame":"frame-1","document_generation":0,
        "session_name":"named","timeout_ms":30000,"ref":"snapshot-ref"}),
    )
    .unwrap();
}

#[test]
fn layer_stack_rejects_unknown_bad_shapes_bounds_and_addresses() {
    for value in [Value::Null, json!([]), json!(false), json!(1), json!("bad")] {
        assert!(validate(&value).unwrap_err().contains("object"));
    }
    for value in [
        json!({"extra":true}),
        json!({"handle":1}),
        json!({"selector":"body"}),
        json!({"detail":"all"}),
        json!({"include_descendant_frames":null}),
        json!({"point":false}),
        json!({"point":{"x":1}}),
        json!({"point":{"x":"1","y":2}}),
        json!({"point":{"x":1,"y":2,"coordinate_space":"screen"}}),
        json!({"point":{"x":1,"y":2,"extra":0}}),
    ] {
        assert!(validate(&value).is_err(), "{value}");
    }
    for field in ["max_items", "max_content_units", "max_bytes"] {
        for value in [
            Value::Null,
            json!(-1),
            json!(1.5),
            json!(false),
            json!("1"),
            json!(16777217u64),
        ] {
            assert!(validate(&json!({field:value})).is_err(), "{field}: {value}");
        }
    }
    for field in ["target", "frame", "ref", "session_name"] {
        for value in [
            Value::Null,
            json!(false),
            json!(1),
            json!(""),
            json!("x".repeat(1025)),
        ] {
            assert!(validate(&json!({field:value})).is_err(), "{field}: {value}");
        }
    }
    for value in [Value::Null, json!(-1), json!(false), json!(1.5), json!("1")] {
        assert!(validate(&json!({"document_generation":value})).is_err());
    }
    for value in [
        Value::Null,
        json!(0),
        json!(30001),
        json!(-1),
        json!(false),
        json!("1"),
    ] {
        assert!(validate(&json!({"timeout_ms":value})).is_err());
    }
    assert!(validate(&json!({"session_name":"x".repeat(129)})).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn layer_stack_requires_native_page_and_never_invents_static_geometry() {
    let mut session = Session::new();
    session.load("https://layer.test/", "<button>Static</button>");
    let error = crate::call_tool(&mut session, "layer_stack", &json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("create_page"), "{error}");
    let error = crate::call_tool(&mut session, "layer_stack", &json!({"bogus":0}))
        .await
        .unwrap_err();
    assert!(error.contains("bogus"), "{error}");
    assert_eq!(
        session.tree().unwrap().query_selector_all("button").len(),
        1
    );
}

#[test]
fn mcp_frame_scopes_join_existing_selectors_without_replacing_physical_ids() {
    let mut capture = json!({"selected_frame_id":"9","frames":[
        {"frame_id":"8","parent_frame_id":null,"document_generation":"1"},
        {"frame_id":"9","parent_frame_id":"8","document_generation":"2"}
    ]});
    decorate_scope(&mut capture, "page-4-7", "page-4-").unwrap();
    assert_eq!(capture["selected_frame_id"], "9");
    assert_eq!(capture["frames"][1]["parent_frame_id"], "8");
    assert_eq!(
        capture["frames"][0]["scope"],
        json!({"target":"page-4-7","frame":"frame-page-4-8","document_generation":1})
    );
    assert_eq!(capture["scope"], capture["frames"][1]["scope"]);
    for mut invalid in [
        json!({}),
        json!({"selected_frame_id":"1"}),
        json!({"selected_frame_id":"1","frames":[]}),
        json!({"selected_frame_id":"1","frames":[{"frame_id":1,"document_generation":"1"}]}),
        json!({"selected_frame_id":"1","frames":[{"frame_id":"1","document_generation":1}]}),
        json!({"selected_frame_id":"1","frames":[{"frame_id":"1","document_generation":"bad"}]}),
    ] {
        assert!(decorate_scope(&mut invalid, "page-1-1", "page-1-").is_err());
    }
}

#[test]
fn final_budget_counts_added_metadata_utf8_and_honors_absolute_deadline() {
    let future = Instant::now() + Duration::from_secs(1);
    let result = json!({"target_ref":"é","scope":{"frame":"frame-page-1-1"}});
    let bytes = result.to_string().len();
    assert_eq!(finish(result.clone(), bytes, future).unwrap(), result);
    assert!(finish(result, bytes - 1, future)
        .unwrap_err()
        .contains("max_bytes"));
    let past = Instant::now() - Duration::from_millis(1);
    assert!(finish(json!({}), 100, past)
        .unwrap_err()
        .contains("timed out"));
    assert!(remaining_args(&json!({}), past)
        .unwrap_err()
        .contains("timed out"));
    let remaining = remaining_args(&json!({"timeout_ms":30000,"frame":"keep"}), future).unwrap();
    assert!(remaining["timeout_ms"].as_u64().unwrap() <= 1000);
    assert_eq!(remaining["frame"], "keep");
}

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retained_layer_stack_joins_locator_refs_and_rejects_removed_or_foreign_nodes() {
    let listed = crate::tools();
    let tools = listed["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .filter(|tool| tool["name"] == "layer_stack")
            .count(),
        1
    );
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://layers.test/","html":"<style>button{width:100px;height:40px}</style><button id=target onclick='window.inputs++'>Target</button><script>window.inputs=0</script>"})).await;
    let refs = call(
        &mut session,
        "get_by",
        json!({"role":"button","name":"Target","exact":true}),
    )
    .await;
    let reference = refs[0]["ref"].as_str().unwrap().to_owned();
    let captured = call(
        &mut session,
        "layer_stack",
        json!({"ref":reference,"detail":"content","point":{"x":10,"y":10}}),
    )
    .await;
    assert_eq!(captured["schema_version"], 1);
    assert_eq!(captured["target_ref"], reference);
    assert!(captured["target_source_id"]
        .as_str()
        .is_some_and(|id| id.parse::<u64>().is_ok()));
    assert_eq!(captured["target_layout_status"], "captured");
    assert!(!captured["target_fragment_ids"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        target_fragments(&captured).unwrap(),
        captured["target_fragment_ids"].as_array().unwrap().clone()
    );
    let scope = &captured["scope"];
    assert!(scope["frame"].as_str().unwrap().starts_with("frame-page-"));
    assert!(scope["target"].as_str().unwrap().starts_with("page-"));
    assert_eq!(
        call(&mut session, "evaluate", json!({"script":"window.inputs"})).await,
        0
    );
    let conflict = crate::call_tool(
        &mut session,
        "layer_stack",
        &json!({"ref":reference,"frame":"frame-foreign"}),
    )
    .await
    .unwrap_err();
    assert!(
        conflict.contains("scope") || conflict.contains("conflict"),
        "{conflict}"
    );
    let budget = crate::call_tool(&mut session, "layer_stack", &json!({"max_bytes":1}))
        .await
        .unwrap_err();
    assert!(
        budget.contains("byte") || budget.contains("max_bytes"),
        "{budget}"
    );
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.getElementById('target').remove();true"}),
    )
    .await;
    let stale = crate::call_tool(&mut session, "layer_stack", &json!({"ref":reference}))
        .await
        .unwrap_err();
    assert!(stale.contains("stale"), "{stale}");
    call(&mut session, "close_session", json!({})).await;
}

fn target_result() -> Value {
    json!({"selected_frame_id":"9","target_source_id":"18446744073709551615",
        "target_fragment_ids":["7","8"],"target_layout_status":"captured",
        "frames":[{"frame_id":"2","layers":{"items":[{"source_id":"18446744073709551615","fragment_id":"wrong-frame"}]}},
            {"frame_id":"9","layers":{"items":[
                {"source_id":"other","fragment_id":"wrong-source"},
                {"source_id":"18446744073709551615","fragment_id":"7"},
                {"source_id":"18446744073709551615","fragment_id":"8"}]}}]})
}

#[test]
fn target_reference_requires_actual_selected_frame_source_and_fragment_join() {
    let mut result = target_result();
    attach_reference(&mut result, &json!("opaque-ref")).unwrap();
    assert_eq!(result["target_fragment_ids"], json!(["7", "8"]));
    assert_eq!(result["target_source_id"], "18446744073709551615");
    assert_eq!(result["target_ref"], "opaque-ref");
    for (pointer, value) in [
        ("/target_source_id", Value::Null),
        ("/target_source_id", json!(false)),
        ("/target_source_id", json!("bad")),
        ("/selected_frame_id", Value::Null),
        ("/selected_frame_id", json!("missing")),
        ("/frames", Value::Null),
        ("/frames/1/layers/items", Value::Null),
        ("/frames/1/layers/items/1/fragment_id", json!(1)),
        ("/target_fragment_ids", json!(["wrong-frame"])),
        ("/target_fragment_ids", Value::Null),
        ("/target_layout_status", json!("no_layout")),
    ] {
        let mut result = target_result();
        *result.pointer_mut(pointer).unwrap() = value;
        assert!(
            attach_reference(&mut result, &json!("opaque-ref")).is_err(),
            "{pointer}"
        );
        assert!(result.get("target_ref").is_none());
    }
    let mut absent = target_result();
    absent["frames"][1]["layers"]["items"] = json!([]);
    absent["target_fragment_ids"] = json!([]);
    absent["target_layout_status"] = json!("no_layout");
    attach_reference(&mut absent, &json!("opaque-ref")).unwrap();
    assert_eq!(absent["target_ref"], "opaque-ref");
}

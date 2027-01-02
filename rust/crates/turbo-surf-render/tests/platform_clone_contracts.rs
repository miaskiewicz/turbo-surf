//! Canonical platform records keep their private clone brands across realms.
use serde_json::{json, Value};

#[tokio::test(flavor = "current_thread")]
async fn platform_records_reject_clone_without_guest_constructor_reads() {
    let source = format!(
        "(async()=>{{{}}})()",
        include_str!("fixtures/platform_clone_contracts.js")
    );
    let raw = turbo_surf_render::eval_async(
        "<!doctype html><body></body>",
        "https://clone.test/",
        &source,
    )
    .await
    .unwrap();
    let value: Value = serde_json::from_str(&raw).unwrap();
    let expected = Value::Array(vec![
        json!({"error":"DataCloneError","dom":true,"hooks":0});
        5
    ]);
    for field in ["main", "changedPrototype", "foreign"] {
        assert_eq!(value[field], expected, "{field}: {value}");
    }
    assert_eq!(value["fake"], json!([true, true, true, true]));
    assert_eq!(value["unexpectedMessages"], 0);
    let expected_worker = Value::Array(vec![
        json!({
            "cloneError":["DataCloneError",true],
            "postError":["DataCloneError",true],"hooks":0
        });
        5
    ]);
    assert_eq!(value["worker"], expected_worker, "{value}");
}

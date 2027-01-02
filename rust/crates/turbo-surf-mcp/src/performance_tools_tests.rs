use super::*;

#[test]
fn limits_and_schema_cover_default_bounds_and_errors() {
    assert!(handles("performance"));
    assert!(!handles("performance_other"));
    assert_eq!(max_resources(&json!({})).unwrap(), 100);
    for limit in [0, 1, 256] {
        assert_eq!(
            max_resources(&json!({"max_resources":limit})).unwrap(),
            limit
        );
    }
    for value in [
        json!(null),
        json!(-1),
        json!(257),
        json!(1.5),
        json!("1"),
        json!(false),
    ] {
        assert!(max_resources(&json!({"max_resources":value})).is_err());
    }
    let mut list = vec![];
    schemas(&mut list);
    assert_eq!(list[0]["name"], "performance");
    assert_eq!(
        list[0]["inputSchema"]["properties"]["max_resources"]["maximum"],
        256
    );
}

#[tokio::test]
async fn performance_requires_retained_page_and_validates_before_dispatch() {
    let mut session = Session::new();
    assert!(run(&mut session, &json!({}))
        .await
        .unwrap_err()
        .contains("create_page"));
    assert!(run(&mut session, &json!({"max_resources":257}))
        .await
        .unwrap_err()
        .contains("max_resources"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_performance_routes_scope_and_rejects_foreign_stale_and_closed_targets() {
    let mut session = Session::new();
    let opened=crate::call_tool(&mut session,"create_page",&json!({"url":"https://performance.test/","html":"<p>Root</p><iframe srcdoc='<p>Child</p>'></iframe>"})).await.unwrap();
    let root = crate::call_tool(&mut session, "performance", &json!({"max_resources":0}))
        .await
        .unwrap();
    assert_eq!(root["scope"]["target"], opened["target"]);
    assert_eq!(
        root["scope"]["document_generation"],
        opened["document_generation"]
    );
    assert_eq!(root["model"], "turbo-surf-observed-v1");
    assert_eq!(root["resources"], json!([]));
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let child = crate::call_tool(&mut session, "performance", &json!({"frame":frame}))
        .await
        .unwrap();
    assert_eq!(child["scope"]["frame"], frame);
    for args in [
        json!({"target":"foreign"}),
        json!({"frame":"foreign"}),
        json!({"document_generation":u64::MAX}),
    ] {
        assert!(crate::call_tool(&mut session, "performance", &args)
            .await
            .is_err());
    }
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    assert!(crate::call_tool(&mut session, "performance", &json!({}))
        .await
        .is_err());
}

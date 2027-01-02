use super::*;
use crate::background_tasks::Registry;
use std::collections::BTreeSet;
use std::time::Duration;

fn rpc(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":7,"method":method,"params":params})
}

fn access(enabled: bool, owners: &[&Registry]) -> TaskAccess {
    TaskAccess {
        enabled,
        owners: owners.iter().map(|owner| owner.access()).collect(),
    }
}

fn start_pending(owner: &Registry) -> String {
    owner
        .start(None, Duration::from_secs(30), |_| async {
            std::future::pending().await
        })
        .unwrap()["task"]["taskId"]
        .as_str()
        .unwrap()
        .into()
}

async fn finished(owner: &Registry, outcome: Result<Value, String>) -> String {
    let id = owner
        .start(
            None,
            Duration::from_secs(1),
            move |_| async move { outcome },
        )
        .unwrap()["task"]["taskId"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = owner.access().result(&id).await.unwrap();
    id
}

fn task_ids(response: &Value) -> Vec<String> {
    response["result"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["taskId"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn unrelated_and_notification_messages_do_not_take_task_route() {
    let owner = Registry::default();
    let controls = access(true, &[&owner]);
    for request in [
        json!({}),
        json!({"id":1}),
        rpc("ping", json!({})),
        json!({"id":1,"method":false}),
        json!({"method":"tasks/list"}),
        json!({"method":"tasks/get","params":{"taskId":"none"}}),
    ] {
        assert!(controls.rpc(&request).await.is_none(), "{request}");
    }
}

#[tokio::test]
async fn no_negotiation_rejects_each_real_task_request() {
    let owner = Registry::default();
    let controls = access(false, &[&owner]);
    for method in ["tasks/get", "tasks/list", "tasks/result", "tasks/cancel"] {
        let response = controls.rpc(&rpc(method, json!({}))).await.unwrap();
        assert_eq!(response["id"], 7);
        assert_eq!(response["error"]["code"], -32601, "{response}");
        assert!(response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("negotiated"));
    }
}

#[tokio::test]
async fn malformed_params_and_ids_are_protocol_errors() {
    let owner = Registry::default();
    let controls = access(true, &[&owner]);
    for params in [Value::Null, json!([]), json!(true), json!("bad")] {
        for method in ["tasks/list", "tasks/get", "tasks/result", "tasks/cancel"] {
            let response = controls.rpc(&rpc(method, params.clone())).await.unwrap();
            assert_eq!(response["error"]["code"], -32602, "{response}");
        }
    }
    for params in [
        json!({}),
        json!({"taskId":false}),
        json!({"taskId":""}),
        json!({"taskId":"unknown"}),
    ] {
        for method in ["tasks/get", "tasks/result", "tasks/cancel"] {
            let response = controls.rpc(&rpc(method, params.clone())).await.unwrap();
            assert_eq!(response["error"]["code"], -32602, "{response}");
        }
    }
    let no_params = json!({"id":2,"method":"tasks/list"});
    assert!(task_ids(&controls.rpc(&no_params).await.unwrap()).is_empty());
}

#[tokio::test]
async fn invalid_cursors_fail_instead_of_silently_skipping_tasks() {
    let owner = Registry::default();
    let _id = start_pending(&owner);
    let controls = access(true, &[&owner]);
    for cursor in [
        Value::Null,
        json!(4),
        json!(false),
        json!(""),
        json!("not-issued"),
        json!("x".repeat(257)),
    ] {
        let response = controls
            .rpc(&rpc("tasks/list", json!({"cursor":cursor})))
            .await
            .unwrap();
        assert_eq!(response["error"]["code"], -32602, "{response}");
    }
}

#[tokio::test]
async fn root_and_named_owners_list_and_route_without_cross_connection_access() {
    let root = Registry::default();
    let named = Registry::default();
    let foreign = Registry::default();
    let a = start_pending(&root);
    let b = start_pending(&named);
    let c = start_pending(&foreign);
    let controls = access(true, &[&root, &named]);
    let response = controls.rpc(&rpc("tasks/list", json!({}))).await.unwrap();
    let ids = task_ids(&response).into_iter().collect::<BTreeSet<_>>();
    assert_eq!(ids, BTreeSet::from([a.clone(), b.clone()]));
    assert!(response["result"].get("nextCursor").is_none());
    for id in [&a, &b] {
        let get = controls
            .rpc(&rpc("tasks/get", json!({"taskId":id})))
            .await
            .unwrap();
        assert_eq!(get["result"]["taskId"], *id);
        assert_eq!(get["result"]["status"], "working");
        assert!(get["result"].get("_meta").is_none());
    }
    for method in ["tasks/get", "tasks/result", "tasks/cancel"] {
        let hidden = controls
            .rpc(&rpc(method, json!({"taskId":c})))
            .await
            .unwrap();
        assert_eq!(hidden["error"]["code"], -32602);
        assert!(!hidden.to_string().contains(&c));
    }
    assert_eq!(foreign.access().get(&c).unwrap()["status"], "working");
}

#[tokio::test]
async fn pagination_merges_over_32_tasks_without_loss_or_duplicates() {
    let root = Registry::default();
    let named = Registry::default();
    let mut expected = BTreeSet::new();
    for owner in [&root, &named] {
        for _ in 0..20 {
            let id = start_pending(owner);
            owner.access().cancel(&id).unwrap();
            expected.insert(id);
        }
    }
    let controls = access(true, &[&named, &root]);
    let first = controls.rpc(&rpc("tasks/list", json!({}))).await.unwrap();
    let first_ids = task_ids(&first);
    assert_eq!(first_ids.len(), 32);
    assert!(first_ids.windows(2).all(|window| window[0] < window[1]));
    let cursor = first["result"]["nextCursor"].as_str().unwrap();
    let second = controls
        .rpc(&rpc("tasks/list", json!({"cursor":cursor})))
        .await
        .unwrap();
    let second_ids = task_ids(&second);
    assert_eq!(second_ids.len(), 8);
    assert!(second["result"].get("nextCursor").is_none());
    assert!(second_ids.iter().all(|id| !first_ids.contains(id)));
    let actual = first_ids
        .into_iter()
        .chain(second_ids)
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, expected);
    let repeat = controls
        .rpc(&rpc("tasks/list", json!({"cursor":cursor})))
        .await
        .unwrap();
    assert_eq!(
        repeat, second,
        "same cursor gives the same retained task page"
    );
}

#[tokio::test]
async fn stale_owner_handles_do_not_hide_other_live_tasks() {
    let root = Registry::default();
    let named = Registry::default();
    let root_id = start_pending(&root);
    let named_id = start_pending(&named);
    let controls = access(true, &[&root, &named]);
    drop(named);
    let listed = controls.rpc(&rpc("tasks/list", json!({}))).await.unwrap();
    assert_eq!(task_ids(&listed), vec![root_id]);
    let gone = controls
        .rpc(&rpc("tasks/get", json!({"taskId":named_id})))
        .await
        .unwrap();
    assert_eq!(gone["error"]["code"], -32602);
    let bad_cursor = controls
        .rpc(&rpc("tasks/list", json!({"cursor":named_id})))
        .await
        .unwrap();
    assert_eq!(bad_cursor["error"]["code"], -32602);
}

#[tokio::test]
async fn waiting_result_allows_busy_get_list_and_cancel_but_not_second_result() {
    let owner = Registry::default();
    let id = start_pending(&owner);
    let controls = access(true, &[&owner]);
    let request = rpc("tasks/result", json!({"taskId":id}));
    let waiting = controls.rpc(&request);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    assert!(controls.busy_rpc(&request).await.is_none());
    let get = controls
        .busy_rpc(&rpc("tasks/get", json!({"taskId":id})))
        .await
        .unwrap();
    assert_eq!(get["result"]["status"], "working");
    let list = controls
        .busy_rpc(&rpc("tasks/list", json!({})))
        .await
        .unwrap();
    assert_eq!(task_ids(&list), vec![id.clone()]);
    let canceled = controls
        .busy_rpc(&rpc("tasks/cancel", json!({"taskId":id})))
        .await
        .unwrap();
    assert_eq!(canceled["result"]["status"], "cancelled");
    let completed = waiting.await.unwrap();
    assert_eq!(completed["result"]["isError"], true);
    assert!(completed["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Task cancelled"));
    assert_eq!(
        completed["result"]["_meta"]["io.modelcontextprotocol/related-task"]["taskId"],
        id
    );
    let again = controls
        .rpc(&rpc("tasks/cancel", json!({"taskId":id})))
        .await
        .unwrap();
    assert_eq!(again["error"]["code"], -32602);
}

#[tokio::test]
async fn success_and_failure_results_pass_through_ordinary_output_framing() {
    let owner = Registry::default();
    let success = finished(&owner, Ok(json!({"version":"159.0.1.2","cached":true}))).await;
    let failed = finished(&owner, Err("archive checksum mismatch".into())).await;
    let controls = access(true, &[&owner]);
    let good = controls
        .rpc(&rpc("tasks/result", json!({"taskId":success})))
        .await
        .unwrap();
    assert!(good["result"]["content"].is_array());
    assert!(
        good["result"].get("version").is_none(),
        "raw payload must not bypass policy"
    );
    assert!(good["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("159.0.1.2"));
    assert_ne!(good["result"]["isError"], true);
    assert_eq!(
        good["result"]["_meta"]["io.modelcontextprotocol/related-task"]["taskId"],
        success
    );
    let bad = controls
        .rpc(&rpc("tasks/result", json!({"taskId":failed})))
        .await
        .unwrap();
    assert_eq!(bad["result"]["isError"], true);
    assert!(bad["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("archive checksum mismatch"));
    assert_eq!(
        bad["result"]["_meta"]["io.modelcontextprotocol/related-task"]["taskId"],
        failed
    );
    let status = controls
        .rpc(&rpc("tasks/get", json!({"taskId":failed})))
        .await
        .unwrap();
    assert_eq!(status["result"]["status"], "failed");
    assert!(
        !status.to_string().contains("checksum mismatch"),
        "failure details stay in policy-filtered result"
    );
}

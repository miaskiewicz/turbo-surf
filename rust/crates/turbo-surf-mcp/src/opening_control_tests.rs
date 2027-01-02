use super::*;
fn registration() -> (Registry, Control, WorkerLease) {
    let registry = Registry::default();
    let (control, lease) = registry.register(None, NetworkEventLog::default()).unwrap();
    (registry, control, lease)
}
#[test]
fn cancel_is_atomic_against_ready_and_active_job_registration() {
    let (_registry, control, lease) = registration();
    let flag = Arc::new(AtomicBool::new(false));
    let job = control.job(flag.clone()).unwrap();
    assert!(control.job(Arc::new(AtomicBool::new(false))).is_err());
    assert_eq!(control.snapshot()["phase"], "opening");
    assert!(control.request_close("foreign", false).is_err());
    assert!(!control.cancel_flag().load(Ordering::Acquire));
    control.request_close(&control.0.id, true).unwrap();
    assert!(flag.load(Ordering::Acquire));
    assert!(control.cancel_flag().load(Ordering::Acquire));
    assert!(*control.cancellation().borrow());
    assert_eq!(control.snapshot()["phase"], "closing");
    assert!(control.mark_ready().is_err());
    assert!(control.job(Arc::new(AtomicBool::new(false))).is_err());
    drop(job);
    drop(lease);
    control.spawn_failed();
    control.join().unwrap();
    assert_eq!(control.snapshot()["phase"], "closed");
    let (_registry, control, lease) = registration();
    control.mark_ready().unwrap();
    assert_eq!(control.snapshot()["phase"], "ready");
    assert!(control.request_close(&control.0.id, true).is_err());
    assert!(!control.cancel_flag().load(Ordering::Acquire));
    control.request_close(&control.0.id, false).unwrap();
    drop(lease);
    control.spawn_failed();
}
#[test]
fn leases_drop_without_losing_new_job_or_reusing_actor_token() {
    let (registry, control, lease) = registration();
    assert!(registry.register(None, NetworkEventLog::default()).is_err());
    assert!(control.join().is_err());
    let flag = Arc::new(AtomicBool::new(false));
    let job = control.job(flag).unwrap();
    drop(job);
    let new = control.job(Arc::new(AtomicBool::new(false))).unwrap();
    let foreign = JobLease {
        control: control.clone(),
        flag: Arc::new(AtomicBool::new(false)),
    };
    drop(foreign);
    assert!(control
        .0
        .state
        .lock()
        .unwrap()
        .job
        .as_ref()
        .and_then(Weak::upgrade)
        .is_some());
    drop(new);
    control.spawn_failed();
    drop(lease);
    let (new, lease) = registry.register(None, NetworkEventLog::default()).unwrap();
    assert_ne!(new.0.id, control.0.id);
    assert!(new.request_close(&control.0.id, false).is_err());
    new.spawn_failed();
    drop(lease);
}
#[test]
fn limits_and_strict_arguments_cover_root_and_named_sessions() {
    let registry = Registry::default();
    assert!(registry.select(&json!({})).is_err());
    assert!(registry.select(&json!({"session_name":false})).is_err());
    assert!(registry.select(&json!({"session_name":""})).is_err());
    for i in 0..LIMIT {
        let (c, l) = registry
            .register(Some(&format!("n{i}")), NetworkEventLog::default())
            .unwrap();
        c.spawn_failed();
        drop(l);
    }
    assert!(registry.register(None, NetworkEventLog::default()).is_err());
    let (c, l) = registry
        .register(Some("n0"), NetworkEventLog::default())
        .unwrap();
    c.spawn_failed();
    drop(l);
    assert!(registry
        .register(Some(""), NetworkEventLog::default())
        .is_err());
    assert!(session_key(Some(&"x".repeat(129))).is_err());
    assert_eq!(validate("opening_state", &json!({})).unwrap(), 5000);
    assert_eq!(
        validate("close_actor", &json!({"timeout_ms":1})).unwrap(),
        1
    );
    for args in [
        json!(null),
        json!({"target":"page-1"}),
        json!({"timeout_ms":0}),
        json!({"timeout_ms":30001}),
        json!({"timeout_ms":false}),
    ] {
        assert!(validate("close_actor", &args).is_err());
    }
    assert!(validate("other", &json!({})).is_err());
    let mut list = vec![];
    schemas(&mut list);
    assert_eq!(list.len(), 3);
    assert!(list[0]["inputSchema"].get("required").is_none());
    assert_eq!(list[1]["inputSchema"]["required"], json!(["id"]));
}
#[tokio::test]
async fn close_waits_for_real_owner_completion_and_joins_once() {
    let (registry, control, lease) = registration();
    let flag = control.cancel_flag();
    let mut cancel = control.cancellation();
    let (done, ready) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        while !flag.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
        done.send(()).unwrap();
        drop(lease);
    });
    control.set_thread(worker).unwrap();
    let result = registry
        .call(
            "close_opening_target",
            &json!({"id":control.0.id,"timeout_ms":1000}),
        )
        .await
        .unwrap();
    assert_eq!(result["closed"], true);
    ready.recv().unwrap();
    assert!(*cancel.borrow_and_update());
    control.join().unwrap();
    let state = registry.call("opening_state", &json!({})).await.unwrap();
    assert_eq!(state["phase"], "closed");
    assert!(registry.call("close_actor", &json!({})).await.is_err());
}
#[tokio::test]
async fn timeout_never_claims_closed_and_late_completion_is_observed() {
    let (registry, control, lease) = registration();
    assert!(registry
        .call("close_actor", &json!({"id":control.0.id,"timeout_ms":1}))
        .await
        .unwrap_err()
        .contains("completion timed out"));
    assert_eq!(control.snapshot()["phase"], "closing");
    control.spawn_failed();
    drop(lease);
    let result = registry
        .call("close_actor", &json!({"id":control.0.id}))
        .await
        .unwrap();
    assert_eq!(result["closed"], true);
}
#[tokio::test]
async fn cloned_access_is_session_scoped_and_rpc_is_strict() {
    let (registry, control, lease) = registration();
    control.spawn_failed();
    drop(lease);
    let access = OpeningAccess {
        root: registry,
        named: BTreeMap::new(),
    };
    assert!(access
        .call("opening_state", &json!({"session_name":"missing"}))
        .await
        .is_err());
    for args in [
        json!(null),
        json!({"session_name":false}),
        json!({"session_name":""}),
    ] {
        assert!(access.call("opening_state", &args).await.is_err());
    }
    assert!(access
        .rpc(&json!({"method":"tools/call","params":{"name":"opening_state"}}))
        .await
        .is_none());
    assert!(access
        .rpc(&json!({"id":1,"method":"other"}))
        .await
        .is_none());
    assert!(access
        .rpc(&json!({"id":1,"method":"tools/call","params":{"name":"other"}}))
        .await
        .is_none());
    let response = access
        .rpc(&json!({"id":2,"method":"tools/call","params":{"name":"opening_state"}}))
        .await
        .unwrap();
    assert_eq!(response["id"], 2);
    assert!(response["result"].get("isError").is_none());
    let error=access.rpc(&json!({"id":3,"method":"tools/call","params":{"name":"close_actor","arguments":{"id":"foreign"}}})).await.unwrap();
    assert_eq!(error["result"]["isError"], true);
}
#[tokio::test]
async fn worker_finished_before_thread_registration_still_requires_join() {
    let (registry, control, lease) = registration();
    drop(lease);
    assert_eq!(control.snapshot()["phase"], "closing");
    assert!(registry
        .call("close_actor", &json!({"id":control.0.id,"timeout_ms":1}))
        .await
        .is_err());
    let marker = Arc::new(AtomicBool::new(false));
    let finished = marker.clone();
    control
        .set_thread(std::thread::spawn(move || {
            finished.store(true, Ordering::Release)
        }))
        .unwrap();
    assert_eq!(
        registry
            .call("close_actor", &json!({"id":control.0.id}))
            .await
            .unwrap()["closed"],
        true
    );
    assert!(marker.load(Ordering::Acquire));
}
#[test]
fn admission_drop_cancels_and_joins_while_disarm_preserves_owner() {
    let (_registry, control, lease) = registration();
    let canceled = control.cancel_flag();
    control
        .set_thread(std::thread::spawn(move || {
            while !canceled.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            drop(lease);
        }))
        .unwrap();
    drop(control.admission());
    assert!(control.0.finished.load(Ordering::Acquire));
    control.join().unwrap();
    let (_registry, control, lease) = registration();
    control.admission().disarm();
    assert!(!control.cancel_flag().load(Ordering::Acquire));
    control
        .set_thread(std::thread::spawn(move || drop(lease)))
        .unwrap();
    control.join().unwrap();
    assert!(control.set_thread(std::thread::spawn(|| {})).is_err());
}
#[tokio::test]
async fn named_access_never_reuses_root_or_other_session_tokens() {
    let (root, root_control, root_lease) = registration();
    root_control.spawn_failed();
    drop(root_lease);
    let (named, named_control, named_lease) = registration();
    named_control.spawn_failed();
    drop(named_lease);
    let access = OpeningAccess {
        root,
        named: BTreeMap::from([("named".into(), named)]),
    };
    let state = access
        .call("opening_state", &json!({"session_name":"named"}))
        .await
        .unwrap();
    assert_eq!(state["id"], named_control.0.id);
    assert!(access
        .call(
            "close_actor",
            &json!({"session_name":"named","id":root_control.0.id})
        )
        .await
        .unwrap_err()
        .contains("foreign"));
    assert_eq!(
        access
            .call(
                "close_actor",
                &json!({"session_name":"named","id":named_control.0.id})
            )
            .await
            .unwrap()["closed"],
        true
    );
}
#[test]
fn panicked_worker_is_joined_and_completed_actor_cannot_publish_again() {
    let (_registry, control, lease) = registration();
    control
        .set_thread(std::thread::spawn(move || {
            drop(lease);
            panic!("fixture worker panic")
        }))
        .unwrap();
    assert!(control.join().unwrap_err().contains("panicked"));
    assert_eq!(control.snapshot()["phase"], "closed");
    assert!(control.mark_ready().is_err());
    control.join().unwrap();
}

#[tokio::test]
async fn rpc_argument_envelopes_match_normal_parser_and_keep_named_isolation() {
    let (root, root_control, lease) = registration();
    root_control.spawn_failed();
    drop(lease);
    let (named, named_control, lease) = registration();
    named_control.spawn_failed();
    drop(lease);
    let access = OpeningAccess {
        root,
        named: BTreeMap::from([("named".into(), named)]),
    };
    let missing =
        json!({"jsonrpc":"2.0","id":71,"method":"tools/call","params":{"name":"opening_state"}});
    let ordinary = access.rpc(&missing).await.unwrap();
    let mut null = missing.clone();
    null["params"]["arguments"] = Value::Null;
    assert_eq!(access.rpc(&null).await.unwrap(), ordinary);
    let root: Value =
        serde_json::from_str(ordinary["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(root["id"], root_control.0.id);
    let mut named = missing.clone();
    named["params"]["arguments"] = json!({"session_name":"named"});
    let reply = access.rpc(&named).await.unwrap();
    let state: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(state["id"], named_control.0.id);
    for malformed in [
        json!([]),
        json!([{"session_name":"named"}]),
        json!(false),
        json!(1),
        json!("named"),
    ] {
        let mut request = missing.clone();
        request["params"]["arguments"] = malformed;
        let reply = access.rpc(&request).await.unwrap();
        assert_eq!(reply["id"], 71);
        assert_eq!(reply["error"]["code"], -32602);
        assert!(reply.get("result").is_none());
    }
    let mut bad_name = missing.clone();
    bad_name["params"]["arguments"] = json!({"session_name":null});
    let reply = access.rpc(&bad_name).await.unwrap();
    assert!(reply.get("error").is_none());
    assert_eq!(reply["result"]["isError"], true);
    let mut foreign = missing;
    foreign["params"]["name"] = "close_actor".into();
    foreign["params"]["arguments"] = json!({"session_name":"named","id":root_control.0.id});
    let reply = access.rpc(&foreign).await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert!(reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("foreign"));
}

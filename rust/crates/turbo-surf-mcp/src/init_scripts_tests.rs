use super::*;

#[test]
fn bounded_registry_changes_are_atomic_ordered_unique_and_not_recycled() {
    let registry = Registry::default();
    let first = registry.add("window.first=1".into(), false).unwrap();
    let id = first.id.clone();
    assert!(registry.scripts().unwrap().is_empty());
    first
        .commit_with(|_| Err("owner rejected".into()))
        .unwrap_err();
    assert!(registry.scripts().unwrap().is_empty());
    let first = registry.add("window.first=1".into(), false).unwrap();
    let stale = registry.add("window.stale=1".into(), true).unwrap();
    first.commit_with(|_| Ok(())).unwrap();
    assert!(stale
        .commit_with(|_| Ok(()))
        .unwrap_err()
        .contains("changed"));
    assert_eq!(registry.scripts().unwrap()[0].id, id);
    let change = registry.add("window.second=2".into(), true).unwrap();
    let second = change.id.clone();
    change.commit_with(|_| Ok(())).unwrap();
    assert_ne!(id, second);
    assert!(registry.scripts().unwrap()[1].all_frames);
    assert!(Registry::default().remove(&id).is_err());
    registry
        .remove(&id)
        .unwrap()
        .commit_with(|_| Ok(()))
        .unwrap();
    assert_eq!(registry.scripts().unwrap()[0].id, second);
    assert!(registry.remove(&id).is_err());
    assert!(registry.add("x".repeat(32769), false).is_err());
    let full = Registry::default();
    for _ in 0..4 {
        full.add(";".repeat(32768), false)
            .unwrap()
            .commit_with(|_| Ok(()))
            .unwrap();
    }
    assert!(full.add(";".into(), false).is_err());
    let full = Registry::default();
    for _ in 0..32 {
        full.add(";".into(), false)
            .unwrap()
            .commit_with(|_| Ok(()))
            .unwrap();
    }
    assert!(full.add(";".into(), false).is_err());
    let exhausted = Registry::default();
    exhausted.0.lock().unwrap().next = u64::MAX;
    assert!(exhausted.add(";".into(), false).is_err());
    exhausted.0.lock().unwrap().next = 0;
    exhausted.0.lock().unwrap().revision = u64::MAX;
    assert!(exhausted.add(";".into(), false).is_err());
}

#[test]
fn inline_and_explicit_file_sources_fail_closed_at_the_byte_boundary() {
    for args in [
        json!({}),
        json!({"script":null}),
        json!({"path":""}),
        json!({"path":"x","script":"y"}),
        json!({"path":false}),
    ] {
        assert!(source(&args).is_err());
    }
    assert_eq!(
        source(&json!({"script":"window.seed=1"})).unwrap(),
        "window.seed=1"
    );
    assert!(!flag(&json!({})).unwrap());
    assert!(flag(&json!({"all_frames":true})).unwrap());
    assert!(flag(&json!({"all_frames":null})).is_err());
    let path = std::env::temp_dir().join(format!(
        "surf-init-{}-{}.js",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    assert!(source(&json!({"path":path})).is_err());
    std::fs::write(&path, b"window.seed=1").unwrap();
    assert_eq!(source(&json!({"path":path})).unwrap(), "window.seed=1");
    std::fs::write(&path, [255]).unwrap();
    assert!(source(&json!({"path":path})).is_err());
    std::fs::write(&path, vec![0; 32769]).unwrap();
    assert!(source(&json!({"path":path})).is_err());
    std::fs::remove_file(&path).unwrap();
    assert!(source(&json!({"path":std::env::temp_dir()})).is_err());
    assert!(source(&json!({"path":"x".repeat(8193)})).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tools_validate_before_commit_and_keep_session_isolation() {
    let mut session = Session::new();
    assert!(handles("init_script_add"));
    assert!(!handles("init_script"));
    assert!(
        run(&mut session, "init_script_add", &json!({"script":"let =;"}))
            .await
            .is_err()
    );
    assert_eq!(
        run(&mut session, "init_scripts_list", &json!({}))
            .await
            .unwrap()["scripts"],
        json!([])
    );
    assert!(run(
        &mut session,
        "init_scripts_list",
        &json!({"target":"foreign"})
    )
    .await
    .is_err());
    assert!(run(&mut session, "init_script_remove", &json!({}))
        .await
        .is_err());
    let added = run(
        &mut session,
        "init_script_add",
        &json!({"script":"window.seed=1"}),
    )
    .await
    .unwrap();
    assert_eq!(
        run(&mut session, "init_scripts_list", &json!({}))
            .await
            .unwrap()["scripts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut other = Session::new();
    assert!(
        run(&mut other, "init_script_remove", &json!({"id":added["id"]}))
            .await
            .is_err()
    );
    run(
        &mut session,
        "init_script_remove",
        &json!({"id":added["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        run(&mut session, "init_scripts_list", &json!({}))
            .await
            .unwrap()["scripts"],
        json!([])
    );
    let mut list = vec![];
    schemas(&mut list);
    assert_eq!(list.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_hooks_precede_page_code_preserve_global_lexicals_and_scope_real_frames() {
    let mut session = Session::new();
    let added = crate::call_tool(
        &mut session,
        "init_script_add",
        &json!({"script":"let initToken=7;window.seed='before';","all_frames":true}),
    )
    .await
    .unwrap();
    let opened=crate::call_tool(&mut session,"create_page",&json!({"url":"https://init.test/","html":"<script>window.observed=[seed,initToken]</script><iframe srcdoc=\"<script>window.observed=[seed,initToken]</script>\"></iframe>"})).await.unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"window.observed"})
        )
        .await
        .unwrap(),
        json!(["before", 7])
    );
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"frame":frame,"script":"window.observed"})
        )
        .await
        .unwrap(),
        json!(["before", 7])
    );
    crate::call_tool(
        &mut session,
        "init_script_add",
        &json!({"script":"window.mainOnly=3"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"typeof window.mainOnly"})
        )
        .await
        .unwrap(),
        json!("undefined")
    );
    crate::call_tool(&mut session,"evaluate",&json!({"script":"window.pop=window.open('about:blank');window.popupSeed=pop.seed;window.popupMain=pop.mainOnly;true"})).await.unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"[popupSeed,popupMain]"})
        )
        .await
        .unwrap(),
        json!(["before", 3])
    );
    crate::call_tool(&mut session,"evaluate",&json!({"script":"window.extraFrame=document.createElement('iframe');extraFrame.srcdoc='<script>window.childInit=[seed,typeof mainOnly]</script>';document.body.append(extraFrame);true"})).await.unwrap();
    crate::call_tool(
        &mut session,
        "wait_for_function",
        &json!({"expr":"!!extraFrame.contentWindow.childInit"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"extraFrame.contentWindow.childInit"})
        )
        .await
        .unwrap(),
        json!(["before", "undefined"])
    );
    crate::call_tool(
        &mut session,
        "init_script_remove",
        &json!({"id":added["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"[seed,initToken]"})
        )
        .await
        .unwrap(),
        json!(["before", 7])
    );
    crate::call_tool(&mut session,"evaluate",&json!({"script":"window.nextPop=window.open('about:blank');window.nextResult=[typeof nextPop.seed,nextPop.mainOnly];true"})).await.unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"window.nextResult"})
        )
        .await
        .unwrap(),
        json!(["undefined", 3])
    );
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_localhost_navigation_replays_hooks_and_removal_stops_future_replay() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut header = [0; 8192];
            let mut received = 0;
            while received < header.len() {
                let count = socket.read(&mut header[received..]).await.unwrap();
                if count == 0 {
                    break;
                }
                received += count;
                if header[..received]
                    .windows(4)
                    .any(|part| part == b"\r\n\r\n")
                {
                    break;
                }
            }
            assert!(header[..received]
                .windows(4)
                .any(|part| part == b"\r\n\r\n"));
            let html="<script>window.atLoad=[typeof seed==='undefined'?'absent':seed,typeof initToken==='undefined'?'absent':initToken]</script>";
            let response=format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{}",html.len(),html);
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let mut session = Session::new();
    let hook = crate::call_tool(
        &mut session,
        "init_script_add",
        &json!({"script":"let initToken=9;window.seed='init';"}),
    )
    .await
    .unwrap();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":base,"html":"<p>First</p>"}),
    )
    .await
    .unwrap();
    let navigated = crate::call_tool(&mut session, "goto", &json!({"url":format!("{base}next")}))
        .await
        .unwrap();
    crate::call_tool(
        &mut session,
        "wait_for_function",
        &json!({"expr":"document.readyState==='complete'&&Array.isArray(window.atLoad)"}),
    )
    .await
    .unwrap();
    let observed = crate::call_tool(&mut session, "evaluate", &json!({"script":"window.atLoad"}))
        .await
        .unwrap();
    let state=crate::call_tool(&mut session,"evaluate",&json!({"script":"[location.href,document.readyState,typeof seed,typeof initToken,typeof atLoad]"})).await.unwrap();
    let diagnostics = crate::call_tool(&mut session, "events_read", &json!({}))
        .await
        .unwrap();
    assert_eq!(
        observed,
        json!(["init", 9]),
        "navigation={navigated}; state={state}; events={diagnostics}"
    );
    crate::call_tool(
        &mut session,
        "init_script_remove",
        &json!({"id":hook["id"]}),
    )
    .await
    .unwrap();
    crate::call_tool(&mut session, "goto", &json!({"url":format!("{base}last")}))
        .await
        .unwrap();
    crate::call_tool(
        &mut session,
        "wait_for_function",
        &json!({"expr":"document.readyState==='complete'&&Array.isArray(window.atLoad)"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "evaluate", &json!({"script":"window.atLoad"}))
            .await
            .unwrap(),
        json!(["absent", "absent"])
    );
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
}

fn invalid_timeouts() -> Vec<Value> {
    vec![
        json!(0),
        json!(30001),
        json!(-1),
        json!(1.5),
        json!("1000"),
        json!(true),
        Value::Null,
    ]
}
async fn reject_timeouts_without_mutation(session: &mut Session, id: &Value) {
    let before = crate::call_tool(session, "init_scripts_list", &json!({}))
        .await
        .unwrap();
    for name in ["init_script_add", "init_script_remove", "init_scripts_list"] {
        for value in invalid_timeouts() {
            let args = json!({"timeout_ms":value,"script":"window.mustNotRun=true","id":id});
            let error = crate::call_tool(session, name, &args).await.unwrap_err();
            assert!(error.contains("timeout_ms"), "{name}: {error}");
        }
    }
    assert_eq!(
        crate::call_tool(session, "init_scripts_list", &json!({}))
            .await
            .unwrap(),
        before
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_admission_is_identical_before_and_after_a_live_owner_exists() {
    assert_eq!(timeout(&json!({})).unwrap(), 5000);
    for value in [1, 5000, 30000] {
        assert_eq!(timeout(&json!({"timeout_ms":value})).unwrap(), value);
    }
    let mut session = Session::new();
    let added = run(
        &mut session,
        "init_script_add",
        &json!({"script":"window.validHook=true","timeout_ms":30000}),
    )
    .await
    .unwrap();
    reject_timeouts_without_mutation(&mut session, &added["id"]).await;
    for value in [1, 30000] {
        assert_eq!(
            run(
                &mut session,
                "init_scripts_list",
                &json!({"timeout_ms":value})
            )
            .await
            .unwrap()["scripts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    crate::call_tool(&mut session, "create_page", &json!({"html":"<p>Ready</p>"}))
        .await
        .unwrap();
    reject_timeouts_without_mutation(&mut session, &added["id"]).await;
    assert_eq!(
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"window.validHook"})
        )
        .await
        .unwrap(),
        json!(true)
    );
    run(
        &mut session,
        "init_script_remove",
        &json!({"id":added["id"],"timeout_ms":30000}),
    )
    .await
    .unwrap();
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    let added = run(
        &mut session,
        "init_script_add",
        &json!({"script":"","timeout_ms":1}),
    )
    .await
    .unwrap();
    run(
        &mut session,
        "init_script_remove",
        &json!({"id":added["id"],"timeout_ms":1}),
    )
    .await
    .unwrap();
}

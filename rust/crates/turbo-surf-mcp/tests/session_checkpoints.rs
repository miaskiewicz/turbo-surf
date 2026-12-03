use base64::Engine;
use serde_json::{json, Value};
use turbo_surf_mcp::{call_tool, Session};

async fn call(root: &mut Session, tool: &str, args: Value) -> Value {
    call_tool(root, tool, &args).await.unwrap()
}

#[tokio::test]
async fn live_state_restore_replaces_only_the_named_owner() {
    let directory =
        std::env::temp_dir().join(format!("surf-live-checkpoints-{}", std::process::id()));
    std::env::set_var("TURBO_SURF_CHECKPOINT_DIR", &directory);
    std::env::set_var(
        "TURBO_SURF_CHECKPOINT_KEY",
        base64::engine::general_purpose::STANDARD.encode([9; 32]),
    );
    let mut root = Session::new();
    call(&mut root, "session_create", json!({"name":"one"})).await;
    call(&mut root, "session_create", json!({"name":"peer"})).await;
    let opened = call(
        &mut root,
        "create_page",
        json!({"session_name":"one","url":"https://one.test/","html":"<body>live</body>"}),
    )
    .await;
    call(&mut root,"create_page",json!({"session_name":"peer","url":"https://one.test/","html":"<body>peer</body><script>window.marker=77</script>"})).await;
    call(&mut root,"eval_js",json!({"session_name":"one","script":"document.cookie='token=latest; Path=/; Secure';localStorage.setItem('saved',String.fromCharCode(55296));window.marker=42;true"})).await;
    let saved = call(
        &mut root,
        "session_checkpoint",
        json!({"name":"one","origins":["https://one.test"]}),
    )
    .await;
    assert!(call_tool(
        &mut root,
        "session_restore",
        &json!({"name":"one","reference":saved["reference"],"origins":["https://other.test"]})
    )
    .await
    .is_err());
    assert_eq!(
        call(
            &mut root,
            "eval_js",
            json!({"session_name":"one","script":"marker"})
        )
        .await,
        json!(42)
    );
    call(&mut root,"eval_js",json!({"session_name":"one","script":"document.cookie='token=changed; Path=/; Secure';localStorage.setItem('saved','changed');true"})).await;
    call(
        &mut root,
        "session_restore",
        json!({"name":"one","reference":saved["reference"],"origins":["https://one.test"]}),
    )
    .await;
    assert!(call_tool(
        &mut root,
        "eval_js",
        &json!({"session_name":"one","target":opened["target"],"script":"marker"})
    )
    .await
    .is_err());
    call(
        &mut root,
        "create_page",
        json!({"session_name":"one","url":"https://one.test/","html":"<body>restored</body>"}),
    )
    .await;
    let restored = call(&mut root,"eval_js",json!({"session_name":"one","script":"({cookie:document.cookie,unit:localStorage.getItem('saved').charCodeAt(0),marker:typeof marker})"})).await;
    assert_eq!(
        restored,
        json!({"cookie":"token=latest","unit":55296,"marker":"undefined"})
    );
    assert_eq!(call(&mut root,"eval_js",json!({"session_name":"peer","script":"({marker,cookie:document.cookie,saved:localStorage.getItem('saved')})"})).await,json!({"marker":77,"cookie":"","saved":null}));
    call(&mut root, "session_delete", json!({"name":"one"})).await;
    assert!(
        call_tool(&mut root, "get_cookies", &json!({"session_name":"one"}))
            .await
            .is_err()
    );
    assert_eq!(
        call(
            &mut root,
            "eval_js",
            json!({"session_name":"peer","script":"marker"})
        )
        .await,
        json!(77)
    );
    call(&mut root, "checkpoint_delete", saved.clone()).await;
    assert!(call_tool(
        &mut root,
        "session_restore",
        &json!({"name":"one","reference":saved["reference"],"origins":["https://one.test"]})
    )
    .await
    .is_err());
    let owners = call(&mut root, "list_targets", json!({"session_name":"peer"})).await;
    let opener = owners["targets"][0]["id"].clone();
    call(
        &mut root,
        "eval_js",
        json!({"session_name":"peer","script":"window.open('about:blank','survivor');true"}),
    )
    .await;
    let owners = call(&mut root, "list_targets", json!({"session_name":"peer"})).await;
    let popup = owners["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != opener)
        .unwrap()["id"]
        .clone();
    call(&mut root,"eval_js",json!({"session_name":"peer","target":popup,"script":"document.cookie='popup=kept; Path=/; Secure';localStorage.setItem('popup','kept');true"})).await;
    call(
        &mut root,
        "close_target",
        json!({"session_name":"peer","id":opener}),
    )
    .await;
    let popup_saved = call(
        &mut root,
        "session_checkpoint",
        json!({"name":"peer","origins":["https://one.test"]}),
    )
    .await;
    call(&mut root,"session_restore",json!({"name":"popup-restored","reference":popup_saved["reference"],"origins":["https://one.test"]})).await;
    call(&mut root,"create_page",json!({"session_name":"popup-restored","url":"https://one.test/","html":"<body>restored popup state</body>"})).await;
    assert_eq!(call(&mut root,"eval_js",json!({"session_name":"popup-restored","script":"({cookie:document.cookie,saved:localStorage.getItem('popup')})"})).await,json!({"cookie":"popup=kept","saved":"kept"}));
    call(&mut root, "checkpoint_delete", popup_saved).await;
    call(
        &mut root,
        "session_delete",
        json!({"name":"popup-restored"}),
    )
    .await;
    call(&mut root, "session_delete", json!({"name":"peer"})).await;
    std::env::remove_var("TURBO_SURF_CHECKPOINT_DIR");
    std::env::remove_var("TURBO_SURF_CHECKPOINT_KEY");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn stdio_eof_drops_named_actor_with_pending_timer() {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_turbo-surf-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("TURBO_SURF_CHECKPOINT_KEY")
        .env_remove("TURBO_SURF_CHECKPOINT_DIR")
        .spawn()
        .unwrap();
    let calls = [
        ("session_create", json!({"name":"live"})),
        (
            "create_page",
            json!({"session_name":"live","url":"https://stdio.test/","html":"<body><script>let owned=41;setInterval(()=>owned++,3600000);window.readOwned=()=>owned</script></body>"}),
        ),
        (
            "eval_js",
            json!({"session_name":"live","script":"readOwned()"}),
        ),
    ];
    {
        let mut input = child.stdin.take().unwrap();
        for (index, (name, args)) in calls.into_iter().enumerate() {
            writeln!(input,"{}",json!({"jsonrpc":"2.0","id":index+1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("stdio server kept running after EOF");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(status.success());
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let responses: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 3, "{output}");
    for (index, response) in responses.iter().enumerate() {
        assert_eq!(response["id"], json!(index + 1));
        assert!(response.get("error").is_none(), "{response}");
        assert_ne!(response["result"]["isError"], json!(true), "{response}");
    }
    let value: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value, json!(41));
}

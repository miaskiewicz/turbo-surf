use super::*;

#[test]
fn strict_actions_bounds_and_unicode_sources_prevalidate_without_coercion() {
    assert!(handles("clipboard"));
    assert!(!handles("clipboards"));
    for args in [
        Value::Null,
        json!([]),
        json!({"action":"get","unexpected":true}),
        json!({"action":"set","text":"valid","selector":"p"}),
        json!({}),
        json!({"action":"paste"}),
        json!({"action":null}),
        json!({"action":"get","text":"extra"}),
        json!({"action":"set"}),
        json!({"action":"set","text":1}),
    ] {
        assert!(source(&args).is_err());
    }
    assert_eq!(
        source(&json!({"action":"get"})).unwrap(),
        "return __tsNs.clipboardAccess('get');"
    );
    for text in ["", "line1\nline2", "quote\"\\", "é🌋"] {
        assert!(source(&json!({"action":"set","text":text}))
            .unwrap()
            .contains(&json!(text).to_string()));
    }
    assert!(source(&json!({"action":"set","text":"x".repeat(65536)})).is_ok());
    assert!(source(&json!({"action":"set","text":"x".repeat(65537)})).is_err());
    assert!(source(&json!({"action":"set","text":"🌋".repeat(32768)})).is_ok());
    assert!(source(&json!({"action":"set","text":"🌋".repeat(32769)})).is_err());
    assert!(source(&json!({"action":"set","text":"x".repeat(262145)})).is_err());
    let mut list = vec![];
    schemas(&mut list);
    assert_eq!(list[0]["name"], "clipboard");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_page_agent_roundtrip_is_shared_and_host_reads_ignore_guest_replacements() {
    let mut session = Session::new();
    assert!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap_err()
            .contains("create_page")
    );
    crate::call_tool(&mut session,"create_page",&json!({"html":"<script>document.onpaste=()=>navigator.clipboard.readText().then(text=>window.pasted=text)</script>"})).await.unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        ""
    );
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"navigator.clipboard.writeText('from page');true"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "from page"
    );
    for text in ["", "line1\nline2", "é🌋"] {
        assert_eq!(
            crate::call_tool(
                &mut session,
                "clipboard",
                &json!({"action":"set","text":text})
            )
            .await
            .unwrap()["text"],
            text
        );
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({"script":"document.dispatchEvent(new Event('paste'));true"}),
        )
        .await
        .unwrap();
        assert_eq!(
            crate::call_tool(&mut session, "evaluate", &json!({"script":"window.pasted"}))
                .await
                .unwrap(),
            json!(text)
        );
    }
    crate::call_tool(&mut session,"evaluate",&json!({"script":"navigator.clipboard.readText=()=>Promise.resolve('forged');navigator.clipboard.writeText=()=>Promise.resolve();String=()=>{throw Error('guest String')};String.prototype={};Object.prototype.toJSON=()=>{throw Error('guest JSON')};true"})).await.unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "clipboard",
            &json!({"action":"set","text":"trusted"})
        )
        .await
        .unwrap()["text"],
        "trusted"
    );
    assert_eq!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "trusted"
    );
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_document_scope_policy_retirement_and_lone_surrogates_reject_honestly() {
    let mut session = Session::new();
    let opened=crate::call_tool(&mut session,"create_page",&json!({"url":"https://clip.test/","html":"<iframe srcdoc='<p>Child</p>'></iframe><iframe allow=\"clipboard-read 'none'; clipboard-write 'none'\" srcdoc='<p>Denied</p>'></iframe>"})).await.unwrap();
    let frames = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["main"] == false)
        .map(|frame| frame["id"].clone())
        .collect::<Vec<_>>();
    crate::call_tool(
        &mut session,
        "clipboard",
        &json!({"action":"set","text":"root"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut session,
            "clipboard",
            &json!({"action":"get","frame":frames[0]})
        )
        .await
        .unwrap()["text"],
        ""
    );
    crate::call_tool(
        &mut session,
        "clipboard",
        &json!({"action":"set","text":"child","frame":frames[0]}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "root"
    );
    for action in ["get", "set"] {
        let mut args = json!({"action":action,"frame":frames[1]});
        if action == "set" {
            args["text"] = json!("denied");
        }
        assert!(crate::call_tool(&mut session, "clipboard", &args)
            .await
            .unwrap_err()
            .contains("Permissions Policy"));
    }
    for (code, expected) in [
        (
            "return __tsNs.clipboardAccess('invalid');",
            "Invalid clipboard action",
        ),
        (
            "return __tsNs.clipboardAccess('set',1);",
            "must be a string",
        ),
        (
            "return __tsNs.clipboardAccess('set','\\ud800');",
            "unpaired",
        ),
        (
            "return __tsNs.clipboardAccess('set','x'.repeat(65537));",
            "65536",
        ),
    ] {
        assert!(session
            .live_command(&json!({}), LiveCommand::Read(code.into()))
            .await
            .unwrap_err()
            .contains(expected));
    }
    assert_eq!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "root"
    );
    for args in [
        json!({"action":"get","target":"foreign"}),
        json!({"action":"get","frame":"foreign"}),
        json!({"action":"get","document_generation":u64::MAX}),
        json!({"action":"get","timeout_ms":0}),
    ] {
        assert!(crate::call_tool(&mut session, "clipboard", &args)
            .await
            .is_err());
    }
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"navigator.clipboard.writeText('\\ud800');true"}),
    )
    .await
    .unwrap();
    assert!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap_err()
            .contains("unpaired")
    );
    crate::call_tool(
        &mut session,
        "clipboard",
        &json!({"action":"set","text":"recovered"}),
    )
    .await
    .unwrap();
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"navigator.clipboard.writeText('\\udc00');true"}),
    )
    .await
    .unwrap();
    assert!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap_err()
            .contains("unpaired")
    );
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"navigator.clipboard.writeText('x'.repeat(65537));true"}),
    )
    .await
    .unwrap();
    assert!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap_err()
            .contains("65536")
    );
    crate::call_tool(
        &mut session,
        "clipboard",
        &json!({"action":"set","text":"bounded recovery"}),
    )
    .await
    .unwrap();
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"document.querySelector('iframe').remove();true"}),
    )
    .await
    .unwrap();
    assert!(crate::call_tool(
        &mut session,
        "clipboard",
        &json!({"action":"get","frame":frames[0]})
    )
    .await
    .is_err());
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    assert!(
        crate::call_tool(&mut session, "clipboard", &json!({"action":"get"}))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_named_session_and_popup_buffers_follow_only_their_real_owner() {
    let mut root = Session::new();
    let opened = crate::call_tool(&mut root, "create_page", &json!({"html":"<p>Root</p>"}))
        .await
        .unwrap();
    crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"action":"set","text":"root"}),
    )
    .await
    .unwrap();
    crate::call_tool(&mut root, "session_create", &json!({"name":"other"}))
        .await
        .unwrap();
    crate::call_tool(
        &mut root,
        "create_page",
        &json!({"session_name":"other","html":"<p>Other</p>"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut root,
            "clipboard",
            &json!({"session_name":"other","action":"get"})
        )
        .await
        .unwrap()["text"],
        ""
    );
    crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"session_name":"other","action":"set","text":"named"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut root, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "root"
    );
    assert!(crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"session_name":"missing","action":"get"})
    )
    .await
    .is_err());
    assert!(crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"session_name":"other","target":opened["target"],"action":"get"})
    )
    .await
    .is_err());
    crate::call_tool(
        &mut root,
        "evaluate",
        &json!({"script":"window.open('about:blank');true"}),
    )
    .await
    .unwrap();
    let targets = crate::call_tool(&mut root, "list_targets", &json!({}))
        .await
        .unwrap();
    let popup = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] != opened["target"])
        .unwrap()["id"]
        .clone();
    assert_eq!(
        crate::call_tool(
            &mut root,
            "clipboard",
            &json!({"target":popup,"action":"get"})
        )
        .await
        .unwrap()["text"],
        ""
    );
    crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"target":popup,"action":"set","text":"popup"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(
            &mut root,
            "clipboard",
            &json!({"target":popup,"action":"get"})
        )
        .await
        .unwrap()["text"],
        "popup"
    );
    assert_eq!(
        crate::call_tool(
            &mut root,
            "clipboard",
            &json!({"session_name":"other","action":"get"})
        )
        .await
        .unwrap()["text"],
        "named"
    );
    assert_eq!(
        crate::call_tool(&mut root, "clipboard", &json!({"action":"get"}))
            .await
            .unwrap()["text"],
        "root"
    );
    crate::call_tool(&mut root, "close_target", &json!({"id":popup}))
        .await
        .unwrap();
    assert!(crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"target":popup,"action":"get"})
    )
    .await
    .is_err());
    crate::call_tool(&mut root, "session_delete", &json!({"name":"other"}))
        .await
        .unwrap();
    assert!(crate::call_tool(
        &mut root,
        "clipboard",
        &json!({"session_name":"other","action":"get"})
    )
    .await
    .is_err());
    crate::call_tool(&mut root, "close_session", &json!({}))
        .await
        .unwrap();
}

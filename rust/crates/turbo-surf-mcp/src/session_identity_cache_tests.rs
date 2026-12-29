//! Equal identity values do not give one named Session another owner's realm.
use super::*;

fn root() -> Session {
    let mut root = Session::new();
    for name in ["first", "second"] {
        let mut session = Session::new();
        session.load(
            "https://equal-profile.test/page",
            "<body>same source</body>",
        );
        root.named_sessions.insert(name.into(), session);
    }
    root
}

async fn evaluate(root: &mut Session, name: &str, script: &str) -> Value {
    call_tool(
        root,
        "eval_js",
        &json!({"session_name":name,"script":script}),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn equal_profile_named_evaluations_keep_same_owner_cache_but_do_not_share_guest_globals() {
    let mut root = root();
    assert_eq!(
        evaluate(
            &mut root,
            "first",
            "globalThis.__ownerSecret='first-private';'written'"
        )
        .await,
        json!("written")
    );
    assert_eq!(
        evaluate(&mut root, "first", "globalThis.__ownerSecret").await,
        json!("first-private")
    );
    assert_eq!(
        evaluate(&mut root, "second", "typeof globalThis.__ownerSecret").await,
        json!("undefined")
    );
    assert_eq!(
        evaluate(
            &mut root,
            "second",
            "globalThis.__ownerSecret='second-private';'written'"
        )
        .await,
        json!("written")
    );
    assert_eq!(
        evaluate(&mut root, "second", "globalThis.__ownerSecret").await,
        json!("second-private")
    );
    assert_eq!(
        evaluate(&mut root, "first", "typeof globalThis.__ownerSecret").await,
        json!("undefined")
    );
    assert!(root.tree.is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn unchanged_identity_preserves_owner_cache_while_changed_identity_replaces_it_atomically() {
    let mut root = root();
    call_tool(
        &mut root,
        "set_fingerprint",
        &json!({"session_name":"first","overrides":{"platform":"FirstOS"}}),
    )
    .await
    .unwrap();
    evaluate(
        &mut root,
        "first",
        "globalThis.__ownerSecret='retained';'written'",
    )
    .await;
    call_tool(
        &mut root,
        "set_fingerprint",
        &json!({"session_name":"first","overrides":{"platform":"FirstOS"}}),
    )
    .await
    .unwrap();
    assert_eq!(
        evaluate(&mut root, "first", "globalThis.__ownerSecret").await,
        json!("retained")
    );
    assert!(call_tool(
        &mut root,
        "set_fingerprint",
        &json!({"session_name":"first","overrides":{"userAgent":42}})
    )
    .await
    .is_err());
    assert_eq!(
        evaluate(&mut root, "first", "globalThis.__ownerSecret").await,
        json!("retained")
    );
    call_tool(
        &mut root,
        "set_fingerprint",
        &json!({"session_name":"first","overrides":{"platform":"ChangedOS"}}),
    )
    .await
    .unwrap();
    assert_eq!(
        evaluate(
            &mut root,
            "first",
            "typeof globalThis.__ownerSecret+':'+navigator.platform"
        )
        .await,
        json!("undefined:ChangedOS")
    );
    call_tool(
        &mut root,
        "set_user_agent",
        &json!({"session_name":"first","value":"ChangedRequestAgent"}),
    )
    .await
    .unwrap();
    assert_eq!(
        evaluate(&mut root, "first", "navigator.userAgent").await,
        json!("ChangedRequestAgent")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn equal_profile_diagnostics_use_fresh_realms_and_do_not_observe_static_eval_guest_globals() {
    let mut root = root();
    let html = "<script>if(typeof globalThis.__ownerSecret==='undefined')navigator.noEvalSecretProof;globalThis.__ownerSecret='diagnostic-private';</script>";
    for session in root.named_sessions.values_mut() {
        session.load("https://equal-profile.test/page", html);
    }
    evaluate(
        &mut root,
        "first",
        "globalThis.__ownerSecret='eval-private';'written'",
    )
    .await;
    for name in ["first", "second", "first"] {
        let report = call_tool(&mut root, "probe", &json!({"session_name":name}))
            .await
            .unwrap();
        assert!(
            report["accesses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["target"] == "navigator" && row["prop"] == "noEvalSecretProof"),
            "{report}"
        );
        assert!(!report.to_string().contains("eval-private"));
        assert_eq!(report["context"]["execution"], "bounded-classic-program");
    }
    assert_eq!(
        evaluate(&mut root, "first", "globalThis.__ownerSecret").await,
        json!("eval-private")
    );
}

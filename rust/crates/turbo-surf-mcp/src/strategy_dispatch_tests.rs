use super::*;

#[tokio::test(flavor = "current_thread")]
async fn strategy_dispatch_preserves_ordinary_tools_and_auto_settings() {
    let mut session = Session::default();
    for name in ["ping", "set_mode"] {
        assert!(call_strategy_tools(&mut session, name, &json!({}))
            .await
            .is_none());
    }
    let result = call_strategy_tools(&mut session, "set_mode", &json!({"mode":"auto"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["pending_navigation"], true);
    assert_eq!(session.mode, "auto");
}

#[tokio::test(flavor = "current_thread")]
async fn strategy_dispatch_rejects_document_addresses_before_network() {
    let mut session = Session::default();
    for name in ["detect_strategy", "mint_cookie"] {
        for field in ["target", "frame", "ref", "document_generation"] {
            let mut args = json!({"url":"http://127.0.0.1:1/"});
            args[field] = json!("untrusted");
            let error = call_strategy_tools(&mut session, name, &args)
                .await
                .unwrap()
                .unwrap_err();
            assert!(error.contains("session-wide"), "{name}/{field}: {error}");
        }
        let error = call_strategy_tools(&mut session, name, &json!({}))
            .await
            .unwrap()
            .unwrap_err();
        assert!(!error.is_empty());
    }
    let error = call_strategy_tools(&mut session, "provision_browser_sidecar", &json!({}))
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.contains("task-augmented"));
}

#[tokio::test(flavor = "current_thread")]
async fn session_control_dispatch_keeps_early_host_routes() {
    let mut session = Session::default();
    assert!(call_session_control(&mut session, "ping", &json!({}))
        .await
        .is_none());
    let listing = call_session_control(&mut session, "session_list", &json!({}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(listing["sessions"], json!([]));
    assert!(listing["encryption"].is_object());
    let dialog = call_session_control(&mut session, "dialog_pending", &json!({}))
        .await
        .unwrap()
        .unwrap_err();
    assert!(dialog.contains("retained"), "{dialog}");
    let opening = call_session_control(&mut session, "opening_state", &json!({}))
        .await
        .unwrap()
        .unwrap_err();
    assert!(!opening.is_empty());
}

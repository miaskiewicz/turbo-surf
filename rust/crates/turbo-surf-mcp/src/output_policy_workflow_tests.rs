//! Embedders also fail closed when process output settings are invalid.
use crate::Session;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn embedded_busy_controls_report_invalid_policy_without_tool_content() {
    const CHILD: &str = "TURBO_SURF_TEST_INVALID_POLICY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let session = Session::default();
        let request = |name| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}});
        for response in [
            session
                .dialog_access()
                .rpc(&request("dialog_pending"))
                .unwrap(),
            session.event_access().rpc(&request("events_read")).unwrap(),
            session
                .opening_access()
                .rpc(&request("opening_state"))
                .await
                .unwrap(),
        ] {
            assert_eq!(response["error"]["code"], -32603, "{response}");
            assert!(response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("TURBO_SURF_MAX_OUTPUT_BYTES"));
            assert!(response.get("result").is_none());
        }
        return;
    }
    let output = tokio::task::spawn_blocking(|| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["output_policy_workflow_tests::embedded_busy_controls_report_invalid_policy_without_tool_content", "--exact", "--test-threads=1"])
            .env(CHILD, "1")
            .env("TURBO_SURF_MAX_OUTPUT_BYTES", "invalid")
            .output().unwrap()
    }).await.unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

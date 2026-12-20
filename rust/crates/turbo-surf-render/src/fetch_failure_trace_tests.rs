use super::*;

#[test]
fn unobserved_headers_keep_owned_response_identity_and_failure_is_not_empty_success() {
    let mut log = NetworkLog::default();
    for (status, unavailable) in [(0, true), (200, false)] {
        let trace = FetchResponseTrace::default();
        append_response_trace(
            &mut log,
            serde_json::json!({"status":status,"bodyBytes":[],"url":"http://localhost/failed"}),
            &trace,
        );
        let rows: serde_json::Value = serde_json::from_str(&log.drain()).unwrap();
        assert_eq!(rows[0]["event"], "response");
        assert!(rows[0]["id"].as_u64().unwrap() > 0);
        assert_eq!(rows[0]["bodyPending"], false);
        assert_eq!(rows[0]["bodyUnavailable"] == true, unavailable);
    }
}

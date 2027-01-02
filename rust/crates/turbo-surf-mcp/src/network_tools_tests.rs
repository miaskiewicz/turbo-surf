use super::*;
fn scope() -> Value {
    json!({"target":"page-a","request_context_id":1,"document_generation":1})
}
fn response(id: u64, bytes: Value) -> Value {
    json!({"event":"response","id":id,"target":"page-a","context":{"frame":{"contextId":1}},"url":"https://network.test/api","status":200,"headers":[["AUTHORIZATION","secret"],["Content-Type","application/octet-stream"]],"bodyBytes":bytes,"bodyIncomplete":false})
}
#[test]
fn bounded_nondestructive_records_scope_credentials_and_body_terminals() {
    let mut capture = Capture::default();
    for event in [
        json!({}),
        json!({"event":"console"}),
        json!({"event":"response"}),
        json!({"event":"response","id":1}),
        json!({"event":"response","id":1,"target":"a"}),
    ] {
        capture.observe(&event);
    }
    capture.observe(&response(7, json!([0, 255, 128])));
    assert_eq!(capture.bytes, 3);
    let list = capture.read(&scope(), &json!({})).unwrap();
    assert_eq!(list["records"][0]["entry"]["headers"][0][1], "<redacted>");
    assert!(list["records"][0]["entry"].get("bodyBytes").is_none());
    assert_eq!(capture.read(&scope(), &json!({})).unwrap(), list);
    assert!(capture
        .lookup(&json!({"target":"foreign","request_context_id":1}), 1)
        .is_err());
    assert!(capture
        .lookup(&json!({"target":"page-a","request_context_id":2}), 1)
        .is_err());
    assert!(capture.lookup(&scope(), 999).is_err());
    assert_eq!(
        capture.lookup(&scope(), 1).unwrap().body.as_deref(),
        Some(&[0, 255, 128][..])
    );
    let mut pending = response(8, json!([]));

    pending["bodyPending"] = true.into();
    pending["request"] = json!({"headers":{"authorization":"secret"},"bodyBytes":[42]});
    capture.observe(&pending);
    assert!(capture.rows[1].body.is_none());
    assert_eq!(
        capture.rows[1].metadata["request"]["headers"]["authorization"],
        "<redacted>"
    );
    assert!(capture.rows[1].metadata["request"]
        .get("bodyBytes")
        .is_none());
    capture.observe(&json!({"event":"responsebody","id":8,"bodyBytes":[1,2],"bodyIncomplete":true,"error":"reset"}));
    let row = capture.lookup(&scope(), 2).unwrap();
    assert_eq!(row.body.as_deref(), Some(&[1, 2][..]));
    assert_eq!(row.metadata["bodyPending"], false);
    assert_eq!(row.metadata["error"], "reset");
    capture.observe(&json!({"event":"responsebody","id":8,"bodyBytes":[9]}));
    assert_eq!(capture.bytes, 5);
    capture.observe(&json!({"event":"responsebody","id":999,"bodyBytes":[]}));
    capture.observe(&json!({"event":"responsebody"}));
    assert_eq!(
        capture.read(&scope(), &json!({"limit":0})).unwrap()["more"],
        true
    );
    assert_eq!(
        capture.read(&scope(), &json!({"after":2})).unwrap()["records"],
        json!([])
    );
}
#[test]
fn quotas_eviction_overflow_and_clear_are_explicit() {
    let mut capture = Capture::default();
    for id in 0..=256 {
        capture.observe(&response(id, json!([1])));
    }
    assert_eq!(capture.rows.len(), 256);
    assert_eq!(capture.bytes, 256);
    assert!(capture.lost);
    capture.clear();
    assert_eq!(capture.bytes, 0);
    assert!(!capture.lost);
    assert_eq!(capture.next, 257);
    capture.observe(&json!({"event":"networkoverflow"}));
    assert!(capture.lost);
    capture.observe(&response(99, json!([])));
    capture.observe(&json!({"event":"responsebody","id":99,"bodyUnavailable":true}));
    assert!(capture.rows.back().unwrap().unavailable.is_some());
    assert!(capture.rows.back().unwrap().body.is_none());
    capture.clear();
    capture.observe(&response(1, json!([300])));
    assert!(capture.rows[0].unavailable.is_some());
    assert!(body_bytes(&json!(null), 10).is_err());
    assert!(body_bytes(&json!(["a"]), 10).is_err());
    assert!(body_bytes(&json!([1, 2]), 1).is_err());
    assert!(body_bytes(&json!(vec![0; BODY_LIMIT + 1]), BODY_TOTAL).is_err());
    assert_eq!(body_bytes(&json!([]), 0).unwrap(), Vec::<u8>::new());
    for id in 2..=10 {
        capture.observe(&response(id, json!(vec![1; BODY_LIMIT])));
    }
    assert_eq!(capture.bytes, BODY_TOTAL);
    assert!(capture.rows.back().unwrap().unavailable.is_some());
    capture.clear();
    let large = response(2, json!([]));
    let mut large = large;
    large["url"] = "x".repeat(META_LIMIT).into();
    capture.observe(&large);
    assert!(capture.rows[0].metadata["metadata_unavailable"].is_string());
    let mut headers = json!({"Cookie":"secret","accept":"ok"});
    redact_headers(&mut headers);
    assert_eq!(headers["Cookie"], "<redacted>");
    assert_eq!(headers["accept"], "ok");
    redact_headers(&mut json!([[], ["cookie"], ["x", "ok"], false]));
}
#[test]
fn schemas_and_bad_arguments_reject_without_native_work() {
    let mut schemas_out = vec![];
    schemas(&mut schemas_out);
    assert_eq!(schemas_out.len(), 4);
    for schema in schemas_out {
        assert!(handles(schema["name"].as_str().unwrap()));
    }
    assert!(!handles("other"));
    assert_eq!(integer(&json!({}), "n", 4, 10).unwrap(), 4);
    assert_eq!(integer(&json!({"n":10}), "n", 4, 10).unwrap(), 10);
    for value in [
        json!(null),
        json!(-1),
        json!(11),
        json!(1.1),
        json!("1"),
        json!(false),
    ] {
        assert!(integer(&json!({"n":value}), "n", 0, 10).is_err());
    }
    assert_eq!(record_id(&json!({"id":"network-42"})).unwrap(), 42);
    for args in [
        json!({}),
        json!({"id":"other-1"}),
        json!({"id":"network-no"}),
    ] {
        assert!(record_id(&args).is_err());
    }
}
#[tokio::test]
async fn read_requires_live_page_and_validates_before_enqueue() {
    let mut session = Session::new();
    assert!(run(&mut session, "network_read", &json!({})).await.is_err());
    assert!(run(&mut session, "network_body", &json!({"id":"bad"}))
        .await
        .unwrap_err()
        .contains("id"));
    assert!(run(&mut session, "network_read", &json!({"limit":101}))
        .await
        .unwrap_err()
        .contains("limit"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_scope_state_and_stale_or_closed_controls() {
    let mut session = Session::new();
    crate::call_tool(&mut session, "create_page", &json!({"html":"<p>Ready</p>"}))
        .await
        .unwrap();
    let state = run(&mut session, "network_state", &json!({}))
        .await
        .unwrap();
    assert_eq!(state["network"]["pendingRequests"], 0);
    let list = run(&mut session, "network_read", &json!({})).await.unwrap();
    assert!(list["records"].is_array());
    for args in [
        json!({"target":"foreign"}),
        json!({"frame":"foreign"}),
        json!({"document_generation":u64::MAX}),
    ] {
        assert!(run(&mut session, "network_read", &args).await.is_err());
    }
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    assert!(run(&mut session, "network_state", &json!({}))
        .await
        .is_err());
}

struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn localhost_response_details_and_exact_bytes_survive_repeated_event_reads() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let _server = Server(tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 8192];
            let mut received = 0;
            while received < request.len() {
                let count = socket.read(&mut request[received..]).await.unwrap();
                if count == 0 {
                    break;
                }
                received += count;
                if request[..received]
                    .windows(4)
                    .any(|part| part == b"\r\n\r\n")
                {
                    break;
                }
            }
            assert!(request[..received]
                .windows(4)
                .any(|part| part == b"\r\n\r\n"));
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nContent-Type: application/octet-stream\r\nSet-Cookie: secret=value\r\nConnection: close\r\n\r\n\0\xff\x80*").await.unwrap();
        }
    }));
    let mut session = Session::new();
    crate::call_tool(&mut session,"create_page",&json!({"url":base,"html":"<script>window.done=fetch('/body').then(r=>r.arrayBuffer()).then(()=>true)</script>"})).await.unwrap();
    let mut found = None;
    for _ in 0..40 {
        let list = run(&mut session, "network_read", &json!({})).await.unwrap();
        found = list["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["entry"]["event"] == "response"
                    && r["entry"]["url"]
                        .as_str()
                        .is_some_and(|url| url.ends_with("/body"))
                    && r["body_available"] == true
            })
            .cloned();
        if found.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let record = found.expect("localhost response body must be actually observed");
    let id = record["id"].clone();
    let detail = run(&mut session, "network_detail", &json!({"id":id}))
        .await
        .unwrap();
    assert_eq!(detail["record"]["entry"]["status"], 200);
    assert!(!detail.to_string().contains("secret=value"));
    let bytes = run(&mut session, "network_body", &json!({"id":id}))
        .await
        .unwrap();
    assert_eq!(bytes["data"], "AP+AKg==");
    assert_eq!(bytes["bytes"], 4);
    assert_eq!(
        run(&mut session, "network_body", &json!({"id":id}))
            .await
            .unwrap(),
        bytes
    );
    assert!(run(
        &mut session,
        "network_body",
        &json!({"id":id,"max_bytes":3})
    )
    .await
    .unwrap_err()
    .contains("max_bytes"));
    assert!(run(
        &mut session,
        "network_body",
        &json!({"id":"network-999999"})
    )
    .await
    .is_err());
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[test]
fn transport_failure_is_unavailable_but_real_http_empty_bodies_are_valid() {
    let mut capture = Capture::default();
    let mut failed = response(1, json!([]));
    failed["status"] = 0.into();
    failed["error"] = "Connection refused".into();
    capture.observe(&failed);
    assert!(capture.rows[0].body.is_none());
    assert_eq!(
        capture.rows[0].unavailable.as_deref(),
        Some("Native response body unavailable")
    );
    capture.observe(&json!({"event":"responsebody","id":1,"bodyBytes":[]}));
    assert!(capture.rows[0].body.is_none());
    for (index, status) in [200, 204].into_iter().enumerate() {
        let mut empty = response(index as u64 + 2, json!([]));
        empty["status"] = status.into();
        capture.observe(&empty);
        assert_eq!(capture.rows[index + 1].body.as_deref(), Some(&[][..]));
        assert!(capture.rows[index + 1].unavailable.is_none());
    }
    capture.observe(
        &json!({"event":"responsebody","id":2,"status":0,"bodyBytes":[],"error":"terminal failed"}),
    );
    assert!(capture.rows[1].body.is_none());
    assert!(capture.rows[1].unavailable.is_some());
    assert_eq!(capture.bytes, 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_localhost_transport_never_returns_a_successful_empty_body() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    drop(listener);
    let mut session = Session::new();
    crate::call_tool(&mut session,"create_page",&json!({"url":base,"html":"<script>window.failed=false;fetch('/failed').catch(()=>{window.failed=true})</script>"})).await.unwrap();
    let mut failure = None;
    for _ in 0..40 {
        let list = run(&mut session, "network_read", &json!({})).await.unwrap();
        failure = list["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["entry"]["status"] == 0
                    && r["entry"]["url"]
                        .as_str()
                        .is_some_and(|url| url.ends_with("/failed"))
            })
            .cloned();
        if failure.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let failure =
        failure.expect("localhost connection refusal must produce actual failed transport record");
    assert_eq!(failure["body_available"], false);
    assert!(failure["body_unavailable"].is_string());
    let error = run(&mut session, "network_body", &json!({"id":failure["id"]}))
        .await
        .unwrap_err();
    assert!(error.contains("unavailable"), "{error}");
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

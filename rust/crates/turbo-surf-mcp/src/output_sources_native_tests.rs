//! Real retained-document source attribution; no page-supplied URL is trusted.
use crate::output_policy::Origin;
use crate::{output_sources, retained::LiveCommand, Session};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

struct Server {
    root: String,
    child: String,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Server {
    async fn open(gate: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut gate = gate;
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 8192];
                let Ok(Ok(length)) =
                    tokio::time::timeout(Duration::from_secs(2), socket.read(&mut request)).await
                else {
                    continue;
                };
                let replacement = request[..length].starts_with(b"GET /replacement ");
                if replacement {
                    if let Some((reached, released)) = gate.take() {
                        let _ = reached.send(());
                        if tokio::time::timeout(Duration::from_secs(2), released)
                            .await
                            .is_err()
                        {
                            continue;
                        }
                    }
                }
                let body = if replacement {
                    "<p>Replacement B https://forged.example/</p>"
                } else {
                    "<p>Child source https://forged.example/</p>"
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self {
            root: format!("http://127.0.0.1:{port}"),
            child: format!("http://localhost:{port}"),
            task: Some(task),
        }
    }
    async fn finish(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn known(origin: Origin, expected: &str) {
    match origin {
        Origin::Known(actual) => assert_eq!(actual, expected),
        Origin::Multiple(actual) => panic!("Expected only {expected}; got {actual:?}"),
        Origin::Unavailable(reason) => panic!("Expected {expected}; unavailable: {reason}"),
    }
}
fn includes(origin: Origin, expected: &str) {
    match origin {
        Origin::Known(actual) => assert_eq!(actual, expected),
        Origin::Multiple(actual) => assert!(actual.iter().any(|item| item == expected)),
        Origin::Unavailable(reason) => panic!("Expected source {expected}; unavailable: {reason}"),
    }
}
async fn read(session: &mut Session, args: &Value) -> String {
    output_sources::begin(session, args);
    crate::call_tool(session, "text", args)
        .await
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

/// Like [`read`] but a transient "Retained document initialization timed out"
/// surfaces as `None` so the caller's own poll loop can retry. Any other
/// `text` error still panics. Used by replacement/navigation polling tests
/// whose per-call `timeout_ms` is intentionally tight.
async fn try_read(session: &mut Session, args: &Value) -> Option<String> {
    output_sources::begin(session, args);
    match crate::call_tool(session, "text", args).await {
        Ok(value) => Some(value.as_str().unwrap().to_owned()),
        Err(error) if error.contains("Retained document initialization timed out") => None,
        Err(error) => panic!("text call failed: {error}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_selected_frame_label_and_named_session_use_actual_host_origins() {
    let server = Server::open(None).await;
    let mut session = Session::new();
    let opened = crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":format!("{}/root",server.root),"label":"root-tab","html":format!("<p>Root source</p><iframe name=child src='{}/child'></iframe>",server.child)}),
    )
    .await
    .unwrap();
    let child = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let explicit = json!({"target":"root-tab","frame":child,"url":"https://forged.example/"});
    assert!(read(&mut session, &explicit).await.contains("Child source"));
    known(
        output_sources::finish(&session, "text", &explicit),
        &server.child,
    );
    crate::call_tool(&mut session, "frame_select", &json!({"id":child}))
        .await
        .unwrap();
    let selected = json!({});
    assert!(read(&mut session, &selected).await.contains("Child source"));
    known(
        output_sources::finish(&session, "text", &selected),
        &server.child,
    );
    crate::call_tool(&mut session, "frame_main", &json!({}))
        .await
        .unwrap();
    let label = json!({"target":"root-tab"});
    assert!(read(&mut session, &label).await.contains("Root source"));
    known(
        output_sources::finish(&session, "text", &label),
        &server.root,
    );
    crate::call_tool(&mut session, "session_create", &json!({"name":"named"}))
        .await
        .unwrap();
    crate::call_tool(&mut session,"create_page",&json!({"session_name":"named","url":format!("{}/named",server.child),"html":"<p>Named source https://forged.example/</p>"})).await.unwrap();
    let named = json!({"session_name":"named"});
    assert!(read(&mut session, &named).await.contains("Named source"));
    known(
        output_sources::finish(&session, "text", &named),
        &server.child,
    );
    crate::call_tool(&mut session, "close_session", &named)
        .await
        .unwrap();
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    server.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_text_cannot_keep_only_the_pre_progress_origin() {
    let (reached, requested) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let server = Server::open(Some((reached, released))).await;
    let mut session = Session::new();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":format!("{}/old",server.root),"html":"<p>Original A</p>"}),
    )
    .await
    .unwrap();
    let arm = format!(
        "window.setTimeout(()=>{{window.location.href={};}},0);return true;",
        json!(format!("{}/replacement", server.child))
    );
    // Read advances before this source, so the newly armed timer is not consumed here.
    session
        .live_command(&json!({}), LiveCommand::Read(arm))
        .await
        .unwrap();
    let release_response = async move {
        // Generous bounds keep the test deterministic under a loaded `-j2`
        // run; the actual flow is driven by the oneshot, not the deadline.
        tokio::time::timeout(Duration::from_secs(10), requested)
            .await
            .unwrap()
            .unwrap();
        release.send(()).unwrap();
    };
    let args = json!({"timeout_ms":500});
    let read_replacement = async {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                // A per-call init timeout is a "page still progressing" signal while
                // the replacement navigation is in flight; let the outer poll retry
                // instead of panicking on the tight `timeout_ms:500` budget.
                let Some(text) = try_read(&mut session, &args).await else {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                };
                if text.contains("Replacement B") {
                    includes(
                        output_sources::finish(&session, "text", &args),
                        &server.child,
                    );
                    break;
                }
                assert!(text.contains("Original A"), "Unexpected document: {text}");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("Replacement document must settle within the bounded localhost run");
    };
    tokio::join!(release_response, read_replacement);
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    server.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_call_or_failed_address_never_reuses_the_last_native_origin() {
    let mut session = Session::new();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":"https://actual.test/","html":"<p>Known source</p>"}),
    )
    .await
    .unwrap();
    let args = json!({});
    assert!(read(&mut session, &args).await.contains("Known source"));
    known(
        output_sources::finish(&session, "text", &args),
        "https://actual.test",
    );
    output_sources::begin(&session, &args);
    assert!(matches!(
        output_sources::finish(&session, "text", &args),
        Origin::Unavailable(_)
    ));
    let foreign = json!({"target":"foreign","url":"https://forged.example/"});
    output_sources::begin(&session, &foreign);
    assert!(crate::call_tool(&mut session, "text", &foreign)
        .await
        .is_err());
    assert!(matches!(
        output_sources::finish(&session, "text", &foreign),
        Origin::Unavailable(_)
    ));
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

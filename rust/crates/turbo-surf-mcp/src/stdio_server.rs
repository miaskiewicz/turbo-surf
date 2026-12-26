//! Keep reading cancellation notifications while one mutable session call runs.
use crate::bounded_lines::{BoundedLines, Line, MAX_REQUEST_BYTES};
use serde_json::{json, Value};
use std::collections::VecDeque;
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};
use turbo_surf_mcp::{handle, parse_error, Session};

const MAX_PENDING: usize = 32;

#[derive(Debug)]
enum Pending {
    Request(Value),
    Response(Value),
}

impl Pending {
    fn cancel_id(&self) -> Option<&Value> {
        match self {
            Self::Request(request) if request["method"] == "tools/call" => request.get("id"),
            _ => None,
        }
    }
}

fn cancellation_id(request: &Value) -> Option<&Value> {
    if request.get("id").is_some() || request["method"] != "notifications/cancelled" {
        return None;
    }
    request["params"]
        .get("requestId")
        .filter(|id| id.is_string() || id.is_number())
}

fn canceled(id: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32800,"message":"Request cancelled"}})
}

async fn write<W: AsyncWrite + Unpin>(output: &mut W, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value)?;
    output.write_all(&body).await?;
    output.write_all(b"\n").await?;
    output.flush().await
}

async fn enqueue<W: AsyncWrite + Unpin>(
    request: Value,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    if let Some(id) = cancellation_id(&request) {
        if let Some(index) = pending
            .iter()
            .position(|queued| queued.cancel_id() == Some(id))
        {
            // Only a tools/call request exposes a cancellation ID.
            pending.remove(index).expect("located queued request");
            write(output, &canceled(id)).await?;
        }
        return Ok(());
    }
    // Other notifications have no session mutation and need no queue slot.
    if request.get("id").is_none() && request["method"].is_string() {
        return Ok(());
    }
    if pending.len() == MAX_PENDING {
        return write(output, &json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32000,"message":"Request queue is full (32 requests)"}})).await;
    }
    pending.push_back(Pending::Request(request));
    Ok(())
}

async fn receive<W: AsyncWrite + Unpin>(
    line: &Line,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    let Some(text) = line.text() else {
        let error = if matches!(line, Line::TooLarge) {
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Request line exceeds 192 MiB"}})
        } else {
            parse_error()
        };
        return enqueue_response(error, pending, output).await;
    };
    if text.trim().is_empty() {
        return Ok(());
    }
    match serde_json::from_str(text) {
        Ok(request) => enqueue(request, pending, output).await,
        Err(_) => enqueue_response(parse_error(), pending, output).await,
    }
}

async fn enqueue_response<W: AsyncWrite + Unpin>(
    response: Value,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    if pending.len() == MAX_PENDING {
        return write(output, &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Request queue is full (32 requests)"}})).await;
    }
    pending.push_back(Pending::Response(response));
    Ok(())
}

async fn execute<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    session: &mut Session,
    request: Value,
    lines: &mut BoundedLines<R>,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    // Request identity stays fixed while incoming frames are read.
    let cancel_id = request
        .get("id")
        .filter(|_| request["method"] == "tools/call");
    let dialogs = session.dialog_access();
    let events = session.event_access();
    let opening = session.opening_access();
    let tasks = session.task_access();
    let response = {
        let operation = handle(session, &request);
        tokio::pin!(operation);
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let Some(line) = line? else { break operation.await; };
                    let cancel = line.text().and_then(|text| serde_json::from_str::<Value>(text).ok());
                    if cancel_id.is_some()
                        && cancel.as_ref().and_then(cancellation_id) == cancel_id
                    {
                        break Some(canceled(&request["id"]));
                    }
                    if let Some(response) = cancel.as_ref().and_then(|request| dialogs.rpc(request)) {
                        write(output, &response).await?;
                        continue;
                    }
                    if let Some(response) = cancel.as_ref().and_then(|request| events.rpc(request)) {
                        write(output, &response).await?;
                        continue;
                    }
                    if let Some(request) = cancel.as_ref() {
                        if let Some(response) = tasks.busy_rpc(request).await {
                            write(output, &response).await?;
                            continue;
                        }
                        if let Some(response) = opening.rpc(request).await {
                            write(output, &response).await?;
                            continue;
                        }
                    }
                    receive(&line, pending, output).await?;
                }
                response = &mut operation => break response,
            }
        }
    };
    // Drop handle before acknowledging cancellation, closing the native actor reply.
    if let Some(response) = response {
        write(output, &response).await?;
    }
    Ok(())
}

pub async fn serve<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    input: R,
    output: W,
) -> std::io::Result<()> {
    serve_with_limit(input, output, MAX_REQUEST_BYTES).await
}

async fn serve_with_limit<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    input: R,
    output: W,
    limit: usize,
) -> std::io::Result<()> {
    serve_with_cleanup(
        input,
        output,
        limit,
        turbo_surf_core::browser_sidecar::drain_cleanup,
    )
    .await
}

async fn finish_owner<O, C, F>(
    owner: O,
    result: std::io::Result<()>,
    cleanup: C,
) -> std::io::Result<()>
where
    C: FnOnce() -> F,
    F: std::future::Future<Output = Result<(), String>>,
{
    // Registry drops request task aborts before the core waits for owned leases.
    drop(owner);
    let cleanup = cleanup()
        .await
        .map_err(|_| std::io::Error::other("Sidecar cleanup failed during shutdown"));
    result.and(cleanup)
}

async fn serve_with_cleanup<R, W, C, F>(
    input: R,
    output: W,
    limit: usize,
    cleanup: C,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    C: FnOnce() -> F,
    F: std::future::Future<Output = Result<(), String>>,
{
    turbo_surf_mcp::validate_output_policy().map_err(std::io::Error::other)?;
    let mut session = Session::new();
    let result = serve_session(&mut session, input, output, limit).await;
    finish_owner(session, result, cleanup).await
}

async fn serve_session<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    session: &mut Session,
    input: R,
    mut output: W,
    limit: usize,
) -> std::io::Result<()> {
    let mut lines = BoundedLines::new(input, limit);
    let mut pending = VecDeque::new();
    loop {
        if let Some(next) = pending.pop_front() {
            match next {
                Pending::Request(request) => {
                    execute(session, request, &mut lines, &mut pending, &mut output).await?
                }
                Pending::Response(response) => write(&mut output, &response).await?,
            }
        } else {
            let Some(line) = lines.next_line().await? else {
                break;
            };
            receive(&line, &mut pending, &mut output).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_notifications_require_a_typed_id_and_no_request_id() {
        for id in [json!(17), json!("17")] {
            let notification =
                json!({"method":"notifications/cancelled","params":{"requestId":id}});
            assert_eq!(cancellation_id(&notification), Some(&id));
        }
        for request in [
            json!({"id":1,"method":"notifications/cancelled","params":{"requestId":17}}),
            json!({"method":"notifications/initialized"}),
            json!({"method":"notifications/cancelled","params":{"requestId":null}}),
            json!({"method":"notifications/cancelled","params":{"requestId":true}}),
            json!({"method":"notifications/cancelled","params":{}}),
        ] {
            assert_eq!(cancellation_id(&request), None);
        }
    }

    #[tokio::test]
    async fn pending_queue_is_bounded_and_cancel_removes_only_matching_tool() {
        let mut pending = VecDeque::new();
        let mut output = Vec::new();
        for id in 0..MAX_PENDING {
            enqueue(
                json!({"id":id,"method":"tools/call"}),
                &mut pending,
                &mut output,
            )
            .await
            .unwrap();
        }
        enqueue(
            json!({"id":"overflow","method":"ping"}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), MAX_PENDING);
        let overflow: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(overflow["id"], "overflow");
        assert_eq!(overflow["error"]["code"], -32000);
        output.clear();
        enqueue(
            json!({"method":"notifications/cancelled","params":{"requestId":"0"}}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), MAX_PENDING);
        assert!(output.is_empty());
        enqueue(
            json!({"method":"notifications/cancelled","params":{"requestId":0}}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), MAX_PENDING - 1);
        assert_eq!(pending.front().unwrap().cancel_id(), Some(&json!(1)));
        let canceled: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(canceled["error"]["code"], -32800);
        output.clear();
        enqueue(
            json!({"id":"init","method":"initialize"}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        enqueue(
            json!({"method":"notifications/cancelled","params":{"requestId":"init"}}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        enqueue(
            json!({"method":"notifications/initialized"}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), MAX_PENDING);
        assert!(output.is_empty());
    }

    #[tokio::test]
    async fn cancellation_ignores_responses_and_other_methods_with_same_id() {
        let mut pending = VecDeque::from([
            Pending::Response(json!({"id":9,"result":{}})),
            Pending::Request(json!({"id":9,"method":"ping"})),
            Pending::Request(json!({"id":9,"method":"tools/call"})),
        ]);
        let mut output = Vec::new();
        enqueue(
            json!({"method":"notifications/cancelled","params":{"requestId":9}}),
            &mut pending,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), 2);
        assert!(matches!(pending[0], Pending::Response(_)));
        assert!(matches!(&pending[1], Pending::Request(request) if request["method"] == "ping"));
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["id"], 9);
        assert_eq!(reply["error"]["code"], -32800);
    }

    #[tokio::test]
    async fn blank_frames_and_notifications_leave_queue_and_output_empty() {
        let mut pending = VecDeque::new();
        let mut output = Vec::new();
        for text in [" \r\t", r#"{"method":"notifications/initialized"}"#] {
            receive(&Line::Text(text.into()), &mut pending, &mut output)
                .await
                .unwrap();
        }
        assert!(pending.is_empty());
        assert!(output.is_empty());
        // An invalid request with no method still needs a protocol error response.
        receive(&Line::Text("{}".into()), &mut pending, &mut output)
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert!(matches!(&pending[0], Pending::Request(request) if request == &json!({})));
    }

    #[tokio::test]
    async fn tool_notification_has_no_cancellation_identity_or_reply() {
        let input = b"{\"method\":\"tools/call\",\"params\":{\"name\":\"text\",\"arguments\":{}}}\n{\"id\":9,\"method\":\"ping\"}\n";
        let mut output = Vec::new();
        serve(&input[..], &mut output).await.unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply, json!({"jsonrpc":"2.0","id":9,"result":{}}));
    }

    #[tokio::test]
    async fn requests_without_reply_do_not_stop_the_stdio_loop() {
        let input =
            b"{}\n{\"method\":\"notifications/initialized\"}\n{\"id\":7,\"method\":\"ping\"}\n";
        let mut output = Vec::new();
        serve(&input[..], &mut output).await.unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply, json!({"jsonrpc":"2.0","id":7,"result":{}}));
    }

    #[tokio::test]
    async fn eof_drains_requests_and_bad_json_does_not_break_next_request() {
        let input=b"\nnot json\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\ninvalid after first request\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n";
        let mut output = Vec::new();
        serve(&input[..], &mut output).await.unwrap();
        let replies = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["error"]["code"], -32700);
        assert_eq!(replies[1], json!({"jsonrpc":"2.0","id":1,"result":{}}));
        assert_eq!(replies[2]["error"]["code"], -32700);
        assert_eq!(replies[3], json!({"jsonrpc":"2.0","id":2,"result":{}}));
    }
}

#[cfg(test)]
mod bounded_tests {
    use super::*;

    #[tokio::test]
    async fn oversized_and_invalid_utf8_frames_recover_before_valid_request() {
        let mut input = vec![b'x'; 129];
        input.extend_from_slice(b"\n\xff\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}");
        let mut output = Vec::new();
        serve_with_limit(
            tokio::io::BufReader::with_capacity(3, &input[..]),
            &mut output,
            128,
        )
        .await
        .unwrap();
        let replies = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["error"]["code"], -32000);
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[2], json!({"jsonrpc":"2.0","id":7,"result":{}}));
    }

    #[tokio::test]
    async fn malformed_frames_cannot_grow_a_full_pending_queue() {
        let mut pending = (0..MAX_PENDING)
            .map(|id| Pending::Request(json!({"id":id,"method":"ping"})))
            .collect::<VecDeque<_>>();
        let mut output = Vec::new();
        for line in [
            Line::TooLarge,
            Line::InvalidUtf8,
            Line::Text("not json".into()),
        ] {
            receive(&line, &mut pending, &mut output).await.unwrap();
        }
        assert_eq!(pending.len(), MAX_PENDING);
        let replies = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 3);
        assert!(replies
            .iter()
            .all(|reply| reply["error"]["message"] == "Request queue is full (32 requests)"));
    }
}

#[cfg(test)]
#[path = "dialog_stdio_tests.rs"]
mod dialog_tests;

#[cfg(test)]
#[path = "event_stdio_tests.rs"]
mod event_tests;

#[cfg(test)]
#[path = "opening_stdio_tests.rs"]
mod opening_stdio_tests;

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    use std::cell::Cell;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::AsyncBufReadExt;

    struct Owner<'a>(&'a Cell<bool>);
    impl Drop for Owner<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[tokio::test]
    async fn owner_is_dropped_before_cleanup_and_cleanup_errors_are_redacted() {
        let dropped = Cell::new(false);
        let error = finish_owner(Owner(&dropped), Ok(()), || async {
            assert!(dropped.get());
            Err("private proxy credential must not escape".to_owned())
        })
        .await
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(error.to_string(), "Sidecar cleanup failed during shutdown");
    }

    #[tokio::test]
    async fn eof_flushes_queued_replies_then_waits_for_owned_cleanup() {
        let input = b"{\"id\":1,\"method\":\"ping\"}\n{\"id\":2,\"method\":\"ping\"}\n";
        let (client, output) = tokio::io::duplex(4096);
        let (entered, ready) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let finished = Cell::new(false);
        let server = async {
            let result = serve_with_cleanup(&input[..], output, MAX_REQUEST_BYTES, || async move {
                entered.send(()).unwrap();
                released.await.unwrap();
                Ok(())
            })
            .await;
            finished.set(true);
            result
        };
        let observer = async {
            ready.await.unwrap();
            assert!(!finished.get());
            let mut replies = tokio::io::BufReader::new(client).lines();
            for id in [1, 2] {
                let value: Value =
                    serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(value, json!({"jsonrpc":"2.0","id":id,"result":{}}));
            }
            assert!(!finished.get());
            release.send(()).unwrap();
        };
        let (result, ()) = tokio::join!(server, observer);
        result.unwrap();
        assert!(finished.get());
    }

    struct BrokenOutput;
    impl AsyncWrite for BrokenOutput {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "closed peer",
            )))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn failed_output_still_awaits_cleanup_and_preserves_transport_error() {
        let called = Cell::new(false);
        let input = b"{\"id\":1,\"method\":\"ping\"}\n";
        let error = serve_with_cleanup(&input[..], BrokenOutput, MAX_REQUEST_BYTES, || async {
            called.set(true);
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(called.get());
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
}

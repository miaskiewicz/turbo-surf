//! Keep reading cancellation notifications while one mutable session call runs.
use serde_json::{json, Value};
use std::collections::VecDeque;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, Lines};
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

fn canceled(request: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32800,"message":"Request cancelled"}})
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
            let removed = pending.remove(index).expect("located queued request");
            if let Pending::Request(request) = removed {
                write(output, &canceled(&request)).await?;
            }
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
    line: &str,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    if line.trim().is_empty() {
        return Ok(());
    }
    match serde_json::from_str(line) {
        Ok(request) => enqueue(request, pending, output).await,
        Err(_) if pending.len() < MAX_PENDING => {
            pending.push_back(Pending::Response(parse_error()));
            Ok(())
        }
        Err(_) => write(output, &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Request queue is full (32 requests)"}})).await,
    }
}

async fn execute<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    session: &mut Session,
    request: Value,
    lines: &mut Lines<R>,
    pending: &mut VecDeque<Pending>,
    output: &mut W,
) -> std::io::Result<()> {
    let response = {
        let operation = handle(session, &request);
        tokio::pin!(operation);
        loop {
            tokio::select! {
                biased;
                line = lines.next_line() => {
                    let Some(line) = line? else { break operation.await; };
                    let cancel = serde_json::from_str::<Value>(&line).ok();
                    if request["method"] == "tools/call"
                        && cancel.as_ref().and_then(cancellation_id) == request.get("id")
                        && request.get("id").is_some()
                    {
                        break Some(canceled(&request));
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
    mut output: W,
) -> std::io::Result<()> {
    let mut session = Session::new();
    let mut lines = input.lines();
    let mut pending = VecDeque::new();
    loop {
        if let Some(next) = pending.pop_front() {
            match next {
                Pending::Request(request) => {
                    execute(&mut session, request, &mut lines, &mut pending, &mut output).await?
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

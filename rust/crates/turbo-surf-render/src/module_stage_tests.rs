use super::*;

#[tokio::test(flavor = "current_thread")]
async fn module_self_retirement_discards_queued_stages_and_keeps_parent_live() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                    assert!(request.len() < 16384);
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split_whitespace().nth(1).unwrap();
                let (mime, body) = match path {
                    "/child" => ("text/html", "<script type='module' async src='/first.mjs'></script><script type='module' async src='/retire.mjs'></script>"),
                    "/first.mjs" => ("application/javascript", "parent.firstRuns = (parent.firstRuns || 0) + 1; export const value = 42;"),
                    "/retire.mjs" => ("application/javascript", "import {value} from './first.mjs'; parent.retiredValue = value; parent.document.querySelector('iframe').remove();"),
                    "/peer.mjs" => ("application/javascript", "export const value = 84;"),
                    _ => panic!("Unexpected module request: {path}"),
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    let mut page = PageSession::open("<iframe src='/child'></iframe>", &base, "", "", 10000)
        .await
        .unwrap();
    assert_eq!(page.eval_json_expression("({first:firstRuns, retired:retiredValue, frames:document.querySelectorAll('iframe').length})").await.unwrap(), r#"{"first":1,"retired":42,"frames":0}"#);
    // These are actual queued native graph events, not synthetic retired flags.
    assert!(page
        .rt
        .op_state()
        .borrow()
        .borrow::<ModuleStages>()
        .0
        .borrow()
        .is_empty());
    assert_eq!(
        page.eval_json_expression("import('/peer.mjs').then(module => module.value)")
            .await
            .unwrap(),
        "84"
    );
    page.close();
    server.abort();
}

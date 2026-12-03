//! Child resource work must retain the child's native async owner.
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test(flavor = "current_thread")]
async fn child_stylesheet_fetch_has_an_authenticated_owner() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() < 16384);
        }
        assert!(String::from_utf8_lossy(&request).starts_with("GET /child.css HTTP/1.1"));
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let body = "#child { color: rgb(17, 34, 51); }";
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    });
    let mut page = turbo_surf_render::PageSession::open(
        r#"<!doctype html><iframe id="frame" srcdoc="<!doctype html><link rel='stylesheet' href='/child.css'><p id='child'>child</p>"></iframe>"#,
        &url, "", "", 10000,
    ).await.expect("child resource ops must have a live owner");
    let result = page.eval_json_expression("new Promise(resolve => { const f=document.getElementById('frame'); const read=()=>resolve([f.contentDocument.readyState,f.contentWindow.getComputedStyle(f.contentDocument.getElementById('child')).color]); if(f.contentDocument.readyState==='complete')read();else f.addEventListener('load',read,{once:true}); })").await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        serde_json::json!(["complete", "rgb(17, 34, 51)"])
    );
    server.await.unwrap();
    page.close();
}

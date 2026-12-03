//! Request hints reflect native layout, including resize and child viewports.
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test(flavor = "current_thread")]
async fn viewport_hints_follow_native_dimensions_and_ignore_page_getters() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut rows = Vec::new();
        for _ in 0..5 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() < 16384);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            if request.starts_with("get /frame ") {
                let body = "<!doctype html><body>child";
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccept-CH: sec-ch-viewport-width, sec-ch-viewport-height\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                continue;
            }
            rows.push(request);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
        }
        rows
    });
    let hints = turbo_surf_core::request_context::ClientHints::default();
    hints.observe(
        &url,
        Some("sec-ch-viewport-width,sec-ch-viewport-height"),
        false,
    );
    let mut page = turbo_surf_render::PageSession::open_with_request_state(
        "<!doctype html><iframe id='child' style='width:321px;height:123px;border:0' src='/frame'></iframe>",
        &url, "", "", 10000, "", hints,
    ).await.unwrap();
    page.set_viewport(731, 419).await.unwrap();
    assert_eq!(page.eval_json_expression("Object.defineProperty(window,'innerWidth',{value:42});fetch('/first').then(r=>r.text())").await.unwrap(), "\"ok\"");
    page.set_viewport(997, 601).await.unwrap();
    assert_eq!(
        page.eval_json_expression("fetch('/resized').then(r=>r.text())")
            .await
            .unwrap(),
        "\"ok\""
    );
    assert_eq!(
        page.eval_json_expression(
            "document.getElementById('child').contentWindow.fetch('/child').then(r=>r.text())"
        )
        .await
        .unwrap(),
        "\"ok\""
    );
    page.eval_json_expression("new Promise(resolve=>{const f=document.createElement('iframe');f.id='srcdoc';f.srcdoc='<!doctype html><body>child';f.onload=()=>resolve(true);document.body.appendChild(f);})").await.unwrap();
    assert_eq!(
        page.eval_json_expression(
            "document.getElementById('srcdoc').contentWindow.fetch('/srcdoc').then(r=>r.text())"
        )
        .await
        .unwrap(),
        "\"ok\""
    );
    let rows = server.await.unwrap();
    let control: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/viewport_hints_chrome156.json")).unwrap();
    assert_eq!(
        control["recorderSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/viewport-hint-control.mjs"
            ))
        )
    );
    let expected_rows = control["rows"].as_array().unwrap();
    assert_eq!(rows.len(), expected_rows.len());
    for (row, expected) in rows.iter().zip(expected_rows) {
        let actual: std::collections::BTreeMap<_, _> = row
            .lines()
            .filter_map(|line| line.split_once(": "))
            .filter(|(name, _)| name.starts_with("sec-ch-viewport-"))
            .collect();
        let expected: std::collections::BTreeMap<_, _> = expected["headers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|pair| {
                let name = pair[0].as_str().unwrap();
                name.starts_with("sec-ch-viewport-")
                    .then(|| (name, pair[1].as_str().unwrap()))
            })
            .collect();
        assert_eq!(actual, expected);
    }
    page.close();
}

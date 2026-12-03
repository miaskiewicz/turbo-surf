//! Real V8 fetch/XHR provenance through the native transport.
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[tokio::test]
async fn javascript_fetch_sorts_but_xhr_preserves_header_insertion() {
    check_author_headers(false).await;
}

#[tokio::test]
async fn retained_javascript_preserves_native_header_provenance() {
    check_author_headers(true).await;
}

async fn check_author_headers(retained: bool) {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../turbo-surf-core/tests/fixtures/author_headers_profile156.json"
    ))
    .unwrap();
    let cases = [
        ("xhr-empty", false),
        ("xhr-empty", true),
        ("fetch-large", false),
        ("fetch-priority", false),
        ("xhr-priority", false),
        ("nocors-language", false),
        ("fetch-numeric", false),
        ("fetch-numeric-reverse", false),
        ("fetch-large-reverse", false),
        ("xhr-large", false),
        ("xhr-large-reverse", false),
        ("xhr-numeric", false),
        ("xhr-numeric-reverse", false),
        ("xhr-large-reverse", true),
        ("xhr-numeric-reverse", true),
    ];
    for (id, synchronous) in cases {
        let case = oracle["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == if id == "xhr-empty" { "fetch-empty" } else { id })
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            String::from_utf8(request)
                .unwrap()
                .split("\r\n\r\n")
                .next()
                .unwrap()
                .lines()
                .skip(1)
                .map(|line| line.split_once(':').unwrap().0.to_ascii_lowercase())
                .collect::<Vec<_>>()
        });
        let pairs = case["author_headers"].to_string();
        let asynchronous = !synchronous;
        let expression = if id.starts_with("xhr") {
            format!("new Promise((resolve,reject)=>{{const x=new XMLHttpRequest();x.open('GET','/',{asynchronous});for(const [k,v] of {pairs})x.setRequestHeader(k,v);x.onload=()=>resolve(x.responseText);x.onerror=reject;x.send();}})")
        } else {
            let mode = if id.starts_with("nocors") {
                "no-cors"
            } else {
                "cors"
            };
            format!("fetch('/',{{headers:{pairs},mode:'{mode}'}}).then(r=>r.text())")
        };
        if retained {
            let mut page = turbo_surf_render::PageSession::open("<body>", &url, "", "", 10000)
                .await
                .unwrap();
            assert_eq!(
                page.eval_json_expression(&expression).await.unwrap(),
                "\"ok\"",
                "{id}"
            );
            page.close();
        } else {
            let script = format!(
                "{expression}.then(value=>document.getElementById('result').textContent=value)"
            );
            let html = turbo_surf_render::render_page(
                "<body><p id='result'>pending</p></body>",
                &url,
                &script,
            )
            .await
            .unwrap();
            assert!(html.contains(">ok</p>"), "{id}: {html}");
        }
        let mut actual = server.join().unwrap();
        let mut expected: Vec<_> = case["wire_headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        // The lean render-only build uses reqwest; the shipped MCP/workspace
        // enables the Chrome transport and must preserve exact wire ordering.
        if turbo_surf_core::net::transport_chrome_major().is_none() {
            actual.sort();
            expected.sort();
        }
        assert_eq!(actual, expected, "{id}");
    }
}

#[tokio::test]
async fn configured_user_agent_keeps_generated_position_with_all_hints() {
    let oracle: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/all_hints_chrome156.json")).unwrap();
    assert_eq!(
        oracle["recorderSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/author-header-control.mjs"
            ))
        )
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut chunk = [0; 4096];
            let count = socket.read(&mut chunk).unwrap();
            assert_ne!(count, 0);
            request.extend_from_slice(&chunk[..count]);
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
        String::from_utf8(request)
            .unwrap()
            .lines()
            .skip(1)
            .filter_map(|line| {
                line.split_once(':')
                    .map(|(name, _)| name.to_ascii_lowercase())
            })
            .collect::<Vec<_>>()
    });
    let hints = turbo_surf_core::request_context::ClientHints::default();
    hints.observe(&url, oracle["accept_ch"].as_str(), false);
    let profile = turbo_surf_core::fingerprint::default_profile();
    let mut page = turbo_surf_render::PageSession::open_with_request_state(
        "<!doctype html><body>",
        &url,
        "",
        &profile.user_agent,
        10000,
        "",
        hints,
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval_json_expression("fetch('/').then(r=>r.text())")
            .await
            .unwrap(),
        "\"ok\""
    );
    let mut actual = server.join().unwrap();
    let mut expected = oracle["rows"][0]["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| pair[0].as_str().unwrap().to_ascii_lowercase())
        .collect::<Vec<_>>();
    if turbo_surf_core::net::transport_chrome_major().is_none() {
        actual.sort();
        expected.sort();
    }
    assert_eq!(actual, expected);
    page.close();
}

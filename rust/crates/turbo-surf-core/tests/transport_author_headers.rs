#![cfg(feature = "impersonate")]
use std::collections::BTreeMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::net::{fetch_bytes, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};

#[tokio::test]
async fn authored_headers_match_chrome_wire_order_including_xhr_collisions() {
    check_fixture(include_str!("fixtures/author_headers_profile156.json")).await;
}

#[tokio::test]
async fn authored_headers_after_client_hint_negotiation_match_chrome_wire_order() {
    check_fixture(include_str!("fixtures/author_headers_hinted156.json")).await;
}

async fn check_fixture(source: &str) {
    let fixture: serde_json::Value = serde_json::from_str(source).unwrap();
    let hints = ClientHints::default();
    for case in fixture["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        hints.observe(&url, fixture["accept_ch"].as_str(), false);
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
            String::from_utf8(request)
                .unwrap()
                .split("\r\n\r\n")
                .next()
                .unwrap()
                .lines()
                .skip(1)
                .map(|line| line.split_once(':').unwrap().0.to_owned())
                .collect::<Vec<_>>()
        });
        let mut pairs: Vec<_> = case["author_headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap().to_ascii_lowercase(),
                    pair[1].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        if id == "post-text" {
            pairs.push(("content-type".into(), "text/plain;charset=UTF-8".into()));
        }
        let explicit = id
            .starts_with("xhr")
            .then(|| pairs.iter().map(|(name, _)| name.clone()).collect());
        let headers: BTreeMap<_, _> = pairs.into_iter().collect();
        let mode = if id.starts_with("nocors") {
            RequestMode::NoCors
        } else {
            RequestMode::Cors
        };
        let result = fetch_bytes(
            &url,
            FetchOptions {
                context: Some(RequestContext::resource(&url, Destination::Empty, mode)),
                client_hints: Some(&hints),
                headers,
                author_header_order: explicit,
                method: id.starts_with("post").then(|| "POST".into()),
                body: id.starts_with("post").then(|| "{}".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(result.1, b"ok");
        let original = server.await.unwrap();
        for name in ["Host", "Connection", "User-Agent", "Accept-Language"] {
            if let Some(actual) = original
                .iter()
                .find(|field| field.eq_ignore_ascii_case(name))
            {
                assert_eq!(actual, name, "{id}: standard HTTP/1.1 spelling");
            }
        }
        let actual: Vec<_> = original
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let expected: Vec<_> = case["wire_headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        assert_eq!(actual, expected, "{id}");
    }
}

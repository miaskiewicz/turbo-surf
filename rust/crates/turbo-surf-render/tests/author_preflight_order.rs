//! Chrome 156's full wire order through real V8 CORS preflight and PUT.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const CONTROL: &str = include_str!("fixtures/author_preflight_chrome156.json");
type Request = (String, Vec<(String, String)>, String);

fn receive(socket: &mut std::net::TcpStream) -> Request {
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
    }
    let head = String::from_utf8(bytes).unwrap();
    let method = head.split_whitespace().next().unwrap().to_owned();
    let headers: Vec<_> = head
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = value(&headers, "content-length")
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    socket.read_exact(&mut body).unwrap();
    (method, headers, String::from_utf8(body).unwrap())
}

fn value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn expected_headers(request: &Value) -> Vec<(String, String)> {
    request["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_ascii_lowercase(),
                pair[1].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn cors_preflight_and_authored_put_match_frozen_chrome_wire_order() {
    let oracle: Value = serde_json::from_str(CONTROL).unwrap();
    assert_eq!(oracle["browser"]["product"], "Chrome/156.0.8078.47");
    assert_eq!(
        oracle["recorderSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/author-preflight-control.mjs"
            ))
        )
    );
    for case in oracle["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target = format!(
            "http://localhost:{}/{}",
            listener.local_addr().unwrap().port(),
            id
        );
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let request = receive(&mut socket);
                let allow = value(&request.1, "access-control-request-headers").unwrap_or("*");
                let response = format!("HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: {allow}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                socket.write_all(response.as_bytes()).unwrap();
                requests.push(request);
            }
            requests
        });
        let mut page = turbo_surf_render::PageSession::open(
            "<!doctype html><body>",
            "http://127.0.0.1:3000/",
            "",
            "",
            10000,
        )
        .await
        .unwrap();
        let expression = format!(
            "fetch({},{{method:'PUT',body:'{{}}',headers:{}}}).then(r=>r.text())",
            serde_json::to_string(&target).unwrap(),
            case["headers"]
        );
        assert_eq!(
            page.eval_json_expression(&expression).await.unwrap(),
            "\"ok\"",
            "{id}"
        );
        page.close();
        let actual = server.join().unwrap();
        let expected: Vec<_> = oracle["requests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|request| request["id"] == id)
            .collect();
        assert_eq!(actual.len(), expected.len());
        for ((method, headers, body), control) in actual.iter().zip(expected) {
            assert_eq!(method, control["method"].as_str().unwrap(), "{id}");
            assert_eq!(body, control["body"].as_str().unwrap(), "{id} {method}");
            let expected = expected_headers(control);
            let names = |fields: &[(String, String)]| {
                fields
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>()
            };
            let mut actual_names = names(headers);
            let mut expected_names = names(&expected);
            // The lean render build uses reqwest; the shipped transport checks order.
            if turbo_surf_core::net::transport_chrome_major().is_none() {
                actual_names.sort();
                expected_names.sort();
            }
            assert_eq!(actual_names, expected_names, "{id} {method}");
            for name in [
                "access-control-request-method",
                "access-control-request-headers",
                "content-type",
                "priority",
            ] {
                assert_eq!(
                    value(headers, name),
                    value(&expected, name),
                    "{id} {method}: {name}"
                );
            }
            if method == "PUT" {
                for pair in case["headers"].as_array().unwrap() {
                    assert_eq!(
                        value(headers, &pair[0].as_str().unwrap().to_ascii_lowercase()),
                        pair[1].as_str(),
                        "{id}: author value"
                    );
                }
            }
        }
    }
}

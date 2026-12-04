//! One warm H2 connection makes parser resource admission observable on the wire.
use std::{io::Cursor, sync::Arc, time::Duration};
use turbo_surf_core::{
    net::{self, FetchOptions},
    request_context::ClientHints,
};
use turbo_surf_render::PageSession;
type Body = Cursor<Vec<u8>>;
fn respond(reply: h2::server::SendResponse<Body>, mime: &str, body: &str) {
    respond_bytes(reply, mime, body.as_bytes().to_vec());
}
fn respond_bytes(mut reply: h2::server::SendResponse<Body>, mime: &str, body: Vec<u8>) {
    let headers = http::Response::builder()
        .header("content-type", mime)
        .header("cache-control", "no-store")
        .body(())
        .unwrap();
    let mut stream = reply.send_response(headers, body.is_empty()).unwrap();
    if !body.is_empty() {
        stream.send_data(Cursor::new(body), true).unwrap();
    }
}
fn tls() -> tokio_rustls::TlsAcceptor {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![rustls::pki_types::CertificateDer::from(
            include_bytes!("csp_report_cert.der").to_vec(),
        )],
        rustls::pki_types::PrivatePkcs8KeyDer::from(include_bytes!("csp_report_key.der").to_vec())
            .into(),
    )
    .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}
async fn server(listener: tokio::net::TcpListener) -> Vec<String> {
    let (socket, _) = listener.accept().await.unwrap();
    let socket = tls().accept(socket).await.unwrap();
    let mut connection = h2::server::Builder::new()
        .handshake::<_, Body>(socket)
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut style = None;
    let mut released = false;
    while let Some(request) = connection.accept().await {
        let (request, reply) = match request {
            Ok(request) => request,
            Err(error)
                if released
                    && seen.len() == 8
                    && error
                        .get_io()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe) =>
            {
                break;
            }
            Err(error) => panic!("H2 server failed before fixture completed: {error}"),
        };
        let path = request.uri().path().to_owned();
        seen.push(path.clone());
        match path.as_str() {
            "/warm" => respond(reply, "text/plain", ""),
            "/style" => style = Some(reply),
            "/script" => respond(
                reply,
                "text/javascript",
                "globalThis.classicRan=true;globalThis.results=['classic'];fetch('/ran');",
            ),
            "/module" => respond(
                reply,
                "text/javascript",
                "results.push('module');fetch('/module-ran');",
            ),
            "/image" => {
                use base64::Engine;
                let oracle: serde_json::Value = serde_json::from_str(include_str!(
                    "../../../../harness/detection/fixtures/parser-frame-admission-chrome156.json"
                ))
                .unwrap();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(oracle["imageBase64"].as_str().unwrap())
                    .unwrap();
                respond_bytes(reply, "image/png", bytes);
            }
            "/frame" => {
                assert!(released, "parser iframe bypassed its preceding classic");
                respond(reply, "text/html", "<!doctype html><body>child");
            }
            "/ran" | "/module-ran" => respond(reply, "text/plain", ""),
            _ => panic!("unexpected path {path}"),
        }
        if !released
            && seen.iter().any(|path| path == "/script")
            && seen.iter().any(|path| path == "/module")
        {
            respond(
                style.take().unwrap(),
                "text/css",
                "body{color:rgb(12,34,56)}",
            );
            released = true;
        }
        if seen.len() == 8 {
            connection.graceful_shutdown();
        }
    }
    seen
}
#[tokio::test(flavor = "current_thread")]
async fn classic_request_precedes_speculative_module_on_a_shared_h2_connection() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let oracle: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../harness/detection/fixtures/parser-frame-admission-chrome156.json"
        ))
        .unwrap();
        use sha2::{Digest, Sha256};
        assert_eq!(
            oracle["sourceSha256"],
            format!(
                "{:x}",
                Sha256::digest(include_bytes!(
                    "../../../../harness/detection/parser-frame-admission-chrome.mjs"
                ))
            )
        );
        let chrome = oracle["requests"].as_array().unwrap();
        assert!(
            chrome.iter().position(|path| path == "/script")
                < chrome.iter().position(|path| path == "/module")
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("https://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(server(listener));
        let hints = ClientHints::with_trust_anchor(include_bytes!("csp_report_cert.der").to_vec());
        net::fetch_html(
            &format!("{base}warm"),
            FetchOptions {
                client_hints: Some(&hints),
                allow_non_html: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut page = PageSession::open_with_request_state(
            oracle["html"].as_str().unwrap(),
            &base,
            "",
            "",
            8000,
            "",
            hints,
        )
        .await
        .unwrap();
        let requests = server.await.unwrap();
        let mut actual_paths = requests.clone();
        actual_paths.sort_unstable();
        assert_eq!(
            actual_paths,
            [
                "/frame",
                "/image",
                "/module",
                "/module-ran",
                "/ran",
                "/script",
                "/style",
                "/warm"
            ]
        );
        assert!(
            requests
                .iter()
                .position(|path| path == "/script")
                .expect("classic request")
                < requests
                    .iter()
                    .position(|path| path == "/module")
                    .expect("module request"),
            "speculative module overtook earlier parser classic: {requests:?}"
        );
        assert_eq!(
            page.eval_json_expression("results").await.unwrap(),
            "[\"classic\",\"after\",\"module\"]"
        );
        page.close();
    })
    .await
    .unwrap();
}

#![cfg(feature = "impersonate")]

use std::{collections::BTreeMap, sync::Arc, time::Duration};
use turbo_surf_core::{
    net::{self, FetchOptions},
    request_context::{ClientHints, RequestContext},
};

const CERT: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_cert.der");
const KEY: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_key.der");

#[tokio::test]
async fn negotiated_http2_keeps_browser_and_authored_priority_headers() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let oracle: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/priority_negotiation_chrome156.json"))
                .unwrap();
        let navigation = oracle["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|request| request["kind"] == "nav")
            .unwrap();
        let browser_priority = navigation["headers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|header| header[0] == "priority")
            .unwrap()[1]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(browser_priority, "u=0, i");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("https://{}", listener.local_addr().unwrap());
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(CERT.to_vec())],
            rustls::pki_types::PrivatePkcs8KeyDer::from(KEY.to_vec()).into(),
        )
        .unwrap();
        tls.alpn_protocols = vec![b"h2".to_vec()];
        let (seen, mut received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let socket = tokio_rustls::TlsAcceptor::from(Arc::new(tls))
                .accept(socket)
                .await
                .unwrap();
            assert_eq!(socket.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
            let mut connection = h2::server::handshake(socket).await.unwrap();
            while let Some(request) = connection.accept().await {
                let (request, mut response) = request.unwrap();
                seen.send(request).unwrap();
                response
                    .send_response(http::Response::new(()), true)
                    .unwrap();
            }
        });
        let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
        for (path, authored) in [
            ("/cold", None),
            ("/pooled", None),
            ("/authored", Some("u=0")),
        ] {
            let headers = authored
                .map(|value| BTreeMap::from([("PrIoRiTy".into(), value.into())]))
                .unwrap_or_default();
            net::fetch_html(
                &format!("{origin}{path}"),
                FetchOptions {
                    context: Some(RequestContext::navigation(None, true)),
                    client_hints: Some(&hints),
                    allow_non_html: true,
                    headers,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let request = received.recv().await.unwrap();
            assert_eq!(request.uri().path(), path);
            assert_eq!(request.version(), http::Version::HTTP_2);
            assert_eq!(
                request.headers()["priority"],
                authored.unwrap_or(&browser_priority)
            );
            assert!(!request.headers().contains_key("connection"));
        }
        server.abort();
    })
    .await
    .unwrap();
}

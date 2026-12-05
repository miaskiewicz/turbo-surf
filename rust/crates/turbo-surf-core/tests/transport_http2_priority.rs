#![cfg(feature = "impersonate")]

use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::net::{self, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};

const CERT: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_cert.der");
const KEY: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_key.der");

#[tokio::test]
async fn negotiated_http2_uses_each_requests_weight_and_active_dependency() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let oracle: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/priority_authored_chrome156.json"))
                .unwrap();
        let fetch = oracle["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["protocol"] == "h2")
            .unwrap();
        assert!(fetch["headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h[0] == "priority" && h[1] == "u=0"));
        let fetch_weight =
            u8::try_from(fetch["streamPriority"]["weight"].as_u64().unwrap() - 1).unwrap();
        assert_eq!(fetch_weight, 219);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}/", listener.local_addr().unwrap());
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
            let mut socket = tokio_rustls::TlsAcceptor::from(Arc::new(tls))
                .accept(socket)
                .await
                .unwrap();
            let mut preface = [0; 24];
            socket.read_exact(&mut preface).await.unwrap();
            assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
            socket
                .write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            let expected = [
                (255, 0u32),
                (fetch_weight, 1),
                (146, 3),
                (255, 1),
                (fetch_weight, 3),
                (255, 7),
                (fetch_weight, 9),
            ];
            let mut requests = Vec::new();
            while requests.len() < expected.len() {
                let mut head = [0; 9];
                socket.read_exact(&mut head).await.unwrap();
                let length =
                    usize::from(head[0]) << 16 | usize::from(head[1]) << 8 | usize::from(head[2]);
                assert!(length <= 16_384);
                let mut data = vec![0; length];
                socket.read_exact(&mut data).await.unwrap();
                if head[3] == 4 && head[4] & 1 == 0 {
                    socket
                        .write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0])
                        .await
                        .unwrap();
                }
                if head[3] != 1 {
                    continue;
                }
                let id = u32::from_be_bytes(head[5..9].try_into().unwrap());
                let (weight, dependency) = expected[requests.len()];
                assert_eq!(id, requests.len() as u32 * 2 + 1);
                assert_eq!(head[4] & 0x20, 0x20, "HEADERS must contain priority");
                assert_eq!(data[4], weight);
                assert_eq!(
                    u32::from_be_bytes(data[..4].try_into().unwrap()),
                    dependency | 0x8000_0000
                );
                requests.push(id);
                seen.send(()).unwrap();
            }
            for id in requests {
                let mut response = vec![0, 0, 1, 1, 5];
                response.extend(id.to_be_bytes());
                response.push(0x88); // HPACK :status 200.
                socket.write_all(&response).await.unwrap();
            }
        });
        let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
        let mut tasks = Vec::new();
        for destination in [
            Destination::Document,
            Destination::Empty,
            Destination::Image,
            Destination::Document,
            Destination::Empty,
            Destination::Document,
            Destination::Empty,
        ] {
            let hints = hints.clone();
            let url = url.clone();
            tasks.push(tokio::spawn(async move {
                net::fetch_html(
                    &url,
                    FetchOptions {
                        context: Some(RequestContext::resource(
                            &url,
                            destination,
                            RequestMode::Cors,
                        )),
                        client_hints: Some(&hints),
                        allow_non_html: true,
                        headers: BTreeMap::from([("priority".into(), "u=0".into())]),
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
            }));
            received.recv().await.unwrap();
        }
        for task in tasks {
            assert_eq!(task.await.unwrap().status, 200);
        }
        server.await.unwrap();
    })
    .await
    .unwrap();
}

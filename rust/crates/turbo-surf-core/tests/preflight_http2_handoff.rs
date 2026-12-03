#![cfg(feature = "impersonate")]
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::net::{self, BeforeRequestFuture, BeforeRequestGuard, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};
const CERT: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_cert.der");
const KEY: &[u8] = include_bytes!("../../turbo-surf-render/tests/csp_report_key.der");
type Socket = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
async fn frame(socket: &mut Socket) -> (u8, u32, Vec<u8>) {
    let mut head = [0; 9];
    socket.read_exact(&mut head).await.unwrap();
    let length = usize::from(head[0]) << 16 | usize::from(head[1]) << 8 | usize::from(head[2]);
    assert!(length <= 16_384);
    let mut payload = vec![0; length];
    socket.read_exact(&mut payload).await.unwrap();
    (
        head[3],
        u32::from_be_bytes(head[5..9].try_into().unwrap()),
        payload,
    )
}
async fn request(socket: &mut Socket) -> (u32, u32) {
    loop {
        let (kind, id, payload) = frame(socket).await;
        if kind == 4 && !payload.is_empty() {
            socket
                .write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0])
                .await
                .unwrap();
        }
        if kind == 1 {
            let parent = u32::from_be_bytes(payload[..4].try_into().unwrap());
            assert_eq!(payload[4], 219);
            return (id, parent);
        }
    }
}
struct Server {
    url: String,
    task: tokio::task::JoinHandle<()>,
    actual: tokio::sync::oneshot::Receiver<()>,
}
async fn local_h2(held: bool) -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let acceptor = acceptor();
    let (sent, actual) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut socket = accept(&listener, &acceptor).await;
        assert_eq!(request(&mut socket).await, (1, 0x8000_0000));
        let mut reply = vec![0, 0, 1, 1, 4, 0, 0, 0, 1, 0x88];
        if !held {
            // One TLS record holds HEADERS and the complete preflight body.
            reply.extend([0, 0, 2, 0, 1, 0, 0, 0, 1, b'o', b'k']);
        }
        socket.write_all(&reply).await.unwrap();
        assert_eq!(request(&mut socket).await, (3, 0x8000_0001));
        let _ = sent.send(());
        if held {
            let mut resets = Vec::new();
            while resets.len() < 2 {
                let (kind, id, _) = frame(&mut socket).await;
                if kind == 3 {
                    resets.push(id);
                }
            }
            resets.sort();
            assert_eq!(resets, [1, 3]);
        } else {
            socket
                .write_all(&[0, 0, 1, 1, 5, 0, 0, 0, 3, 0x88])
                .await
                .unwrap();
        }
    });
    Server { url, task, actual }
}
#[tokio::test]
async fn preflight_headers_dispatch_put_before_buffered_end_stream() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let server = local_h2(false).await;
        let url = server.url;
        let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
        let context = RequestContext::resource(
            "https://source.test/",
            Destination::Empty,
            RequestMode::Cors,
        );
        let (_cancel, owner) = tokio::sync::watch::channel(false);
        let (finished, mut drained) = tokio::sync::mpsc::unbounded_channel();
        let before = |context, target: String, method, _| -> BeforeRequestFuture {
            authorize(
                context,
                target,
                method,
                hints.clone(),
                owner.clone(),
                finished.clone(),
            )
        };
        let response = net::fetch_stream(
            &url,
            FetchOptions {
                method: Some("PUT".into()),
                context: Some(context),
                before_request: Some(&before),
                client_hints: Some(&hints),
                allow_non_html: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        drained.recv().await.unwrap().unwrap();
        server.task.await.unwrap();
    })
    .await
    .unwrap();
}

fn authorize(
    context: RequestContext,
    target: String,
    method: String,
    hints: ClientHints,
    owner: tokio::sync::watch::Receiver<bool>,
    finished: tokio::sync::mpsc::UnboundedSender<Result<(), net::HttpError>>,
) -> BeforeRequestFuture {
    Box::pin(async move {
        let response = net::fetch_stream(
            &target,
            FetchOptions {
                method: Some("OPTIONS".into()),
                headers: BTreeMap::from([("access-control-request-method".into(), method)]),
                context: Some(context),
                client_hints: Some(&hints),
                allow_non_html: true,
                max_redirects: Some(0),
                ..Default::default()
            },
        )
        .await?;
        assert_eq!(response.status, 200);
        Ok(BeforeRequestGuard::new(move || {
            response.body.discard_in_background(
                owner,
                Arc::new(move |result| {
                    let _ = finished.send(result);
                }),
            )
        }))
    })
}

#[tokio::test]
async fn cancelling_actual_request_releases_held_preflight_and_actual_streams() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let server = local_h2(true).await;
        let url = server.url;
        let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
        let context = RequestContext::resource(
            "https://source.test/",
            Destination::Empty,
            RequestMode::Cors,
        );
        let (cancel, owner) = tokio::sync::watch::channel(false);
        let (finished, mut drained) = tokio::sync::mpsc::unbounded_channel();
        let caller = tokio::spawn(async move {
            let before = |context, target, method, _| {
                authorize(
                    context,
                    target,
                    method,
                    hints.clone(),
                    owner.clone(),
                    finished.clone(),
                )
            };
            net::fetch_stream(
                &url,
                FetchOptions {
                    method: Some("PUT".into()),
                    context: Some(context),
                    before_request: Some(&before),
                    client_hints: Some(&hints),
                    allow_non_html: true,
                    ..Default::default()
                },
            )
            .await
        });
        server.actual.await.unwrap();
        cancel.send_replace(true);
        caller.abort();
        assert!(matches!(caller.await, Err(error) if error.is_cancelled()));
        assert!(drained.recv().await.unwrap().is_err());
        server.task.await.unwrap();
    })
    .await
    .unwrap();
}

fn acceptor() -> tokio_rustls::TlsAcceptor {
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
    tokio_rustls::TlsAcceptor::from(Arc::new(tls))
}
async fn accept(
    listener: &tokio::net::TcpListener,
    acceptor: &tokio_rustls::TlsAcceptor,
) -> Socket {
    let (socket, _) = listener.accept().await.unwrap();
    let mut socket = acceptor.accept(socket).await.unwrap();
    let mut preface = [0; 24];
    socket.read_exact(&mut preface).await.unwrap();
    assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    socket
        .write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0])
        .await
        .unwrap();
    socket
}

async fn upload_waiting_on_manual_pool() -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let acceptor = acceptor();
    let (sent, first) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut manual = accept(&listener, &acceptor).await;
        assert_eq!(request(&mut manual).await, (1, 0x8000_0000));
        sent.send(()).unwrap();
        assert_eq!(request(&mut manual).await, (3, 0x8000_0001));
        manual
            .write_all(&[0, 0, 1, 1, 4, 0, 0, 0, 3, 0x88])
            .await
            .unwrap();
        let mut upload = accept(&listener, &acceptor).await;
        assert_eq!(request(&mut upload).await, (1, 0x8000_0000));
        // The already-issued GET unblocks the upload producer. Its reply must
        // progress while OPTIONS remains held on this separate manual pool.
        manual
            .write_all(&[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x88])
            .await
            .unwrap();
        let mut bytes = Vec::new();
        while bytes.len() < 8 {
            let (kind, id, payload) = frame(&mut upload).await;
            if kind == 0 {
                assert_eq!(id, 1);
                bytes.extend(payload);
            }
        }
        assert_eq!(bytes, b"released");
        upload
            .write_all(&[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x88])
            .await
            .unwrap();
        loop {
            let (kind, id, _) = frame(&mut manual).await;
            if kind == 3 {
                assert_eq!(id, 3);
                break;
            }
        }
    });
    (url, first, task)
}

#[tokio::test]
async fn upload_on_separate_pool_can_await_an_existing_manual_pool_response() {
    tokio::time::timeout(Duration::from_secs(3), async {
        let (url, first, server) = upload_waiting_on_manual_pool().await;
        let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
        let context = RequestContext::resource(
            "https://source.test/",
            Destination::Empty,
            RequestMode::Cors,
        );
        let get_hints = hints.clone();
        let get_url = url.clone();
        let get_context = context.clone();
        let get = tokio::spawn(async move {
            net::fetch_stream(
                &get_url,
                FetchOptions {
                    context: Some(get_context),
                    client_hints: Some(&get_hints),
                    allow_non_html: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap()
        });
        first.await.unwrap();
        let (sender, upload) = turbo_surf_core::upload::upload_channel(16);
        let producer = tokio::spawn(async move {
            assert_eq!(get.await.unwrap().status, 200);
            sender.write(b"released".to_vec()).await.unwrap();
            sender.finish();
        });
        let (cancel, owner) = tokio::sync::watch::channel(false);
        let (finished, mut drained) = tokio::sync::mpsc::unbounded_channel();
        let before = |context, target, method, _| {
            authorize(
                context,
                target,
                method,
                hints.clone(),
                owner.clone(),
                finished.clone(),
            )
        };
        let response = net::fetch_stream(
            &url,
            FetchOptions {
                method: Some("PUT".into()),
                context: Some(context),
                before_request: Some(&before),
                client_hints: Some(&hints),
                upload_body: Some(upload),
                allow_non_html: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        producer.await.unwrap();
        cancel.send_replace(true);
        assert!(drained.recv().await.unwrap().is_err());
        server.await.unwrap();
    })
    .await
    .expect("streaming uploads must not deadlock behind their manual-pool preflight");
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_dispatch_progresses_while_page_actor_is_blocked() {
    let (ready, listening) = tokio::sync::oneshot::channel();
    let (preflight, seen) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let (actual, received) = std::sync::mpsc::sync_channel(1);
    let server = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                ready
                    .send(format!("https://{}/", listener.local_addr().unwrap()))
                    .unwrap();
                let mut socket = accept(&listener, &acceptor()).await;
                let (options, _) = request(&mut socket).await;
                preflight.send(()).unwrap();
                released.await.unwrap();
                let mut reply = vec![0, 0, 1, 1, 4];
                reply.extend(options.to_be_bytes());
                reply.push(0x88);
                reply.extend([0, 0, 2, 0, 1]);
                reply.extend(options.to_be_bytes());
                reply.extend(b"ok");
                socket.write_all(&reply).await.unwrap();
                let observed =
                    tokio::time::timeout(Duration::from_millis(500), request(&mut socket)).await;
                let dispatched = observed.is_ok();
                if let Ok((id, parent)) = observed {
                    assert_eq!(parent, 0x8000_0000 | options);
                    let mut reply = vec![0, 0, 1, 1, 5];
                    reply.extend(id.to_be_bytes());
                    reply.push(0x88);
                    socket.write_all(&reply).await.unwrap();
                }
                actual.send(dispatched).unwrap();
            });
    });
    let url = listening.await.unwrap();
    let hints = ClientHints::with_client_builder(|| net::client_builder_with_trust(CERT));
    let (_cancel, owner) = tokio::sync::watch::channel(false);
    let (finished, _drained) = tokio::sync::mpsc::unbounded_channel();
    let caller = tokio::spawn(async move {
        let before = |context, target, method, _| {
            authorize(
                context,
                target,
                method,
                hints.clone(),
                owner.clone(),
                finished.clone(),
            )
        };
        net::fetch_stream(
            &url,
            FetchOptions {
                method: Some("PUT".into()),
                context: Some(RequestContext::resource(
                    "https://source.test/",
                    Destination::Empty,
                    RequestMode::Cors,
                )),
                before_request: Some(&before),
                client_hints: Some(&hints),
                allow_non_html: true,
                ..Default::default()
            },
        )
        .await
    });
    seen.await.unwrap();
    release.send(()).unwrap();
    // A synchronous guest task holds this single-thread actor after OPTIONS
    // arrived. The HTTP task must authorize and dispatch without polling it.
    let dispatched = received.recv_timeout(Duration::from_secs(2)).unwrap();
    server.join().unwrap();
    assert!(
        dispatched,
        "actual HTTP/2 request waited for the blocked page actor"
    );
    assert_eq!(caller.await.unwrap().unwrap().status, 200);
}

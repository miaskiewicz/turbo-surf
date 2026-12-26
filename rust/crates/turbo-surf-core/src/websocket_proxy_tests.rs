use super::*;
use std::time::Duration;

#[test]
fn pending_close_and_establishment_have_one_winner() {
    let cancelled = PendingOpen::default();
    assert!(cancelled.cancel());
    assert!(!cancelled.cancel());
    assert!(!cancelled.establish());
    let established = PendingOpen::default();
    assert!(established.establish());
    assert!(!established.establish());
    assert!(!established.cancel());
}

#[tokio::test]
async fn pending_close_is_observed_before_or_after_wait_registration() {
    let early = PendingOpen::default();
    assert!(early.cancel());
    tokio::time::timeout(Duration::from_secs(1), early.cancelled())
        .await
        .unwrap();
    let later = PendingOpen::default();
    let waiting = later.cancelled();
    tokio::pin!(waiting);
    assert!(
        std::future::poll_fn(|cx| {
            use std::future::Future;
            std::task::Poll::Ready(waiting.as_mut().poll(cx).is_pending())
        })
        .await
    );
    assert!(later.cancel());
    tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap();
}

#[tokio::test]
async fn close_before_opening_task_polls_never_dials_or_loses_cancellation() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let request = WsRequest {
        url: format!("ws://{}/", listener.local_addr().unwrap()),
        ..Default::default()
    };
    let (handle, mut events) = open(request);
    handle.send(WsCommand::Text("queued-before-open".into()));
    handle.send(WsCommand::Close(None, String::new()));
    assert_eq!(handle.opening.phase.load(Ordering::Acquire), 2);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap(),
        Some(WsEvent::Failed)
    );
    assert!(
        std::future::poll_fn(|cx| {
            std::task::Poll::Ready(listener.poll_accept(cx).is_pending())
        })
        .await
    );
    assert_eq!(events.recv().await, None);
}

#[cfg(unix)]
mod routed {
    use super::*;
    use crate::raw_proxy_test_support::{
        header, request_head, Outer, Proxy, Reply, Route, PROXY_CERT, PROXY_KEY,
    };
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::process::{Child, Command};
    use tokio::sync::oneshot;
    use tokio::task::JoinHandle;

    const BUDGET: Duration = Duration::from_secs(5);
    const OTHER_CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_other_cert.der");
    const OTHER_KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_other_key.der");
    const CHILD_TEST: &str = "websocket::proxy_tests::routed::proxy_child_entry";

    #[derive(Clone, Copy)]
    enum Tls {
        Plain,
        Trusted,
        Other,
        Hold,
    }
    #[derive(Clone, Copy)]
    enum Behavior {
        Echo,
        Deny,
        BadUpgrade,
        HoldUpgrade,
    }
    #[derive(Clone, Debug)]
    struct SeenOrigin {
        peer: SocketAddr,
        head: Option<String>,
        sni: Option<String>,
        tls_failed: bool,
        received: usize,
    }
    struct Origin {
        endpoint: SocketAddr,
        count: Arc<AtomicUsize>,
        observed: Option<oneshot::Receiver<SeenOrigin>>,
        task: Option<JoinHandle<SeenOrigin>>,
    }
    impl Drop for Origin {
        fn drop(&mut self) {
            if let Some(task) = self.task.take() {
                task.abort();
            }
        }
    }
    impl Origin {
        async fn start(tls: Tls, behavior: Behavior) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = listener.local_addr().unwrap();
            let count = Arc::new(AtomicUsize::new(0));
            let accepted = count.clone();
            let (sender, observed) = oneshot::channel();
            let task = tokio::spawn(async move {
                let (socket, peer) = listener.accept().await.unwrap();
                accepted.fetch_add(1, Ordering::SeqCst);
                origin_connection(socket, peer, tls, behavior, sender).await
            });
            Self {
                endpoint,
                count,
                observed: Some(observed),
                task: Some(task),
            }
        }
        fn target(&self, tls: Tls, host: &str) -> String {
            let scheme = if matches!(tls, Tls::Plain) {
                "ws"
            } else {
                "wss"
            };
            format!(
                "{scheme}://{host}:{}/socket?case=owned",
                self.endpoint.port()
            )
        }
        fn route(&self, host: &str) -> Route {
            Route {
                authority: format!("{host}:{}", self.endpoint.port()),
                target: self.endpoint,
            }
        }
        async fn observed(&mut self) -> SeenOrigin {
            tokio::time::timeout(BUDGET, self.observed.take().unwrap())
                .await
                .unwrap()
                .unwrap()
        }
        async fn finish(mut self) -> SeenOrigin {
            let mut task = self.task.take().unwrap();
            let result = tokio::time::timeout(BUDGET, &mut task).await;
            if result.is_err() {
                task.abort();
                let _ = task.await;
                panic!("owned WS origin deadline");
            }
            result.unwrap().unwrap()
        }
    }

    fn acceptor(other: bool) -> tokio_rustls::TlsAcceptor {
        let (cert, key) = if other {
            (OTHER_CERT, OTHER_KEY)
        } else {
            (PROXY_CERT, PROXY_KEY)
        };
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(cert.to_vec())],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.to_vec()).into(),
        )
        .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    }

    async fn drain(stream: &mut (impl AsyncRead + Unpin + ?Sized)) -> usize {
        let mut received = 0;
        let mut bytes = [0; 4096];
        loop {
            let read = stream.read(&mut bytes).await.unwrap();
            if read == 0 {
                return received;
            }
            received += read;
            assert!(received <= 65536, "held origin input bound");
        }
    }

    async fn hold_tls(
        mut socket: TcpStream,
        peer: SocketAddr,
        sender: oneshot::Sender<SeenOrigin>,
    ) -> SeenOrigin {
        let mut prefix = [0; 6];
        socket.read_exact(&mut prefix).await.unwrap();
        assert_eq!(prefix[0], 22);
        assert_eq!(prefix[1], 3);
        assert!(u16::from_be_bytes([prefix[3], prefix[4]]) > 0);
        let mut seen = SeenOrigin {
            peer,
            head: None,
            sni: None,
            tls_failed: false,
            received: prefix.len(),
        };
        let _ = sender.send(seen.clone());
        seen.received += drain(&mut socket).await;
        seen
    }

    async fn origin_connection(
        socket: TcpStream,
        peer: SocketAddr,
        tls: Tls,
        behavior: Behavior,
        sender: oneshot::Sender<SeenOrigin>,
    ) -> SeenOrigin {
        if matches!(tls, Tls::Hold) {
            return hold_tls(socket, peer, sender).await;
        }
        let (mut stream, sni): (Box<dyn Io>, _) = if matches!(tls, Tls::Plain) {
            (Box::new(socket), None)
        } else {
            let secured = acceptor(matches!(tls, Tls::Other)).accept(socket).await;
            let Ok(secured) = secured else {
                return SeenOrigin {
                    peer,
                    head: None,
                    sni: None,
                    tls_failed: true,
                    received: 0,
                };
            };
            let sni = secured.get_ref().1.server_name().map(str::to_owned);
            (Box::new(secured), sni)
        };
        let head = request_head(&mut stream).await.unwrap();
        let mut seen = SeenOrigin {
            peer,
            head: Some(head.clone()),
            sni,
            tls_failed: false,
            received: 0,
        };
        let _ = sender.send(seen.clone());
        match behavior {
            Behavior::Echo => exchange_frames(&mut stream, &head).await,
            Behavior::Deny => stream.write_all(b"HTTP/1.1 403 Denied\r\nContent-Length: 0\r\n\r\n").await.unwrap(),
            Behavior::BadUpgrade => stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: wrong\r\n\r\n").await.unwrap(),
            Behavior::HoldUpgrade => { seen.received = drain(&mut stream).await; return seen; }
        }
        let _ = stream.shutdown().await;
        seen
    }

    async fn client_frame(stream: &mut (impl AsyncRead + Unpin + ?Sized)) -> (u8, Vec<u8>) {
        let mut head = [0; 2];
        stream.read_exact(&mut head).await.unwrap();
        assert_ne!(head[1] & 0x80, 0, "real client frame must be masked");
        let size = usize::from(head[1] & 0x7f);
        assert!(size < 126);
        let mut mask = [0; 4];
        stream.read_exact(&mut mask).await.unwrap();
        let mut payload = vec![0; size];
        stream.read_exact(&mut payload).await.unwrap();
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index & 3];
        }
        (head[0] & 0x0f, payload)
    }

    async fn server_frame(
        stream: &mut (impl AsyncWrite + Unpin + ?Sized),
        opcode: u8,
        bytes: &[u8],
    ) {
        assert!(bytes.len() < 126);
        let mut data = vec![0x80 | opcode, bytes.len() as u8];
        data.extend_from_slice(bytes);
        stream.write_all(&data).await.unwrap();
    }

    async fn exchange_frames(stream: &mut Box<dyn Io>, head: &str) {
        let key = header(head, "Sec-WebSocket-Key").unwrap();
        let response = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\nSec-WebSocket-Protocol: chat\r\nSet-Cookie: accepted=1\r\n\r\n", accept_key(key));
        let mut combined = response.into_bytes();
        combined.extend_from_slice(b"\x81\x05early");
        stream.write_all(&combined).await.unwrap();
        assert_eq!(client_frame(stream).await, (TEXT, b"hi".to_vec()));
        server_frame(stream, TEXT, b"hi").await;
        assert_eq!(client_frame(stream).await, (BINARY, vec![1, 2, 3]));
        server_frame(stream, BINARY, &[1, 2, 3]).await;
        server_frame(stream, frame::PING, b"p").await;
        assert_eq!(client_frame(stream).await, (PONG, b"p".to_vec()));
        server_frame(stream, CLOSE, &[0x10, 0x04, b'o', b'k']).await;
        assert_eq!(client_frame(stream).await, (CLOSE, vec![0x10, 0x04]));
    }

    fn child(url: &str, proxy: &str, mode: &str, trust: &str) -> Child {
        let mut command = Command::new(std::env::current_exe().unwrap());
        for name in [
            "TURBO_SURF_PROXY",
            "TURBO_SURF_ALLOWED_ORIGINS",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            command.env_remove(name);
        }
        command
            .arg("--exact")
            .arg(CHILD_TEST)
            .arg("--ignored")
            .arg("--nocapture")
            .env("SURF_WS_PROXY_MODE", mode)
            .env("SURF_WS_PROXY_TARGET", url)
            .env("SURF_WS_PROXY_TRUST", trust)
            .env("TURBO_SURF_PROXY", proxy)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    async fn finish_child(mut child: Child) {
        drop(child.stdin.take());
        let mut stdout = child.stdout.take().unwrap().take(65537);
        let mut stderr = child.stderr.take().unwrap().take(65537);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let result = tokio::time::timeout(BUDGET, async {
            let (status, _, _) = tokio::try_join!(
                child.wait(),
                stdout.read_to_end(&mut out),
                stderr.read_to_end(&mut err)
            )
            .unwrap();
            status
        })
        .await;
        if result.is_err() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            panic!("isolated WS client deadline");
        }
        assert!(out.len() <= 65536 && err.len() <= 65536);
        assert!(
            result.unwrap().success(),
            "WS client failed: {} {}",
            String::from_utf8_lossy(&out),
            String::from_utf8_lossy(&err)
        );
    }

    async fn gate(child: &mut Child, byte: u8) {
        let input = child.stdin.as_mut().unwrap();
        input.write_all(&[byte]).await.unwrap();
        input.flush().await.unwrap();
    }

    async fn wait_gate(expected: u8) {
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut byte = [0];
            std::io::stdin().read_exact(&mut byte).unwrap();
            assert_eq!(byte, [expected]);
        })
        .await
        .unwrap();
    }

    async fn next(events: &mut UnboundedReceiver<WsEvent>) -> WsEvent {
        tokio::time::timeout(BUDGET, events.recv())
            .await
            .unwrap()
            .unwrap()
    }

    async fn client_exchange(
        handle: &WsHandle,
        events: &mut UnboundedReceiver<WsEvent>,
        queued: bool,
    ) {
        if queued {
            send_messages(handle);
        }
        let WsEvent::Open(accepted) = next(events).await else {
            panic!("expected real upgrade");
        };
        assert_eq!(accepted.protocol, "chat");
        assert_eq!(accepted.set_cookies, ["accepted=1"]);
        if !queued {
            send_messages(handle);
        }
        let mut observed = [false; 5];
        for _ in 0..16 {
            let event = next(events).await;
            if let WsEvent::Closed {
                clean,
                code,
                reason,
            } = event
            {
                assert!(clean);
                assert_eq!(code, 4100);
                assert_eq!(reason, "ok");
                assert_eq!(observed, [true; 5]);
                return;
            }
            observe_event(event, &mut observed);
        }
        panic!("bounded frame sequence did not finish");
    }

    fn send_messages(handle: &WsHandle) {
        handle.send(WsCommand::Text("hi".into()));
        handle.send(WsCommand::Binary(vec![1, 2, 3]));
    }

    fn observe_event(event: WsEvent, flags: &mut [bool; 5]) {
        match event {
            WsEvent::Text(text) if text == "early" => flags[0] = true,
            WsEvent::Text(text) => {
                assert_eq!(text, "hi");
                flags[1] = true;
            }
            WsEvent::Binary(bytes) => {
                assert_eq!(bytes, [1, 2, 3]);
                flags[2] = true;
            }
            WsEvent::Sent(2) => flags[3] = true,
            WsEvent::Sent(3) => flags[4] = true,
            other => panic!("unexpected WS event {other:?}"),
        }
    }

    #[tokio::test]
    #[ignore = "subprocess fixture"]
    async fn proxy_child_entry() {
        let mode = std::env::var("SURF_WS_PROXY_MODE").expect("subprocess fixture mode");
        let anchor = match std::env::var("SURF_WS_PROXY_TRUST").unwrap().as_str() {
            "proxy" => Some(PROXY_CERT.to_vec()),
            "other" => Some(OTHER_CERT.to_vec()),
            "bad" => Some(b"not a certificate".to_vec()),
            "none" => None,
            _ => panic!("unknown test trust"),
        };
        let request = WsRequest {
            url: std::env::var("SURF_WS_PROXY_TARGET").unwrap(),
            origin: "https://document.example.test".into(),
            protocols: vec!["chat".into()],
            user_agent: "owned-ws-client".into(),
            accept_language: "en-US".into(),
            cookie: "session=origin-only".into(),
            trust_anchor: anchor,
        };
        let (handle, mut events) = open(request);
        match mode.as_str() {
            "echo" | "queued" => client_exchange(&handle, &mut events, mode == "queued").await,
            "failed" => assert_eq!(next(&mut events).await, WsEvent::Failed),
            "close" | "drop" | "deadline" => cancel_client(handle, &mut events, &mode).await,
            _ => panic!("unknown test mode"),
        }
    }

    async fn cancel_client(handle: WsHandle, events: &mut UnboundedReceiver<WsEvent>, mode: &str) {
        wait_gate(b'1').await;
        let mut retained = Some(handle);
        match mode {
            "drop" => {
                drop(retained.take());
                assert_eq!(
                    tokio::time::timeout(BUDGET, events.recv()).await.unwrap(),
                    None
                );
            }
            "close" => {
                retained
                    .as_ref()
                    .unwrap()
                    .send(WsCommand::Close(None, String::new()));
                assert_eq!(next(events).await, WsEvent::Failed);
            }
            "deadline" => {
                tokio::time::pause();
                tokio::time::advance(OPENING_TIMEOUT + Duration::from_millis(1)).await;
                assert_eq!(next(events).await, WsEvent::Failed);
            }
            _ => unreachable!(),
        }
        wait_gate(b'2').await;
        drop(retained);
    }

    fn authenticated(proxy: &Proxy) -> String {
        proxy.url().replacen("://", "://user:p%3Aass@", 1)
    }

    fn assert_hops(
        origin: &SeenOrigin,
        proxy: &crate::raw_proxy_test_support::Observation,
        tls: bool,
    ) {
        assert_eq!(
            proxy.upstream,
            Some(origin.peer),
            "origin must be reached by the proxy relay"
        );
        assert!(proxy.head.starts_with("CONNECT localhost:"));
        assert_eq!(header(&proxy.head, "Cookie"), None);
        assert_eq!(header(&proxy.head, "Origin"), None);
        assert_eq!(
            header(&proxy.head, "Proxy-Authorization"),
            Some("Basic dXNlcjpwOmFzcw==")
        );
        let head = origin.head.as_ref().unwrap();
        assert!(head.starts_with("GET /socket?case=owned HTTP/1.1\r\n"));
        assert_eq!(header(head, "Cookie"), Some("session=origin-only"));
        assert_eq!(
            header(head, "Origin"),
            Some("https://document.example.test")
        );
        assert_eq!(header(head, "User-Agent"), Some("owned-ws-client"));
        assert_eq!(header(head, "Proxy-Authorization"), None);
        assert_eq!(origin.sni.as_deref(), tls.then_some("localhost"));
        assert!(!origin.tls_failed);
    }

    async fn proxy_finished(proxy: Proxy, abrupt_tls_allowed: bool) {
        match proxy.finish().await {
            Ok(done) => {
                assert_eq!(done.accepted, 1);
                assert!(done.peer_eof);
            }
            Err(error) if abrupt_tls_allowed => {
                let lower = error.to_ascii_lowercase();
                assert!(
                    lower.contains("close_notify")
                        || lower.contains("reset")
                        || lower.contains("broken pipe"),
                    "unexpected proxy error: {error}"
                );
            }
            Err(error) => panic!("proxy did not retire: {error}"),
        }
    }

    #[tokio::test]
    async fn real_ws_and_wss_frames_cross_http_and_https_proxies() {
        for (tls, outer, queued) in [
            (Tls::Plain, Outer::Plain, false),
            (Tls::Plain, Outer::Tls, true),
            (Tls::Trusted, Outer::Plain, true),
            (Tls::Trusted, Outer::Tls, false),
        ] {
            let mut origin = Origin::start(tls, Behavior::Echo).await;
            let mut proxy = Proxy::start(origin.route("localhost"), outer, Reply::Relay).await;
            let request = origin.target(tls, "localhost");
            finish_child(child(
                &request,
                &authenticated(&proxy),
                if queued { "queued" } else { "echo" },
                "proxy",
            ))
            .await;
            let origin_seen = origin.observed().await;
            let proxy_seen = proxy.observed().await;
            assert_hops(&origin_seen, &proxy_seen, !matches!(tls, Tls::Plain));
            assert_eq!(
                proxy_seen.outer_sni.as_deref(),
                matches!(outer, Outer::Tls).then_some("localhost")
            );
            let completed = origin.finish().await;
            assert_eq!(completed.head, origin_seen.head);
            proxy_finished(proxy, matches!(outer, Outer::Tls)).await;
        }
    }

    #[tokio::test]
    async fn proxy_and_target_tls_failures_keep_their_trust_and_name_boundaries() {
        let origin = Origin::start(Tls::Plain, Behavior::Echo).await;
        let proxy = Proxy::start(origin.route("localhost"), Outer::Tls, Reply::Relay).await;
        finish_child(child(
            &origin.target(Tls::Plain, "localhost"),
            &proxy.url(),
            "failed",
            "other",
        ))
        .await;
        assert_eq!(origin.count.load(Ordering::SeqCst), 0);
        assert!(proxy.finish().await.unwrap_err().contains("TLS"));
        drop(origin);
        for (tls, host, trust) in [
            (Tls::Other, "localhost", "proxy"),
            (Tls::Trusted, "wrong.invalid", "proxy"),
            (Tls::Trusted, "localhost", "bad"),
        ] {
            let origin = Origin::start(tls, Behavior::Echo).await;
            let proxy = Proxy::start(origin.route(host), Outer::Plain, Reply::Relay).await;
            finish_child(child(
                &origin.target(tls, host),
                &proxy.url(),
                "failed",
                trust,
            ))
            .await;
            if trust == "bad" {
                assert_eq!(origin.count.load(Ordering::SeqCst), 0);
                drop(proxy);
            } else {
                let failed = origin.finish().await;
                assert!(failed.tls_failed);
                assert!(failed.head.is_none());
                proxy_finished(proxy, true).await;
            }
        }
    }

    #[tokio::test]
    async fn refused_or_malformed_connect_and_upgrade_never_publish_open() {
        for reply in [
            Reply::Reject(407),
            Reply::Bytes(b"invalid proxy reply\r\n\r\n".to_vec()),
        ] {
            let origin = Origin::start(Tls::Plain, Behavior::Echo).await;
            let mut proxy = Proxy::start(origin.route("localhost"), Outer::Plain, reply).await;
            finish_child(child(
                &origin.target(Tls::Plain, "localhost"),
                &authenticated(&proxy),
                "failed",
                "proxy",
            ))
            .await;
            assert_eq!(origin.count.load(Ordering::SeqCst), 0);
            assert!(proxy
                .observed()
                .await
                .head
                .starts_with("CONNECT localhost:"));
            proxy_finished(proxy, false).await;
        }
        for behavior in [Behavior::Deny, Behavior::BadUpgrade] {
            let origin = Origin::start(Tls::Plain, behavior).await;
            let proxy = Proxy::start(origin.route("localhost"), Outer::Plain, Reply::Relay).await;
            finish_child(child(
                &origin.target(Tls::Plain, "localhost"),
                &proxy.url(),
                "failed",
                "proxy",
            ))
            .await;
            assert!(origin.finish().await.head.is_some());
            proxy_finished(proxy, false).await;
        }
    }

    #[derive(Clone, Copy)]
    enum Phase {
        ProxyTls,
        Connect,
        TargetTls,
        Upgrade,
    }

    async fn cancel_phase(phase: Phase, mode: &str) {
        let tls = if matches!(phase, Phase::TargetTls) {
            Tls::Hold
        } else {
            Tls::Plain
        };
        let behavior = if matches!(phase, Phase::Upgrade) {
            Behavior::HoldUpgrade
        } else {
            Behavior::Echo
        };
        let mut origin = Origin::start(tls, behavior).await;
        let outer = if matches!(phase, Phase::ProxyTls) {
            Outer::HoldTls
        } else {
            Outer::Plain
        };
        let reply = if matches!(phase, Phase::Connect) {
            Reply::Hold
        } else {
            Reply::Relay
        };
        let mut proxy = Proxy::start(origin.route("localhost"), outer, reply).await;
        let mut client = child(
            &origin.target(tls, "localhost"),
            &proxy.url(),
            mode,
            "proxy",
        );
        let proxy_seen = proxy.observed().await;
        if matches!(phase, Phase::TargetTls | Phase::Upgrade) {
            let observed = origin.observed().await;
            assert_eq!(proxy_seen.upstream, Some(observed.peer));
            if matches!(phase, Phase::TargetTls) {
                assert!(observed.received > 0);
            } else {
                assert!(observed.head.is_some());
            }
        }
        gate(&mut client, b'1').await;
        assert!(
            client.try_wait().unwrap().is_none(),
            "client must stay alive for retirement proof"
        );
        if matches!(phase, Phase::TargetTls | Phase::Upgrade) {
            let completed = origin.finish().await;
            if matches!(phase, Phase::Upgrade) {
                assert_eq!(
                    completed.received, 0,
                    "opening Close must not write a WS frame"
                );
            }
        } else {
            assert_eq!(origin.count.load(Ordering::SeqCst), 0);
            drop(origin);
        }
        let completed = proxy.finish().await.unwrap();
        assert!(completed.peer_eof);
        if matches!(phase, Phase::ProxyTls) {
            assert!(completed.client_to_origin > 0);
        }
        assert!(
            client.try_wait().unwrap().is_none(),
            "process exit must not supply peer EOF"
        );
        gate(&mut client, b'2').await;
        finish_child(client).await;
    }

    #[tokio::test]
    async fn close_drops_each_actual_opening_socket_phase_without_open_event() {
        for phase in [
            Phase::ProxyTls,
            Phase::Connect,
            Phase::TargetTls,
            Phase::Upgrade,
        ] {
            cancel_phase(phase, "close").await;
        }
    }

    #[tokio::test]
    async fn owner_drop_retires_each_actual_opening_socket_phase() {
        for phase in [
            Phase::ProxyTls,
            Phase::Connect,
            Phase::TargetTls,
            Phase::Upgrade,
        ] {
            cancel_phase(phase, "drop").await;
        }
    }

    #[tokio::test]
    async fn one_opening_deadline_covers_each_actual_stalled_phase() {
        for phase in [
            Phase::ProxyTls,
            Phase::Connect,
            Phase::TargetTls,
            Phase::Upgrade,
        ] {
            cancel_phase(phase, "deadline").await;
        }
    }
}

#[tokio::test]
async fn close_after_establishment_queues_the_real_close_payload_without_canceling_open() {
    // Command mapping only. Routed tests prove actual socket retirement.
    let opening = Arc::new(PendingOpen::default());
    assert!(opening.establish());
    let (commands, mut outbound) = unbounded_channel();
    let task = tokio::spawn(std::future::pending::<()>());
    let handle = WsHandle {
        commands,
        task,
        opening: opening.clone(),
    };
    handle.send(WsCommand::Close(Some(1000), "done".into()));
    let Some(Outbound::Close(payload)) = outbound.recv().await else {
        panic!("established Close was lost");
    };
    assert_eq!(payload, [3, 232, b'd', b'o', b'n', b'e']);
    assert_eq!(opening.phase.load(Ordering::Acquire), 1);
    drop(handle);
    assert!(outbound.recv().await.is_none());
}

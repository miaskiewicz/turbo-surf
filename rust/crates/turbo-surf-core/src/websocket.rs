//! Native WebSocket client (RFC 6455 over HTTP/1.1, `ws:` and `wss:`) for the render
//! tier's `WebSocket`/`WebSocketStream`. The opening handshake is written byte for
//! byte in Chrome 156's header order and casing (measured against a localhost server,
//! harness/detection/fixtures/network-transports-chrome156.json); the response is
//! validated the way Chrome fails a connection (status, Upgrade/Connection, accept key,
//! unrequested subprotocol or extension). `permessage-deflate` is offered like Chrome
//! and honored when the server accepts it. Each connection runs on its own tokio task;
//! the owner exchanges [`WsCommand`]s and [`WsEvent`]s over channels, and dropping the
//! [`WsHandle`] tears the connection down.
#[cfg(feature = "impersonate")]
use crate::http_backend as http;
use crate::raw_proxy::{BoxStream, Io};
pub use crate::websocket_frame::ProtocolError;
use crate::websocket_frame::{
    self as frame, Assembler, Deflater, Inbound, RawFrame, BINARY, CLOSE, PONG, TEXT,
};
use base64::Engine;
use sha1::{Digest, Sha1};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Notify;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_RESPONSE_HEAD: usize = 64 * 1024;
const OPENING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a clean close waits for the server to drop TCP after the close frames.
const CLOSE_LINGER: std::time::Duration = std::time::Duration::from_secs(2);
/// How long the client waits for the server's close frame after sending its own
/// (Chrome 156's closing-handshake timeout: #178). On elapse the connection is
/// forced closed abnormally (code 1006, wasClean=false).
const CLOSE_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The opening handshake inputs the embedder resolves (cookies, identity, origin).
#[derive(Clone, Debug, Default)]
pub struct WsRequest {
    /// Absolute `ws:`/`wss:` URL without a fragment.
    pub url: String,
    /// Serialized origin of the creating document.
    pub origin: String,
    pub protocols: Vec<String>,
    pub user_agent: String,
    pub accept_language: String,
    /// `Cookie` header value; omitted when empty.
    pub cookie: String,
    /// Host transport trust anchor for proxy and target TLS; names are verified separately.
    pub trust_anchor: Option<Vec<u8>>,
}

/// The server's accepted handshake.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WsAccepted {
    pub protocol: String,
    pub extensions: String,
    /// `Set-Cookie` lines of the 101 response, for the embedder's jar.
    pub set_cookies: Vec<String>,
}

/// What the connection reports, in order.
#[derive(Debug, PartialEq)]
pub enum WsEvent {
    Open(WsAccepted),
    Text(String),
    Binary(Vec<u8>),
    /// Application bytes of one message left the buffer (`bufferedAmount` drains).
    Sent(usize),
    /// The connection ended: `clean` after a closing handshake, else code 1006.
    Closed {
        clean: bool,
        code: u16,
        reason: String,
    },
    /// The connection failed (handshake or protocol error): an error then a 1006 close.
    Failed,
}

/// What the owner asks of the connection.
#[derive(Debug)]
pub enum WsCommand {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<u16>, String),
}

/// A live connection. Dropping it aborts the task and closes the socket.
pub struct WsHandle {
    commands: UnboundedSender<Outbound>,
    task: tokio::task::JoinHandle<()>,
    opening: Arc<PendingOpen>,
}

impl WsHandle {
    /// Queues a command; ignored once the connection is gone.
    pub fn send(&self, command: WsCommand) {
        let outbound = match command {
            WsCommand::Text(text) => Outbound::Message(TEXT, text.into_bytes()),
            WsCommand::Binary(bytes) => Outbound::Message(BINARY, bytes),
            WsCommand::Close(code, reason) => {
                if self.opening.cancel() {
                    return;
                }
                Outbound::Close(frame::close_payload(code, &reason))
            }
        };
        let _ = self.commands.send(outbound);
    }
}

impl Drop for WsHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct PendingOpen {
    phase: AtomicU8,
    changed: Notify,
    deadline: tokio::time::Instant,
}

impl Default for PendingOpen {
    fn default() -> Self {
        Self {
            phase: AtomicU8::new(0),
            changed: Notify::new(),
            deadline: tokio::time::Instant::now() + OPENING_TIMEOUT,
        }
    }
}

impl PendingOpen {
    fn cancel(&self) -> bool {
        if self
            .phase
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        self.changed.notify_one();
        true
    }
    fn establish(&self) -> bool {
        self.phase
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    async fn cancelled(&self) {
        if self.phase.load(Ordering::Acquire) != 2 {
            self.changed.notified().await;
        }
    }
}

enum Outbound {
    Message(u8, Vec<u8>),
    Pong(Vec<u8>),
    Close(Vec<u8>),
}

/// Starts connecting on the current tokio runtime; events arrive on the receiver,
/// which reports `None` once the connection task is gone.
pub fn open(request: WsRequest) -> (WsHandle, UnboundedReceiver<WsEvent>) {
    let network = crate::network_conditions::NetworkConditions::default();
    let network = match crate::network_policy::current_access() {
        Some(access) => network.with_access(access),
        None => network,
    };
    open_with_network_conditions(request, network)
}

/// Browser-owned connectivity affects new handshakes and pauses established
/// frame delivery; changing it never opens or replays a different connection.
pub fn open_with_network_conditions(
    request: WsRequest,
    network: crate::network_conditions::NetworkConditions,
) -> (WsHandle, UnboundedReceiver<WsEvent>) {
    let (commands, outbound) = unbounded_channel();
    let (events_tx, events) = unbounded_channel();
    let loopback = commands.clone();
    let opening = Arc::new(PendingOpen::default());
    let pending = opening.clone();
    let task = tokio::spawn(async move {
        run(request, loopback, outbound, events_tx, network, pending).await;
    });
    (
        WsHandle {
            commands,
            task,
            opening,
        },
        events,
    )
}

async fn run(
    request: WsRequest,
    loopback: UnboundedSender<Outbound>,
    outbound: UnboundedReceiver<Outbound>,
    events: UnboundedSender<WsEvent>,
    network: crate::network_conditions::NetworkConditions,
    opening: Arc<PendingOpen>,
) {
    if crate::network_policy::check(&request.url).is_err()
        || network.check_url(&request.url).is_err()
    {
        let _ = events.send(WsEvent::Failed);
        return;
    }
    let Ok((stream, accepted, leftover)) = opening_handshake(&request, &network, &opening).await
    else {
        let _ = events.send(WsEvent::Failed);
        return;
    };
    if !opening.establish() {
        let _ = events.send(WsEvent::Failed);
        return;
    }
    let deflate = frame::parse_extensions(&accepted.extensions).ok().flatten();
    let _ = events.send(WsEvent::Open(accepted));
    let (read, write) = tokio::io::split(stream);
    let reader = std::io::Cursor::new(leftover).chain(read);
    let closing = Arc::new(AtomicBool::new(false));
    let close_sent = Arc::new(Notify::new());
    let session = Session {
        network: network.clone(),
        events: events.clone(),
        loopback,
        closing: closing.clone(),
        close_sent: close_sent.clone(),
    };
    let writer = Writer {
        network,
        deflater: deflate.and_then(Deflater::new),
        events,
        closing,
        close_sent,
    };
    tokio::select! {
        _ = session.read(reader, Assembler::new(deflate)) => {}
        _ = writer.run(write, outbound) => {}
    }
}

async fn opening_handshake(
    request: &WsRequest,
    network: &crate::network_conditions::NetworkConditions,
    opening: &PendingOpen,
) -> Result<(BoxStream, WsAccepted, Vec<u8>), ProtocolError> {
    let operation = async {
        let connected = handshake(request).await?;
        if network.is_offline() {
            network.wait_online().await;
        }
        Ok(connected)
    };
    tokio::select! {
        biased;
        _ = opening.cancelled() => Err(ProtocolError("opening cancelled")),
        outcome = tokio::time::timeout_at(opening.deadline, operation) => {
            outcome.map_err(|_| ProtocolError("opening deadline exceeded"))?
        }
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
        .expect("system randomness");
    bytes
}

/// `Sec-WebSocket-Accept` for a key.
pub fn accept_key(key: &str) -> String {
    let digest = Sha1::digest(format!("{key}{GUID}").as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

/// The request head in Chrome 156's order and casing.
pub fn handshake_head(request: &WsRequest, url: &url::Url, key: &str) -> String {
    let host = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_owned(),
    };
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let mut lines = vec![
        format!("GET {path} HTTP/1.1"),
        format!("Host: {host}"),
        "Connection: Upgrade".into(),
        "Pragma: no-cache".into(),
        "Cache-Control: no-cache".into(),
        format!("User-Agent: {}", request.user_agent),
        "Upgrade: websocket".into(),
        format!("Origin: {}", request.origin),
        "Sec-WebSocket-Version: 13".into(),
        "Accept-Encoding: gzip, deflate, br, zstd".into(),
    ];
    if !request.accept_language.is_empty() {
        lines.push(format!("Accept-Language: {}", request.accept_language));
    }
    if !request.cookie.is_empty() {
        lines.push(format!("Cookie: {}", request.cookie));
    }
    lines.push(format!("Sec-WebSocket-Key: {key}"));
    lines.push("Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits".into());
    if !request.protocols.is_empty() {
        lines.push(format!(
            "Sec-WebSocket-Protocol: {}",
            request.protocols.join(", ")
        ));
    }
    format!("{}\r\n\r\n", lines.join("\r\n"))
}

async fn handshake(
    request: &WsRequest,
) -> Result<(Box<dyn Io>, WsAccepted, Vec<u8>), ProtocolError> {
    crate::network_policy::check(&request.url).map_err(ProtocolError)?;
    let url = url::Url::parse(&request.url).map_err(|_| ProtocolError("invalid URL"))?;
    let key = base64::engine::general_purpose::STANDARD.encode(random::<16>());
    let head = handshake_head(request, &url, &key);
    let (stream, response, leftover) = if url.scheme() == "wss" {
        tls_handshake(&url, &head, request.trust_anchor.as_deref()).await?
    } else {
        plain_handshake(&url, &head, request.trust_anchor.as_deref()).await?
    };
    let accepted = validate_response(&response, &key, &request.protocols)?;
    Ok((stream, accepted, leftover))
}

type Handshake = (Box<dyn Io>, String, Vec<u8>);

async fn transport_connect(
    url: &url::Url,
    anchor: Option<&[u8]>,
) -> Result<BoxStream, ProtocolError> {
    crate::raw_proxy::connect(url.as_str(), anchor)
        .await
        .map_err(|_| ProtocolError("connect failed"))
}

/// Writes the head byte for byte and reads the response head off the same stream.
async fn raw_handshake(mut stream: Box<dyn Io>, head: &str) -> Result<Handshake, ProtocolError> {
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| ProtocolError("write failed"))?;
    let (response, leftover) = read_head(&mut stream).await?;
    Ok((stream, response, leftover))
}

/// `ws:`: the head goes out byte for byte on a plain TCP stream.
async fn plain_handshake(
    url: &url::Url,
    head: &str,
    anchor: Option<&[u8]>,
) -> Result<Handshake, ProtocolError> {
    raw_handshake(transport_connect(url, anchor).await?, head).await
}

/// `wss:` on the rustls backend (`--no-default-features`), which has no Chrome
/// transport to ride (#189): rustls's own ClientHello offering ALPN `http/1.1`, and
/// the head written byte for byte as on `ws:` (an HTTP client would recase it and
/// add its own defaults).
#[cfg(not(feature = "impersonate"))]
async fn tls_handshake(
    url: &url::Url,
    head: &str,
    anchor: Option<&[u8]>,
) -> Result<Handshake, ProtocolError> {
    let host = url.host_str().ok_or(ProtocolError("missing host"))?;
    let name = rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_owned())
        .map_err(|_| ProtocolError("invalid server name"))?;
    let config = rustls_config(anchor)?;
    let tcp = transport_connect(url, anchor).await?;
    let tls = tokio_rustls::TlsConnector::from(config)
        .connect(name, tcp)
        .await
        .map_err(|_| ProtocolError("TLS handshake failed"))?;
    raw_handshake(Box::new(tls), head).await
}

#[cfg(not(feature = "impersonate"))]
fn rustls_config(anchor: Option<&[u8]>) -> Result<Arc<rustls::ClientConfig>, ProtocolError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(der) = anchor {
        roots
            .add(rustls::pki_types::CertificateDer::from(der.to_vec()))
            .map_err(|_| ProtocolError("invalid trust anchor"))?;
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| ProtocolError("TLS configuration"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    // A WebSocket handshake is HTTP/1.1; Chrome offers only that protocol here.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// `wss:` rides surf's https transport (#179), so the ClientHello is the Chrome one
/// every https request sends. The HTTP/1.1 request version is what Chrome's WebSocket
/// stack asks of TLS: ALPN `http/1.1` only. The head keeps Chrome's order and casing;
/// the response's upgraded stream carries any bytes read past the 101 head.
#[cfg(feature = "impersonate")]
async fn tls_handshake(
    url: &url::Url,
    head: &str,
    anchor: Option<&[u8]>,
) -> Result<Handshake, ProtocolError> {
    let mut target = url.clone();
    target
        .set_scheme("https")
        .map_err(|_| ProtocolError("invalid URL"))?;
    let response = send_upgrade(&wss_client(anchor)?, target.as_str(), head).await?;
    // Anything but 101 fails the connection (validate_response would say the same).
    if response.status().as_u16() != 101 {
        return Err(ProtocolError("unexpected status"));
    }
    let mut lines = vec![format!(
        "{:?} {} {}",
        response.version(),
        response.status().as_u16(),
        response.status().canonical_reason().unwrap_or("")
    )];
    for (name, value) in response.headers() {
        lines.push(format!("{name}: {}", value.to_str().unwrap_or("")));
    }
    let response_head = format!("{}\r\n\r\n", lines.join("\r\n"));
    let upgraded = response
        .upgrade()
        .await
        .map_err(|_| ProtocolError("upgrade failed"))?;
    Ok((Box::new(upgraded), response_head, Vec::new()))
}

#[cfg(feature = "impersonate")]
fn wss_client(anchor: Option<&[u8]>) -> Result<http::Client, ProtocolError> {
    crate::net::websocket_client_builder(anchor)
        .map_err(|_| ProtocolError("invalid trust anchor"))?
        .build()
        .map_err(|_| ProtocolError("TLS configuration"))
}

#[cfg(feature = "impersonate")]
async fn send_upgrade(
    client: &http::Client,
    url: &str,
    head: &str,
) -> Result<http::Response, ProtocolError> {
    let mut headers = http::header::HeaderMap::new();
    let mut names = Vec::new();
    for line in head.split("\r\n").skip(1).filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(": ").ok_or(ProtocolError("invalid head"))?;
        let header = http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ProtocolError("invalid header"))?;
        let value = http::header::HeaderValue::from_str(value)
            .map_err(|_| ProtocolError("invalid header"))?;
        headers.append(header, value);
        names.push(name.to_owned());
    }
    preserve_head(client.get(url).version(http::Version::HTTP_11), names)
        .headers(headers)
        .send()
        .await
        .map_err(|_| ProtocolError("TLS handshake failed"))
}

/// The head's names, in order and casing, with no client defaults merged in.
#[cfg(feature = "impersonate")]
fn preserve_head(request: http::RequestBuilder, names: Vec<String>) -> http::RequestBuilder {
    let mut order = http::header::OrigHeaderMap::new();
    for name in names {
        order.insert(name);
    }
    request.default_headers(false).orig_headers(order)
}

async fn read_head(stream: &mut Box<dyn Io>) -> Result<(String, Vec<u8>), ProtocolError> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|_| ProtocolError("read failed"))?;
        if read == 0 {
            return Err(ProtocolError("connection closed during handshake"));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let leftover = buffer.split_off(end + 4);
            let head = String::from_utf8(buffer).map_err(|_| ProtocolError("invalid head"))?;
            return Ok((head, leftover));
        }
        if buffer.len() > MAX_RESPONSE_HEAD {
            return Err(ProtocolError("response head too large"));
        }
    }
}

/// Validates the 101 response the way Chrome fails a WebSocket connection.
pub fn validate_response(
    head: &str,
    key: &str,
    offered: &[String],
) -> Result<WsAccepted, ProtocolError> {
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("101") {
        return Err(ProtocolError("unexpected status"));
    }
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let single = |name: &str| {
        let mut values = headers.iter().filter(|(key, _)| key == name);
        let first = values.next().map(|(_, value)| value.as_str());
        (first, values.next().is_some())
    };
    check_upgrade(single("upgrade").0, single("connection").0)?;
    if single("sec-websocket-accept") != (Some(accept_key(key).as_str()), false) {
        return Err(ProtocolError("invalid accept key"));
    }
    let protocol = check_protocol(single("sec-websocket-protocol"), offered)?;
    let extensions = single("sec-websocket-extensions").0.unwrap_or("");
    frame::parse_extensions(extensions)?;
    Ok(WsAccepted {
        protocol,
        extensions: extensions.to_owned(),
        set_cookies: headers
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| value.clone())
            .collect(),
    })
}

fn check_upgrade(upgrade: Option<&str>, connection: Option<&str>) -> Result<(), ProtocolError> {
    let upgrade_ok = upgrade.is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let connection_ok = connection.is_some_and(|value| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    if upgrade_ok && connection_ok {
        Ok(())
    } else {
        Err(ProtocolError("missing upgrade"))
    }
}

fn check_protocol(
    (value, repeated): (Option<&str>, bool),
    offered: &[String],
) -> Result<String, ProtocolError> {
    match value {
        None => Ok(String::new()),
        Some(value) if !repeated && offered.iter().any(|protocol| protocol == value) => {
            Ok(value.to_owned())
        }
        Some(_) => Err(ProtocolError("unrequested subprotocol")),
    }
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<RawFrame> {
    let mut head = [0u8; 2];
    reader.read_exact(&mut head).await?;
    let (extended, masked) = frame::header_layout(head);
    let mut length = [0u8; 8];
    reader.read_exact(&mut length[..extended]).await?;
    let size = frame::payload_length(head, &length[..extended])
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.0))?;
    let mut mask = [0u8; 4];
    if masked {
        reader.read_exact(&mut mask).await?;
    }
    let mut payload = vec![0; size];
    reader.read_exact(&mut payload).await?;
    Ok(frame::raw_frame(head, masked, payload))
}

/// The read side: reports units and answers pings and close frames.
struct Session {
    network: crate::network_conditions::NetworkConditions,
    events: UnboundedSender<WsEvent>,
    loopback: UnboundedSender<Outbound>,
    closing: Arc<AtomicBool>,
    close_sent: Arc<Notify>,
}

impl Session {
    async fn read<R: AsyncRead + Unpin>(self, mut reader: R, mut assembler: Assembler) {
        // Arm the closing-handshake timer once the writer has put our close frame on
        // the wire (#178): the server has CLOSE_HANDSHAKE_TIMEOUT to answer before we
        // force the socket closed abnormally.
        let close_sent = self.close_sent.clone();
        let close_deadline = async move {
            close_sent.notified().await;
            tokio::time::sleep(CLOSE_HANDSHAKE_TIMEOUT).await;
        };
        tokio::pin!(close_deadline);
        loop {
            let frame = tokio::select! {
                result = read_frame(&mut reader) => result,
                _ = &mut close_deadline => return self.abnormal(),
            };
            if self.network.is_offline() {
                self.network.wait_online().await;
            }
            let unit = match frame {
                Ok(raw) => assembler.accept(raw),
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                    Err(ProtocolError("invalid frame"))
                }
                Err(_) => return self.abnormal(),
            };
            match unit {
                Ok(Some(Inbound::Close(code, reason))) => {
                    return self.closed(&mut reader, code, reason).await
                }
                Ok(Some(unit)) => self.deliver(unit),
                Ok(None) => {}
                Err(_) => {
                    let _ = self.events.send(WsEvent::Failed);
                    return;
                }
            }
        }
    }

    fn deliver(&self, unit: Inbound) {
        let event = match unit {
            Inbound::Text(text) => WsEvent::Text(text),
            Inbound::Binary(bytes) => WsEvent::Binary(bytes),
            Inbound::Ping(payload) => {
                let _ = self.loopback.send(Outbound::Pong(payload));
                return;
            }
            _ => return,
        };
        let _ = self.events.send(event);
    }

    fn abnormal(&self) {
        let _ = self.events.send(WsEvent::Closed {
            clean: false,
            code: 1006,
            reason: String::new(),
        });
    }

    /// The server's close frame: echo it unless ours went first, then let the server
    /// drop TCP (bounded) before reporting the clean closure with the server's code.
    async fn closed<R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
        code: Option<u16>,
        reason: String,
    ) {
        if !self.closing.load(Ordering::SeqCst) {
            let _ = self
                .loopback
                .send(Outbound::Close(frame::close_payload(code, "")));
        }
        let mut sink = [0u8; 512];
        let drain = async { while matches!(reader.read(&mut sink).await, Ok(1..)) {} };
        let _ = tokio::time::timeout(CLOSE_LINGER, drain).await;
        let _ = self.events.send(WsEvent::Closed {
            clean: true,
            code: code.unwrap_or(1005),
            reason,
        });
    }
}

/// The write side: frames, masks and (when negotiated) compresses outbound messages.
struct Writer {
    network: crate::network_conditions::NetworkConditions,
    deflater: Option<Deflater>,
    events: UnboundedSender<WsEvent>,
    closing: Arc<AtomicBool>,
    close_sent: Arc<Notify>,
}

impl Writer {
    async fn run<W: AsyncWrite + Unpin>(
        mut self,
        mut write: W,
        mut outbound: UnboundedReceiver<Outbound>,
    ) {
        while let Some(item) = outbound.recv().await {
            if self.network.is_offline() {
                self.network.wait_online().await;
            }
            if self.closing.load(Ordering::SeqCst) {
                continue;
            }
            let (bytes, sent) = self.encode(item);
            if write.write_all(&bytes).await.is_err() {
                // The read side reports the closure; keep the task alive until it does.
                std::future::pending::<()>().await;
            }
            if let Some(sent) = sent {
                let _ = self.events.send(WsEvent::Sent(sent));
            }
        }
    }

    fn encode(&mut self, item: Outbound) -> (Vec<u8>, Option<usize>) {
        let mask = random::<4>();
        match item {
            Outbound::Message(opcode, payload) => {
                let size = payload.len();
                let frame = match self.deflater.as_mut() {
                    Some(deflater) => {
                        frame::encode(opcode, &deflater.deflate(&payload), true, mask)
                    }
                    None => frame::encode(opcode, &payload, false, mask),
                };
                (frame, Some(size))
            }
            Outbound::Pong(payload) => (frame::encode(PONG, &payload, false, mask), None),
            Outbound::Close(payload) => {
                self.closing.store(true, Ordering::SeqCst);
                self.close_sent.notify_one();
                (frame::encode(CLOSE, &payload, false, mask), None)
            }
        }
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;

    #[tokio::test]
    async fn incomplete_handshake_cannot_keep_buffering_past_the_head_limit() {
        let (mut peer, client) = tokio::io::duplex(MAX_RESPONSE_HEAD + 1);
        peer.write_all(&vec![b'x'; MAX_RESPONSE_HEAD + 1])
            .await
            .unwrap();
        let mut client: Box<dyn Io> = Box::new(client);
        assert_eq!(
            read_head(&mut client).await,
            Err(ProtocolError("response head too large"))
        );
    }

    #[test]
    fn unsolicited_pong_is_not_delivered_as_a_message_or_answered() {
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (loopback, mut replies) = tokio::sync::mpsc::unbounded_channel();
        let session = Session {
            network: Default::default(),
            events,
            loopback,
            closing: Default::default(),
            close_sent: Default::default(),
        };
        session.deliver(Inbound::Pong);
        assert!(matches!(
            received.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            replies.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    fn writer(closing: bool, events: UnboundedSender<WsEvent>) -> Writer {
        Writer {
            network: Default::default(),
            deflater: None,
            events,
            closing: Arc::new(AtomicBool::new(closing)),
            close_sent: Default::default(),
        }
    }

    #[tokio::test]
    async fn writer_drops_queued_data_after_close_starts() {
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (send, outbound) = tokio::sync::mpsc::unbounded_channel();
        let (mut peer, client) = tokio::io::duplex(128);
        assert!(send
            .send(Outbound::Message(frame::TEXT, b"discard".to_vec()))
            .is_ok());
        drop(send);
        writer(true, events).run(client, outbound).await;
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.is_empty());
        assert_eq!(received.recv().await, None);
    }

    #[tokio::test]
    async fn failed_write_waits_for_the_read_side_to_report_close() {
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (send, outbound) = tokio::sync::mpsc::unbounded_channel();
        let (peer, client) = tokio::io::duplex(128);
        drop(peer);
        assert!(send
            .send(Outbound::Message(frame::TEXT, b"pending".to_vec()))
            .is_ok());
        drop(send);
        let task = writer(false, events).run(client, outbound);
        tokio::pin!(task);
        // No I/O can make progress: the peer and outbound sender are closed.
        // A writer that incorrectly finishes here returns Ready on this poll.
        assert!(
            std::future::poll_fn(|cx| {
                use std::future::Future;
                std::task::Poll::Ready(task.as_mut().poll(cx).is_pending())
            })
            .await
        );
        assert!(matches!(
            received.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
}

#[cfg(test)]
#[path = "websocket_proxy_tests.rs"]
mod proxy_tests;

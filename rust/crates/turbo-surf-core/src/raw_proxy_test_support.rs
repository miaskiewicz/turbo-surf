//! One owned proxy connection. Application protocols stay in each test.
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub const PROXY_CERT: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_cert.der");
pub const PROXY_KEY: &[u8] = include_bytes!("../tests/fixtures/proxy_tls_key.der");
const BUDGET: Duration = Duration::from_secs(5);
const HEAD_LIMIT: usize = 16_384;

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
type BoxStream = Box<dyn Stream>;

#[derive(Clone, Debug)]
pub struct Route {
    pub authority: String,
    pub target: SocketAddr,
}

#[derive(Clone, Copy, Debug)]
pub enum Outer {
    Plain,
    Tls,
    HoldTls,
}

#[derive(Clone, Debug)]
pub enum Reply {
    Relay,
    Reject(u16),
    Bytes(Vec<u8>),
    Hold,
}

#[derive(Debug)]
pub struct Observation {
    pub head: String,
    pub upstream: Option<SocketAddr>,
    pub outer_sni: Option<String>,
}

#[derive(Debug, Default)]
pub struct Completion {
    pub accepted: usize,
    pub peer_eof: bool,
    pub client_to_origin: u64,
    pub origin_to_client: u64,
}

pub struct Proxy {
    endpoint: SocketAddr,
    outer: Outer,
    observations: mpsc::Receiver<Observation>,
    task: Option<JoinHandle<Result<Completion, String>>>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Proxy {
    pub async fn start(route: Route, outer: Outer, reply: Reply) -> Self {
        assert!(
            route.target.ip().is_loopback(),
            "fixture target must be owned loopback"
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap();
        let (sender, observations) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            tokio::time::timeout(BUDGET, serve(listener, route, outer, reply, sender))
                .await
                .map_err(|_| "proxy fixture deadline".to_owned())?
        });
        Self {
            endpoint,
            outer,
            observations,
            task: Some(task),
        }
    }

    pub fn url(&self) -> String {
        let scheme = if matches!(self.outer, Outer::Plain) {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://localhost:{}", self.endpoint.port())
    }

    pub async fn observed(&mut self) -> Observation {
        tokio::time::timeout(BUDGET, self.observations.recv())
            .await
            .expect("proxy request observation deadline")
            .expect("proxy exited before observing a request")
    }

    pub async fn finish(mut self) -> Result<Completion, String> {
        let mut task = self.task.take().unwrap();
        match tokio::time::timeout(BUDGET, &mut task).await {
            Ok(joined) => joined.map_err(|error| format!("proxy task failed: {error}"))?,
            Err(_) => {
                task.abort();
                let _ = task.await;
                Err("proxy join deadline".into())
            }
        }
    }
}

fn acceptor() -> tokio_rustls::TlsAcceptor {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![rustls::pki_types::CertificateDer::from(PROXY_CERT.to_vec())],
        rustls::pki_types::PrivatePkcs8KeyDer::from(PROXY_KEY.to_vec()).into(),
    )
    .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

async fn transport(socket: TcpStream, outer: Outer) -> Result<(BoxStream, Option<String>), String> {
    if matches!(outer, Outer::Plain | Outer::HoldTls) {
        return Ok((Box::new(socket), None));
    }
    let tls = acceptor()
        .accept(socket)
        .await
        .map_err(|error| format!("proxy TLS: {error}"))?;
    let sni = tls.get_ref().1.server_name().map(str::to_owned);
    Ok((Box::new(tls), sni))
}

pub async fn request_head(
    stream: &mut (impl AsyncRead + Unpin + ?Sized),
) -> Result<String, String> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() == HEAD_LIMIT {
            return Err("proxy request head bound".into());
        }
        let byte = stream
            .read_u8()
            .await
            .map_err(|error| format!("proxy head: {error}"))?;
        bytes.push(byte);
    }
    String::from_utf8(bytes).map_err(|_| "proxy request head is not UTF-8".into())
}

pub fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

fn origin_head(head: &str, route: &Route) -> Result<Option<String>, String> {
    let first = head.lines().next().ok_or("missing proxy request line")?;
    let fields: Vec<_> = first.split_ascii_whitespace().collect();
    if fields.len() != 3 || fields[2] != "HTTP/1.1" {
        return Err("invalid proxy request line".into());
    }
    if fields[0] == "CONNECT" {
        return if fields[1] == route.authority {
            Ok(None)
        } else {
            Err("unowned CONNECT target".into())
        };
    }
    let uri: http::Uri = fields[1]
        .parse()
        .map_err(|_| "invalid absolute proxy URI")?;
    if uri.scheme_str() != Some("http")
        || uri.authority().map(|value| value.as_str()) != Some(route.authority.as_str())
    {
        return Err("unowned absolute proxy target".into());
    }
    let path = uri.path_and_query().map_or("/", |value| value.as_str());
    let mut forwarded = format!("{} {path} HTTP/1.1\r\n", fields[0]);
    for line in head.lines().skip(1).filter(|line| !line.is_empty()) {
        let (name, _) = line.split_once(':').ok_or("invalid forwarded header")?;
        if !name.eq_ignore_ascii_case("proxy-authorization")
            && !name.eq_ignore_ascii_case("proxy-connection")
        {
            forwarded.push_str(line);
            forwarded.push_str("\r\n");
        }
    }
    forwarded.push_str("\r\n");
    Ok(Some(forwarded))
}

async fn peer_closed(stream: &mut BoxStream, mut received: usize) -> Result<Completion, String> {
    let mut bytes = [0; 1024];
    loop {
        let count = stream
            .read(&mut bytes)
            .await
            .map_err(|error| format!("proxy peer read: {error}"))?;
        if count == 0 {
            return Ok(Completion {
                accepted: 1,
                peer_eof: true,
                client_to_origin: received as u64,
                ..Completion::default()
            });
        }
        received += count;
        if received > HEAD_LIMIT {
            return Err("held proxy input bound".into());
        }
    }
}

async fn publish(
    sender: &mpsc::Sender<Observation>,
    observation: Observation,
) -> Result<(), String> {
    sender
        .send(observation)
        .await
        .map_err(|_| "proxy observation owner dropped".into())
}

async fn relay(
    stream: &mut BoxStream,
    route: &Route,
    head: String,
    outer_sni: Option<String>,
    sender: &mpsc::Sender<Observation>,
) -> Result<Completion, String> {
    let forwarded = origin_head(&head, route)?;
    let mut upstream = TcpStream::connect(route.target)
        .await
        .map_err(|error| format!("proxy target connect: {error}"))?;
    let source = upstream.local_addr().map_err(|error| error.to_string())?;
    publish(
        sender,
        Observation {
            head,
            upstream: Some(source),
            outer_sni,
        },
    )
    .await?;
    if let Some(head) = forwarded {
        upstream
            .write_all(head.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
    } else {
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|error| error.to_string())?;
    }
    let (client_to_origin, origin_to_client) = tokio::io::copy_bidirectional(stream, &mut upstream)
        .await
        .map_err(|error| format!("proxy relay: {error}"))?;
    Ok(Completion {
        accepted: 1,
        peer_eof: true,
        client_to_origin,
        origin_to_client,
    })
}

async fn hold_tls(
    stream: &mut BoxStream,
    outer_sni: Option<String>,
    sender: &mpsc::Sender<Observation>,
) -> Result<Completion, String> {
    // Read actual handshake traffic before announcing the stalled TLS phase.
    let mut record = [0; 5];
    stream
        .read_exact(&mut record)
        .await
        .map_err(|error| format!("proxy TLS prefix: {error}"))?;
    let size = usize::from(u16::from_be_bytes([record[3], record[4]]));
    if record[0] != 22 || record[1] != 3 || size == 0 || size > HEAD_LIMIT - record.len() {
        return Err("invalid held TLS handshake prefix".into());
    }
    let _ = stream
        .read_u8()
        .await
        .map_err(|error| format!("proxy TLS payload: {error}"))?;
    publish(
        sender,
        Observation {
            head: String::new(),
            upstream: None,
            outer_sni,
        },
    )
    .await?;
    peer_closed(stream, record.len() + 1).await
}

async fn serve(
    listener: TcpListener,
    route: Route,
    outer: Outer,
    reply: Reply,
    sender: mpsc::Sender<Observation>,
) -> Result<Completion, String> {
    let (socket, peer) = listener.accept().await.map_err(|error| error.to_string())?;
    assert!(peer.ip().is_loopback());
    drop(listener);
    let (mut stream, outer_sni) = transport(socket, outer).await?;
    if matches!(outer, Outer::HoldTls) {
        return hold_tls(&mut stream, outer_sni, &sender).await;
    }
    let head = request_head(&mut *stream).await?;
    if matches!(reply, Reply::Relay) {
        return relay(&mut stream, &route, head, outer_sni, &sender).await;
    }
    let _ = origin_head(&head, &route)?;
    publish(
        &sender,
        Observation {
            head,
            upstream: None,
            outer_sni,
        },
    )
    .await?;
    let response = match reply {
        Reply::Reject(status) => format!(
            "HTTP/1.1 {status} Fixture Denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes(),
        Reply::Bytes(bytes) => bytes,
        Reply::Hold => return peer_closed(&mut stream, 0).await,
        Reply::Relay => unreachable!(),
    };
    stream
        .write_all(&response)
        .await
        .map_err(|error| error.to_string())?;
    stream.shutdown().await.map_err(|error| error.to_string())?;
    peer_closed(&mut stream, 0).await
}

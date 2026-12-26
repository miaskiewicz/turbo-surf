//! Owned raw routes. Callers admit targets and bound the full operation first.
use crate::proxy_config::{RawKind, RawRoute};
#[cfg(not(feature = "impersonate"))]
use ::http::HeaderValue;
use ::http::Uri;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::connect::proxy::{SocksV4, SocksV5, Tunnel};
use hyper_util::client::legacy::connect::{Connected, Connection, HttpConnector};
use hyper_util::rt::TokioIo;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite};
use tower::Service;

type ProxyConnector = hyper_rustls::HttpsConnector<HttpConnector>;
type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
pub(crate) type BoxStream = Box<dyn Io>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Report,
    Tunnel,
}
#[derive(Clone)]
pub(crate) struct RawConnector {
    route: Result<Option<RawRoute>, &'static str>,
    proxy: ProxyConnector,
    mode: Mode,
}
impl RawConnector {
    pub(crate) fn new(anchor: Option<&[u8]>, mode: Mode) -> Result<Self, String> {
        Self::with_route(anchor, mode, crate::proxy_config::route())
    }
    fn with_route(
        anchor: Option<&[u8]>,
        mode: Mode,
        route: Result<Option<RawRoute>, &'static str>,
    ) -> Result<Self, String> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(anchor) = anchor {
            roots
                .add(rustls::pki_types::CertificateDer::from(anchor.to_vec()))
                .map_err(|_| "Invalid raw transport trust anchor".to_owned())?;
        }
        let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| "Raw transport TLS configuration failed".to_owned())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        tcp.set_nodelay(true);
        let proxy = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(config)
            .https_or_http()
            .enable_http1()
            .wrap_connector(tcp);
        Ok(Self { route, proxy, mode })
    }
    async fn open(mut self, uri: Uri) -> Result<RawConnection, BoxError> {
        let destination = destination(&uri)?;
        let route = self.route.clone().map_err(failure)?;
        let Some(route) = route else {
            let mut connector = HttpConnector::new();
            connector.enforce_http(false);
            connector.set_nodelay(true);
            let stream = connector
                .call(destination)
                .await
                .map_err(|_| transport_error())?;
            return Ok(RawConnection::new(Box::new(TokioIo::new(stream)), false));
        };
        let forward = self.mode == Mode::Report
            && destination.scheme_str() == Some("http")
            && route.kind == RawKind::Http;
        let stream = if forward {
            self.proxy
                .call(route.endpoint)
                .await
                .map_err(|_| transport_error())?
        } else {
            self.tunnel(route, destination).await?
        };
        Ok(RawConnection::new(Box::new(TokioIo::new(stream)), forward))
    }
    async fn tunnel(
        self,
        route: RawRoute,
        destination: Uri,
    ) -> Result<hyper_rustls::MaybeHttpsStream<TokioIo<tokio::net::TcpStream>>, BoxError> {
        match route.kind {
            RawKind::Http => {
                let mut tunnel = Tunnel::new(route.endpoint, self.proxy);
                if let Some(auth) = route.auth {
                    tunnel = tunnel.with_auth(auth);
                }
                tunnel
                    .call(destination)
                    .await
                    .map_err(|_| transport_error())
            }
            RawKind::Socks4 => {
                let destination = socks4_destination(&destination).await?;
                SocksV4::new(route.endpoint, self.proxy)
                    .local_dns(true)
                    .call(destination)
                    .await
                    .map_err(|_| transport_error())
            }
            RawKind::Socks5 => SocksV5::new(route.endpoint, self.proxy)
                .local_dns(false)
                .send_optimistically(false)
                .call(destination)
                .await
                .map_err(|_| transport_error()),
        }
    }
}
impl Service<Uri> for RawConnector {
    type Response = RawConnection;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<RawConnection, BoxError>> + Send>>;
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, uri: Uri) -> Self::Future {
        Box::pin(self.clone().open(uri))
    }
}

pub(crate) struct RawConnection {
    io: TokioIo<BoxStream>,
    forward: bool,
}
impl RawConnection {
    fn new(io: BoxStream, forward: bool) -> Self {
        Self {
            io: TokioIo::new(io),
            forward,
        }
    }
}
impl Connection for RawConnection {
    fn connected(&self) -> Connected {
        Connected::new().proxy(self.forward)
    }
}
impl Read for RawConnection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl Write for RawConnection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
}

/// This header belongs only to an HTTP forward request, never a target tunnel.
#[cfg(not(feature = "impersonate"))]
pub(crate) fn forward_auth(uri: &Uri) -> Result<Option<HeaderValue>, &'static str> {
    let route = crate::proxy_config::route()?;
    Ok(route
        .filter(|route| route.kind == RawKind::Http && uri.scheme_str() == Some("http"))
        .and_then(|route| route.auth))
}
pub(crate) async fn connect(url: &str, anchor: Option<&[u8]>) -> Result<BoxStream, String> {
    let uri = url
        .parse::<Uri>()
        .map_err(|_| "Invalid native raw destination".to_owned())?;
    let result = RawConnector::new(anchor, Mode::Tunnel)?
        .call(uri)
        .await
        .map_err(|error| error.to_string())?;
    Ok(result.io.into_inner())
}
fn destination(uri: &Uri) -> Result<Uri, BoxError> {
    let (scheme, default_port) = match uri.scheme_str() {
        Some("http" | "ws") => ("http", 80),
        Some("https" | "wss") => ("https", 443),
        _ => return Err(failure("Invalid native raw destination")),
    };
    let authority = uri
        .authority()
        .ok_or_else(|| failure("Invalid native raw destination"))?;
    if authority.as_str().contains('@') {
        return Err(failure("Invalid native raw destination"));
    }
    let host = uri
        .host()
        .ok_or_else(|| failure("Invalid native raw destination"))?;
    Uri::builder()
        .scheme(scheme)
        .authority(format!(
            "{host}:{}",
            destination_port(authority.as_str(), host, default_port)?
        ))
        .path_and_query("/")
        .build()
        .map_err(|_| failure("Invalid native raw destination"))
}
fn destination_port(authority: &str, host: &str, default: u16) -> Result<u16, BoxError> {
    let suffix = authority
        .get(host.len()..)
        .ok_or_else(|| failure("Invalid native raw destination"))?;
    if suffix.is_empty() {
        return Ok(default);
    }
    let port = suffix
        .strip_prefix(':')
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u16>().ok());
    port.ok_or_else(|| failure("Invalid native raw destination port"))
}

async fn socks4_destination(uri: &Uri) -> Result<Uri, BoxError> {
    let host = uri
        .host()
        .ok_or_else(|| failure("Invalid native raw destination"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri
        .port_u16()
        .ok_or_else(|| failure("Invalid native raw destination"))?;
    let address = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| transport_error())?
        .find(|address| address.is_ipv4())
        .ok_or_else(|| failure("SOCKS4 requires an IPv4 target"))?;
    Uri::builder()
        .scheme("http")
        .authority(address.to_string())
        .path_and_query("/")
        .build()
        .map_err(|_| failure("Invalid native raw destination"))
}
fn failure(message: &'static str) -> BoxError {
    io::Error::other(message).into()
}
fn transport_error() -> BoxError {
    failure("Native raw proxy transport failed")
}

#[cfg(test)]
#[path = "raw_proxy_tests.rs"]
mod tests;

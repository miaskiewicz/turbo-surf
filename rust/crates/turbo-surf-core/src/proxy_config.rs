//! A host proxy fixed at first native transport use. Errors never expose secrets.
use crate::http_backend as http;
use std::ffi::OsStr;
use std::marker::PhantomData;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use tower::{Layer, Service};

const VARIABLE: &str = "TURBO_SURF_PROXY";
const INVALID: &str = "Invalid TURBO_SURF_PROXY configuration";
const UNSUPPORTED: &str = "TURBO_SURF_PROXY supports HTTP, HTTPS, SOCKS4 and SOCKS5 proxies only";
const SOCKS_AUTH: &str = "SOCKS proxy authentication is unsupported by the managed browser";
type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Copy, Debug)]
enum ConfigError {
    Invalid,
    Unsupported,
    SocksAuth,
}

impl ConfigError {
    fn message(self) -> &'static str {
        match self {
            Self::Invalid => INVALID,
            Self::Unsupported => UNSUPPORTED,
            Self::SocksAuth => SOCKS_AUTH,
        }
    }
}

enum Setting {
    Absent,
    Configured(Box<NativeProxy>),
    Invalid(ConfigError),
}

struct NativeProxy {
    proxy: http::Proxy,
    socks4: bool,
}

impl Setting {
    fn parse(value: Option<&OsStr>) -> Self {
        match value {
            None => Self::Absent,
            Some(value) => match value.to_str() {
                Some("") => Self::Absent,
                Some(value) => match parse_proxy(value) {
                    Ok(proxy) => Self::Configured(Box::new(proxy)),
                    Err(error) => Self::Invalid(error),
                },
                None => Self::Invalid(ConfigError::Invalid),
            },
        }
    }

    fn check(&self) -> Result<(), &'static str> {
        match self {
            Self::Invalid(error) => Err(error.message()),
            _ => Ok(()),
        }
    }

    fn apply(&self, builder: http::ClientBuilder) -> http::ClientBuilder {
        match self {
            Self::Absent => builder,
            Self::Configured(proxy) => builder.no_proxy().proxy(proxy.proxy.clone()),
            // Infallible public client factories must not panic or dial directly
            // on bad host configuration. This layer rejects before name lookup.
            Self::Invalid(_) => builder.no_proxy().connector_layer(RejectConnector),
        }
    }

    fn standard(&self, builder: http::ClientBuilder) -> http::ClientBuilder {
        let builder = self.apply(builder);
        if matches!(self, Self::Configured(proxy) if proxy.socks4) {
            return builder.dns_resolver(std::sync::Arc::new(Socks4System));
        }
        builder
    }
}

fn current() -> &'static Setting {
    static SETTING: OnceLock<Setting> = OnceLock::new();
    SETTING.get_or_init(|| Setting::parse(std::env::var_os(VARIABLE).as_deref()))
}

/// Validate the fixed host setting before any cache, DNS or browser escalation.
pub fn check() -> Result<(), &'static str> {
    current().check()
}

/// Whether the host chose an explicit proxy, including an invalid setting.
pub fn configured() -> bool {
    !matches!(current(), Setting::Absent)
}

pub(crate) fn validate_value(value: &str) -> Result<(), &'static str> {
    parse_proxy(value).map(|_| ()).map_err(ConfigError::message)
}

pub(crate) fn apply(builder: http::ClientBuilder) -> http::ClientBuilder {
    current().apply(builder)
}

pub(crate) fn standard(builder: http::ClientBuilder) -> http::ClientBuilder {
    current().standard(builder)
}

pub(crate) fn request(builder: http::RequestBuilder) -> Result<http::RequestBuilder, &'static str> {
    check()?;
    #[cfg(feature = "impersonate")]
    if let Setting::Configured(proxy) = current() {
        return Ok(builder.proxy(proxy.proxy.clone()));
    }
    Ok(builder)
}

pub(crate) fn external_client(supplied: bool) -> Result<(), &'static str> {
    check()?;
    #[cfg(not(feature = "impersonate"))]
    if supplied && configured() {
        return Err("Configured proxy cannot be enforced on an externally supplied rustls client");
    }
    #[cfg(feature = "impersonate")]
    let _ = supplied;
    Ok(())
}

pub(crate) fn raw_transport() -> Result<(), &'static str> {
    check()?;
    if configured() {
        return Err("Configured proxy is unavailable for this native raw transport");
    }
    Ok(())
}

pub(crate) fn transport_message(error: impl std::fmt::Display) -> String {
    if configured() {
        "Native proxy transport failed".into()
    } else {
        error.to_string()
    }
}

fn credential(value: &str) -> Result<String, ConfigError> {
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && (index + 2 >= bytes.len()
                || !bytes[index + 1..index + 3]
                    .iter()
                    .all(u8::is_ascii_hexdigit))
        {
            return Err(ConfigError::Invalid);
        }
    }
    let value = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .map_err(|_| ConfigError::Invalid)?
        .into_owned();
    if value.len() > 1024 || value.chars().any(char::is_control) {
        return Err(ConfigError::Invalid);
    }
    Ok(value)
}

fn proxy_url(value: &str) -> Result<url::Url, ConfigError> {
    if value.len() > 4096
        || value.trim() != value
        || value.chars().any(char::is_control)
        || value.contains('\\')
    {
        return Err(ConfigError::Invalid);
    }
    let mut url = url::Url::parse(value).map_err(|_| ConfigError::Invalid)?;
    if !matches!(
        url.scheme(),
        "http" | "https" | "socks4" | "socks5" | "socks5h"
    ) {
        return Err(ConfigError::Unsupported);
    }
    if url.host_str().is_none()
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ConfigError::Invalid);
    }
    normalize_socks(value, &mut url)?;
    Ok(url)
}

fn normalize_socks(value: &str, url: &mut url::Url) -> Result<(), ConfigError> {
    if url.scheme().starts_with("socks") && authority_has_userinfo(value) {
        return Err(ConfigError::SocksAuth);
    }
    if url.scheme().starts_with("socks") {
        let host = url::Host::parse(url.host_str().ok_or(ConfigError::Invalid)?)
            .map_err(|_| ConfigError::Invalid)?
            .to_string();
        url.set_host(Some(&host))
            .map_err(|_| ConfigError::Invalid)?;
    }
    if url.scheme() == "socks5" {
        url.set_scheme("socks5h")
            .map_err(|_| ConfigError::Invalid)?;
    }
    Ok(())
}

fn authority_has_userinfo(value: &str) -> bool {
    value.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

fn parse_proxy(value: &str) -> Result<NativeProxy, ConfigError> {
    let mut url = proxy_url(value)?;
    let socks4 = url.scheme() == "socks4";
    let auth = !url.username().is_empty() || url.password().is_some();
    let username = credential(url.username())?;
    let password = credential(url.password().unwrap_or_default())?;
    if username.contains(':') {
        return Err(ConfigError::Invalid);
    }
    url.set_username("").map_err(|_| ConfigError::Invalid)?;
    url.set_password(None).map_err(|_| ConfigError::Invalid)?;
    let proxy = http::Proxy::all(url.as_str()).map_err(|_| ConfigError::Invalid)?;
    let proxy = if auth {
        proxy.basic_auth(&username, &password)
    } else {
        proxy
    };
    Ok(NativeProxy { proxy, socks4 })
}

struct Socks4System;

impl http::dns::Resolve for Socks4System {
    fn resolve(&self, name: http::dns::Name) -> http::dns::Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let mut addresses: Vec<_> = addresses.collect();
            addresses.sort_by_key(|address| !address.is_ipv4());
            Ok(Box::new(addresses.into_iter()) as http::dns::Addrs)
        })
    }
}

#[derive(Clone)]
struct RejectConnector;
struct Rejected<S>(PhantomData<fn() -> S>);
impl<S> Clone for Rejected<S> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}
impl<S> Layer<S> for RejectConnector {
    type Service = Rejected<S>;
    fn layer(&self, _inner: S) -> Self::Service {
        Rejected(PhantomData)
    }
}
impl<S: Service<R>, R> Service<R> for Rejected<S> {
    type Response = S::Response;
    type Error = BoxError;
    type Future = std::future::Ready<Result<Self::Response, BoxError>>;
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, _request: R) -> Self::Future {
        std::future::ready(Err(std::io::Error::other(INVALID).into()))
    }
}

#[cfg(test)]
#[path = "proxy_config_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "proxy_socks_tests.rs"]
mod socks_tests;

#[cfg(test)]
#[path = "proxy_socks_tls_tests.rs"]
mod socks_tls_tests;

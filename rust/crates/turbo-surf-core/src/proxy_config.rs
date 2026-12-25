//! A host proxy fixed at first native transport use. Errors never expose secrets.
use crate::http_backend as http;
use std::ffi::OsStr;
use std::marker::PhantomData;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use tower::{Layer, Service};

const VARIABLE: &str = "TURBO_SURF_PROXY";
const INVALID: &str = "Invalid TURBO_SURF_PROXY configuration";
const UNSUPPORTED: &str = "TURBO_SURF_PROXY supports HTTP and HTTPS native proxies only";
type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Copy, Debug)]
enum ConfigError {
    Invalid,
    Unsupported,
}

impl ConfigError {
    fn message(self) -> &'static str {
        match self {
            Self::Invalid => INVALID,
            Self::Unsupported => UNSUPPORTED,
        }
    }
}

enum Setting {
    Absent,
    Configured(Box<http::Proxy>),
    Invalid(ConfigError),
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
            Self::Configured(proxy) => builder.no_proxy().proxy(proxy.as_ref().clone()),
            // Infallible public client factories must not panic or dial directly
            // on bad host configuration. This layer rejects before name lookup.
            Self::Invalid(_) => builder.no_proxy().connector_layer(RejectConnector),
        }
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

pub(crate) fn apply(builder: http::ClientBuilder) -> http::ClientBuilder {
    current().apply(builder)
}

pub(crate) fn request(builder: http::RequestBuilder) -> Result<http::RequestBuilder, &'static str> {
    check()?;
    #[cfg(feature = "impersonate")]
    if let Setting::Configured(proxy) = current() {
        return Ok(builder.proxy(proxy.as_ref().clone()));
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
    let url = url::Url::parse(value).map_err(|_| ConfigError::Invalid)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ConfigError::Unsupported);
    }
    if url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ConfigError::Invalid);
    }
    Ok(url)
}

fn parse_proxy(value: &str) -> Result<http::Proxy, ConfigError> {
    let mut url = proxy_url(value)?;
    let auth = !url.username().is_empty() || url.password().is_some();
    let username = credential(url.username())?;
    let password = credential(url.password().unwrap_or_default())?;
    if username.contains(':') {
        return Err(ConfigError::Invalid);
    }
    url.set_username("").map_err(|_| ConfigError::Invalid)?;
    url.set_password(None).map_err(|_| ConfigError::Invalid)?;
    let proxy = http::Proxy::all(url.as_str()).map_err(|_| ConfigError::Invalid)?;
    Ok(if auth {
        proxy.basic_auth(&username, &password)
    } else {
        proxy
    })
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

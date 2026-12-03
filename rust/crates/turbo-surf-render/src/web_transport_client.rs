//! HTTP/3 dialer. Certificate hashes use the WebTransport certificate rules.
use std::sync::Arc;
use web_transport_quinn::{quinn, Client, ClientBuilder, Session};

#[derive(Clone, serde::Deserialize)]
pub(super) struct ConnectOptions {
    pub url: String,
    pub hashes: Option<Vec<Vec<u8>>>,
    pub protocols: Vec<String>,
}

pub(super) async fn connect(options: &ConnectOptions, origin: &str) -> Result<Session, String> {
    let url = url::Url::parse(&options.url).map_err(|error| error.to_string())?;
    if url.scheme() != "https" || url.fragment().is_some() {
        return Err("WebTransport requires an HTTPS URL without a fragment".into());
    }
    let origin = origin.parse().map_err(|_| "Invalid origin")?;
    let client = client(options.hashes.as_deref())?;
    let mut request = web_transport_quinn::proto::ConnectRequest::new(url)
        .with_protocols(options.protocols.clone());
    request.headers.insert("origin", origin);
    client
        .connect(request)
        .await
        .map_err(|error| error.to_string())
}

fn client(hashes: Option<&[Vec<u8>]>) -> Result<Client, String> {
    let Some(hashes) = hashes else {
        return ClientBuilder::new()
            .with_system_roots()
            .map_err(|error| error.to_string());
    };
    let hashes = hashes
        .iter()
        .map(|hash| {
            let bytes: [u8; 32] = hash
                .as_slice()
                .try_into()
                .map_err(|_| "Invalid SHA-256 certificate hash")?;
            Ok(wtransport::tls::Sha256Digest::new(bytes))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let verifier = wtransport::tls::client::ServerHashVerification::new(hashes);
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|error| error.to_string())?
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(verifier))
    .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|error| error.to_string())?;
    let endpoint =
        quinn::Endpoint::client("[::]:0".parse().unwrap()).map_err(|error| error.to_string())?;
    Ok(Client::new(
        endpoint,
        quinn::ClientConfig::new(Arc::new(crypto)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn malformed_requests_fail_before_network_setup() {
        for url in [
            "not a URL",
            "http://127.0.0.1/",
            "https://127.0.0.1/#fragment",
        ] {
            let options = ConnectOptions {
                url: url.into(),
                hashes: None,
                protocols: vec![],
            };
            assert!(
                connect(&options, "https://page.test").await.is_err(),
                "{url}"
            );
        }
        let options = ConnectOptions {
            url: "https://127.0.0.1/".into(),
            hashes: None,
            protocols: vec![],
        };
        assert_eq!(
            connect(&options, "bad\norigin").await.unwrap_err(),
            "Invalid origin"
        );
    }

    #[tokio::test]
    async fn malformed_certificate_hashes_cannot_disable_verification() {
        let options = ConnectOptions {
            url: "https://127.0.0.1/".into(),
            hashes: Some(vec![vec![0; 31]]),
            protocols: vec![],
        };
        assert_eq!(
            connect(&options, "https://page.test").await.unwrap_err(),
            "Invalid SHA-256 certificate hash"
        );
    }
}

# Custom fetch client construction

Use `ClientHints::with_client_builder` when a Rust embedder needs private trust,
timeouts, connection-pool settings, or custom default headers. Pass that owner as
`FetchOptions.client_hints` and leave `FetchOptions.client` unset. This existing
factory is the supported portable route for both default `impersonate` and
`--no-default-features` rustls builds.

```rust
use std::time::Duration;
use turbo_surf_core::{
    net::{self, FetchOptions},
    network_access::NetworkAccess,
    request_context::ClientHints,
};

async fn fetch_with_private_ca(der: Vec<u8>) -> Result<String, String> {
    let authority = NetworkAccess::default();
    authority.set_allowed_hosts(&["service.internal".to_owned()])?;

    let hints = ClientHints::with_client_builder(move || {
        net::client_builder_with_trust(&der).map(|builder| {
            builder
                .timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(4)
        })
    })
    .with_network_access(authority);

    let response = net::fetch_html(
        "https://service.internal/page",
        FetchOptions {
            client_hints: Some(&hints),
            ..Default::default()
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(response.html)
}
```

Configure `TURBO_SURF_PROXY` before the process first uses native transport. The
host setting freezes on that first use; restart to change it. The factory's
builder is wrapped with the configured proxy before each owned client pool is
built. A caller's `no_proxy()` or proxy setting cannot silently bypass that host
choice. Invalid settings and proxy failures fail rather than falling back to a
direct origin connection. The proxy-scheme support matrix is independent of the
custom-client construction interface.

The wrapper preserves caller trust and transport settings, including verification,
timeouts, pooling and custom default headers. Browser-owned request metadata can
still replace defaults for fields such as User-Agent and client hints. No TLS
verification is disabled. Use `client_builder_with_trust` for a supplied DER root,
or return the appropriate backend builder from the same factory.

The native fetch layer forces manual redirect handling after the factory returns.
Its per-hop authority, cookie, credential and hint checks take precedence over a
builder's automatic redirect policy. Configure fetch redirect behavior through
`FetchOptions`; do not rely on a builder redirect callback to replace admission.

Keep one `ClientHints` owner for the intended browsing context. Clones share its
origin hint opt-ins and native HTTP-runtime pools. Manual navigation and streaming
upload have separate pools, and each invokes the same caller factory when that
pool is first built. Connections can be opened or discarded according to the
caller's pool settings without reconstructing the factory for every request.
Changing caller Tokio runtimes does not abandon the owned HTTP driver runtime.

An opaque prebuilt reqwest client in `FetchOptions.client` cannot be retargeted
safely when the host configures a proxy. The rustls path rejects it before DNS or
contact, including when `client_hints` is supplied as well. Do not add a parity
flag or expect the opaque client to be silently replaced. The default wreq backend
can enforce its per-request proxy override on a supplied client, but that backend
specific capability is not the portable custom-client interface.

Dropping a fetch cancels its owned transport work. Caller request deadlines remain
in force. Streaming uploads require real secure HTTP/2; cancel releases the
one-shot body receiver rather than replaying it. Proxy authentication belongs to
the proxy hop and does not become an origin header. Native proxy transport errors
avoid exposing the configured proxy credentials; arbitrary error strings returned
by host-authored factory code remain the host's responsibility.

The focused localhost controls in `client_factory_tests.rs` exercise HTTP and
HTTPS proxies, private CA verification, custom headers/pooling/deadline,
redirect authority, Accept-CH state, upload cancellation and fail-closed errors
on both feature graphs. The rustls-only opaque-client control uses a real custom
DNS resolver counter and checks that neither it nor the proxy is contacted.
These are local transport proofs, not live-site acceptance or performance claims.

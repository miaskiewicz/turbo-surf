# Shared native and browser proxy routes

Set `TURBO_SURF_PROXY` before first native transport use. That native setting
freezes for the process. Restart to change it. The managed browser receives the
same endpoint. Explicit routing overrides system bypass lists and Chromium's
implicit loopback bypass. Invalid settings and failed proxy connections return
errors; they do not retry the origin directly.

A per-session override is available through the `set_proxy` MCP tool. It uses
the same URL grammar and scheme rules as `TURBO_SURF_PROXY`, is validated and
stored on the session's `ClientHints`, invalidates the cached HTTP pools so
the next request rebuilds, and reaches both the native transport and the
render tier. The reported label strips userinfo credentials; `stealth_status`
folds in `{proxy:{override, active}}`. An empty object (or `{proxy:null}`)
clears the override and falls back to the process env default.

```json
{"name":"set_proxy","arguments":{"proxy":"http://user:pass@proxy.test:3128"}}
```

| Scheme | Target DNS | Shared authentication |
| --- | --- | --- |
| `http` / `https` | HTTP proxy resolves target names | Percent-decoded Basic credentials |
| `socks4` | Native/browser local lookup, IPv4 targets | None; userinfo rejects |
| `socks5` / `socks5h` | Proxy resolves target names | None; userinfo rejects |

SOCKS5 is normalized to the native/npm remote-DNS spelling `socks5h` and the
Chromium spelling `socks5`. SOCKS4a is unsupported. SOCKS4 rejects literal IPv6
targets before browser launch. Every SOCKS userinfo marker rejects, including
`@` and `:@`; a supplied password is never silently discarded. Unsupported
schemes, malformed paths, queries, fragments and credential controls fail early.

Standard native SOCKS4 factories use system DNS with IPv4 results first. IPv6
results remain available for connecting to the proxy endpoint. A caller's custom
DNS resolver is retained by the generic builder wrapper; that caller must supply
usable IPv4 target results for SOCKS4. See [custom fetch clients](CUSTOM-FETCH-CLIENTS.md).
SOCKS5 target-name resolution remains at the proxy even when a native target
address override exists.

The npm bootstrap inherits host trust settings. With an explicit proxy, it clears
all uppercase/lowercase NO_PROXY and npm noproxy values and uses a fixed CLI
`--noproxy=` override. SOCKS4 appends IPv4-first DNS to the child's existing
`NODE_OPTIONS`; it preserves quoted and non-Unicode host option bytes. Neither
operation changes the parent environment. With no explicit proxy, existing host
routing and Node options stay inherited.

The rustls SOCKS4 route requires published `hyper-util =0.1.21`. The older 0.1.20
serializer emitted one extra USERID terminator into the tunneled HTTP stream.
The dependency update also contains other upstream fixes and changes optional
TokioExecutor tracing span propagation; it is not a one-line local vendor patch.
The DOM crate versions and V8 SDK stay pinned. Upstream source and changelog are
linked in the [0.1.21 release](https://github.com/hyperium/hyper-util/releases/tag/v0.1.21).

Native CSP report and WebSocket routes use this same frozen setting
([#651](https://github.com/miaskiewicz/turbo-surf/issues/651),
[#652](https://github.com/miaskiewicz/turbo-surf/issues/652),
[#653](https://github.com/miaskiewicz/turbo-surf/issues/653)). Through an HTTP or
HTTPS proxy, a plain HTTP report uses normal forward mode with an absolute request
URI. An HTTPS report uses CONNECT, then target TLS. Modern CSP reports retain their
report headers and body bytes without an automatic `Accept` header; existing
preflight, redirect, network-authority and offline rules still apply.

Both `ws:` and `wss:` use CONNECT through HTTP/HTTPS proxies. The proxy must allow
CONNECT to the requested target port, including port 80 for `ws:` when no other
port is supplied. The WebSocket upgrade runs inside that tunnel; `wss:` first adds
verified target TLS. SOCKS routes keep the DNS and authentication limits above.
Proxy credentials belong only to forward or CONNECT proxy headers, never the
origin report or WebSocket upgrade.

HTTPS proxy TLS and HTTPS/WSS target TLS verify their own names separately. The
embedder's explicit report DER anchor (`report_client_with_trust`) or WebSocket
`WsRequest::trust_anchor` applies to these transport trust checks; it does not
disable certificate or hostname verification. TLS, authentication and CONNECT
failures return errors without retrying the origin directly.

One monotonic 30-second deadline spans a report delivery's preflights and redirect
hops. WebSocket opening has its own 30-second deadline across connection, proxy,
TLS and upgrade work. These are not 30-second limits on an established socket's
life. Dropping the report profile's last owner or the WebSocket handle cancels its
owned work and releases transport state. WebSocket Close retains its bounded
closing handshake; a forced or failed close is not reported as a clean close.

Controlled loopback tests verify routing, target DNS address types, private TLS
trust, failure paths and resource cleanup. Actual browser/native replay proof is
separate from npm metadata-route proof. The latter does not claim a fresh npm ci
or browser installation through each proxy. No live-vendor clearance or wire
fingerprint equality is inferred.

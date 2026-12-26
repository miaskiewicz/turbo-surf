# Shared native and browser proxy routes

Set `TURBO_SURF_PROXY` before first native transport use. That native setting
freezes for the process. Restart to change it. The managed browser receives the
same endpoint. Explicit routing overrides system bypass lists and Chromium's
implicit loopback bypass. Invalid settings and failed proxy connections return
errors; they do not retry the origin directly.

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

Native raw report and socket routes have separate tracking: [reports #651](https://github.com/miaskiewicz/turbo-surf/issues/651),
[ws #652](https://github.com/miaskiewicz/turbo-surf/issues/652), and
[rustls wss #653](https://github.com/miaskiewicz/turbo-surf/issues/653).
These routes report an explicit unsupported proxy error until their connection
handling lands. This guide does not claim that every native transport supports
all the schemes above.

Controlled loopback tests verify routing, target DNS address types, private TLS
trust, failure paths and resource cleanup. Actual browser/native replay proof is
separate from npm metadata-route proof. The latter does not claim a fresh npm ci
or browser installation through each proxy. No live-vendor clearance or wire
fingerprint equality is inferred.

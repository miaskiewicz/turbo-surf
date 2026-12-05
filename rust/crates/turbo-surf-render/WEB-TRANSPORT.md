# WebTransport

`WebTransport` opens a native HTTP/3 extended CONNECT session over QUIC. The
session sends its creating realm's origin, applies that document's `connect-src`
policy, and owns its streams and datagrams. Retiring a frame closes that frame's
sessions without closing sessions owned by another live frame.

The implementation supports protocol negotiation, incoming and outgoing
bidirectional and unidirectional streams, unreliable datagrams, application
stream reset/stop codes, and session close codes/reasons. `ready` resolves only
after the real handshake. `closed` resolves for a clean close and rejects for a
failed connection. Invalid URLs fail synchronously. A failed handshake rejects
both promises with a session `WebTransportError`.

Certificate verification uses the system trust store. Explicit SHA-256
`serverCertificateHashes` use the WebTransport certificate rules: the certificate
must be current, valid for at most 14 days, and use an ECDSA P-256 public key.
Tests use generated short-lived certificates and their exact hashes; they do not
disable TLS verification.

## Dedicated workers

Secure dedicated workers expose the same transport implementation in their own
DOM-free realm. Native stream and datagram buffers are copied into worker-owned
Uint8Arrays before delivery. The worker adapter captures its intrinsics so guest
prototype or constructor changes cannot intercept a host buffer or promise.
Worker close, termination, and creator retirement close only that worker's QUIC
sessions. Tests verify a separate Window session continues to exchange data.
The worker control runs the shared stream/datagram probe in Chrome 156.0.8078.47.

## Resource bounds

Each engine has at most 32 live or connecting WebTransport sessions. A session
has at most 256 retained stream halves. Stream reads and native write chunks are
at most 64 KiB; the JavaScript writable splits larger BufferSources while waiting
for QUIC backpressure. Incoming datagram queues retain at most 1,024 datagrams,
with the configured lower queue bound and age applied. Datagram loss is part of
the unreliable transport. A connection attempt has a ten-second handshake bound.
The page's execution deadline still bounds the caller's wait.

Awaited transport work uses the existing runtime drain. Page sessions use native
async ownership; legacy DOM runtimes always have the storage inbox wake installed
by DOM bootstrap. That wake already retains an awaited result while unreferenced
transport operations are idle. No separate WebTransport liveness check is needed.
The legacy tests assert this bootstrap invariant and await real delayed QUIC and
EventSource data without guest timers.

## Validation

`tests/web_transport.rs` uses a real loopback QUIC server, checks TLS failures and
CSP denial, and tests frame ownership, stream errors, and application payloads.
The successful exchange uses a different HTTP/3 implementation on the peer side.

The exact same authored server and JavaScript probe run in Chrome
156.0.8078.47. The saved control is
`harness/detection/fixtures/web-transport-session-chrome156.json`; native tests
verify the probe, collector, and server source hashes before comparing behavior.
To rebuild the localhost peer, run this from the Rust workspace with the usual
V8 SDK environment:

```sh
cargo build -p turbo-surf-render --example web_transport_fixture
```

Then run `harness/detection/web-transport-session-chrome-control.mjs` with
`--server` pointing to that example binary, `--chrome` pointing to the pinned
Chrome executable, and `--out` pointing to the control fixture. The collector
starts Chrome through `scripts/agent/oracle.sh` with a fresh profile and
localhost-only host resolution.

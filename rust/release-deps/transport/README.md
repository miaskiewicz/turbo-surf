# Transport source closure for v0.8.9

The maintained upstream wreq 0.16.x line is pinned at
`bb52ee29b1a990fdf9b78a3861c2c92a5e90f6d7` (0.16.5). Upstream main at audit time was
`73d8270311676f09dc349337b274ad7e8c5c4a77`: it requires Rust 1.100 and migrates to
netty. The maintained line preserves Surf's Rust 1.98 and wreq-proto interfaces.

## Explicit registry closure

| Distribution | Version | Upstream |
| --- | --- | --- |
| turbo-surf-http2 | 0.5.23 | http2 0.5.19, `64d9982527dd975ee3c6d73e735e35ce72875866` |
| turbo-surf-wreq-proto | 0.2.9 | wreq-proto 0.2.5, `74aa79439c61b8f2d92395722614bdb440bbd729` |
| turbo-surf-wreq-rt | 0.2.2-rc.8 | wreq-rt 0.2.2-rc.4, same source revision |
| turbo-surf-wreq | 0.16.8 | wreq 0.16.5, `bb52ee29b1a990fdf9b78a3861c2c92a5e90f6d7` |
| turbo-surf-wreq-util | 0.2.4 | wreq-util 0.2.0, `5715529002738f46eea86a7271f918f9374d3582` |

The native packages remain at their already published 0.5.6 versions: btls,
btls-sys, and tokio-btls source `f5a8a483eca2e0b3f539f944604da3f8e14a910e`, with
BoringSSL `f1f2556a5dfa59e147d9d47279cc3f7f8a18b433`. No TLS engine update is hidden
in the HTTP/2 change. All edges to the five distributions above are exact named
registry dependencies, including the runtime's protocol traits. Consumers need
no root source patch.

## Reviewed changes

The wreq patch carries the previously required signature-algorithm GREASE
(`ef638cca`), Chromium roots and trust anchors (`23001d17`), public connector
metadata (`4ed3cf0c`), and the ALPS call shape from `4f2342ab`. The generator
verifies the patch's SHA-256 before applying it to the exact upstream archive.
The recorded input tree remains the unmodified upstream tree; candidate hashes
and `TURBO_SURF_UPSTREAM.json` identify the patch separately.

New request APIs exclude selected headers only after HTTP/1 negotiation and set
an HTTP/2 request's actual wire weight. A retry restores the original header map,
including repeated values. HTTP/2 retains the request's weight through extension
cleanup and attaches an exclusive dependency on the newest active stream in the lowest band whose
weight is equal to or greater than the new request. A newer stream in a higher
band cannot displace an existing stream in the request's own band. Closed/reset streams and requests without an
explicit weight cannot become dependencies. Requests without the new option
keep the connection's original policy. State belongs to the connection; no
cross-origin or process-wide stream counter is used.

Surf maps its internal request priority to weights 256, 220, 183 and 147.
The scheduler value is independent of page-authored Priority headers: the Chrome
158 control proves that an authored `u=0` fetch retains weight 220 and keeps its
header even over HTTP/1. Only browser-generated Priority is suppressed on HTTP/1. The
frozen Chrome 158.0.8127.108 control is checked for every recorded stream (re-measured
on 158: weights 256/220, exclusive, PriorityLowerBound chaining — identical to the 156 baseline). A raw localhost
TLS/ALPN test inspects the actual HEADERS frame flags, weights, stream IDs and
dependencies for concurrent mixed-priority requests. A separate cold HTTPS
HTTP/1 test compares Priority absence against the Chrome control.

## Verification boundaries

Preparation and a successful Cargo package verification are not publication.
Before upload, validate the exact `.crate` archives with the transport consumer
and the core suite, retaining SHA-256 hashes and stage receipts. After upload,
verify registry readback and a consumer without replacement sources. Use the
publication controls in the parent directory; never substitute a Git dependency
or a workspace patch for proof of registry consumption.

`prepare.py` also preserves upstream licenses and source identity, enforces
exact package versions, and produces all eight packages in dependency order.
Only the five new distributions require upload; do not republish native 0.5.6.

## Priority-band correction

Chrome 158.0.8127.108's `Http2PriorityDependencies::PriorityLowerBound` chooses the
lowest eligible priority band, then that band's newest stream. The prior 0.5.20
distribution incorrectly chose the newest stream across all eligible bands.
The held-response localhost control in
`harness/detection/h2-priority-band-control.mjs` measures medium streams 3, 7 and
11 interleaved with high streams 5 and 9: medium 7 depends on 3, and medium 11
depends on 7. Responses remain open, so completion timing cannot change the
answer. The source-hashed Chrome fixture records connection-local stream IDs.

The patched upstream protocol regression holds ten mixed-band streams open and
asserts their actual HEADERS frames. It failed before the fix (stream 11 chose
parent 9 instead of 3) and passes after. Separate cases exclude completed, reset
and unmarked streams. The five exact distribution versions move together to
retain protocol/runtime type identity; upstream pins and TLS packages stay fixed.

## Native preflight header handoff

The HTTP/2 `ResponseHeaderHandoff` request extension and wreq's
`http2_response_header_handoff` opt in to a header-consumer receive turn. After
final response HEADERS without END_STREAM, the connection gives its consumer a
receive turn while continuing to flush writes. Wreq caps this turn at 10 ms via
its existing runtime timer. HTTP/2 polls the supplied deadline and registers the
connection waker, so held bodies cannot indefinitely block unrelated responses,
RST_STREAM, PING or GOAWAY. A successfully queued next request releases the
handoff sooner, as do body/trailer demand, body drop, local reset and final
stream reference retirement. Informational responses, END_STREAM HEADERS and exhausted
stream capacity do not pause reads. Unmarked requests keep the normal pipeline.
The runtime-neutral HTTP/2 option requires a finite timer factory. It starts
only when the final response headers arrive, on the connection driver's runtime.
The low-level timer factory and its future's poll/drop run under the HTTP/2
connection mutex and must not synchronously re-enter the same connection. Wreq's
runtime sleep uses only the runtime's timer reactor.
The deadline preserves liveness even when the actual request uses another pool
and its upload producer awaits a response already pending on the preflight pool.

Surf enables it only for CORS OPTIONS requests. The native authorization guard
keeps the unused body unpolled through the actual request's header exchange;
cache hits, errors and cancellation drop the same guard. Dispatch therefore
chooses a dependency while OPTIONS is still a real open stream, before its
buffered END_STREAM is read. No closed stream IDs or fixture-specific parents
are retained. The existing document owner still cancels and bounds body draining.

The protocol test pre-buffers response HEADERS plus DATA/END_STREAM in one flush;
the actual follow-up HEADERS must depend on that live preflight. The TLS test
repeats this through Surf's real wreq and authorization path. Its cancellation
case holds both responses open and requires real RST_STREAM frames for both.

The retained-body protocol cases require another response, PING, GOAWAY and
RST_STREAM to progress without dropping the marked response. A real two-pool
Surf regression starts GET on the manual pool, holds OPTIONS there, then sends
an upload on its separate pool whose producer awaits that GET. The old unbounded
gate times out; the bounded native timer breaks the cycle without canceling GET.

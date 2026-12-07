# Cold-page HTTP/2 priority evidence

A frozen dependency ID is one timing observation. Thirteen fresh-profile runs
of the re-measured Chrome 158.0.8127.108 battery (identical to the 156 baseline: weight 256/220, exclusive, PriorityLowerBound chaining) produced both iframe and root GET
parents. Runs 8 and 12 used the same request order and IDs (iframe 9, GET 11),
but the GET parent was respectively 9 and 0. Runs 0 and 3 likewise produced
font-style and root POST parents with the same preceding request order.

The original Chrome fixture, `identity-diff.mjs`, every strict delta and every
strict count remain unchanged. The lifecycle checker is a separate behavior
check. It does not declare whole-browser or whole-graph equivalence.

`h2-priority-lifecycle.test.mjs` verifies the separate source-bound client-event
capture in `fixtures/h2-priority-lifetimes-chrome156.json`. The Chrome capture
uses a complete, gracefully flushed NetLog. The native capture adds logging
only to a private copy of the exact published H2 dependency. Every native
request is uniquely joined to its raw server stream ID and connection; reused
allocation addresses are separate verified connection epochs. No response,
EOF, request ID or production algorithm was changed. Logging can change the
timing of the observed run.

The checker reconstructs each stream from client request/response END_STREAM
and reset events. Both halves must end before a stream is closed. Sixteen
authored cold-page request classes must each appear once. Independently pinned
Chrome weights and exclusivity remain exact. The selected parent must be the
newest live stream in the lowest eligible weight band on the same connection,
or root when no eligible stream exists. Tests reject missing requests, omitted
parents, wrong bands, stale/unknown/self/future parents, changed weights,
changed exclusivity, invalid pins and changed event artifacts. The existing
held-stream Chrome controls and native `transport_http2_priority` /
`preflight_http2_handoff` controls remain required.

The fixture binds source hashes, actual producer binaries, raw artifacts and
normalized events. The test also hashes the native workspace sources and lock
file, so a changed candidate cannot reuse the old native behavior capture.
Re-capture and review evidence after native source or dependency changes; do
not update source hashes alone. The raw local receipt and capture drivers for
this run are in `/tmp/turbo-surf-iframe-get-control-proof/receipt.json`.

Run the offline JavaScript check:

```sh
node --test harness/detection/h2-priority-lifecycle.test.mjs
```

Run the current native backend controls with loopback access:

```sh
cd rust
cargo test -p turbo-surf-core --features impersonate \
  --test transport_http2_priority --test preflight_http2_handoff
```

The joined candidate capture (release `ce1b46c6`, tree
`1f447df9144a504d3098c68ee5d0bee422823bc4`) includes the used-font readiness fix.
The font request now precedes POST. The exact frozen comparison still records
POST parent 1 versus native parent 0. The native client trace records that the
font response END_STREAM has been received before POST dispatch, so root is the
correct parent for that observed state. The independent graph checker accepts
all 16 native cold-page dispatches and all 17 Chrome dispatches. Held/live,
closed, body-send, reset and wrong-parent counterexamples remain tested.

The former broad `h2-stream-priority` known-gap rule is retired on this behavior
evidence. It is not replaced with a timing allowlist. Raw frozen H2 deltas remain
`tell` rows, and neither the frozen fixture nor the strict comparator changes.
The remaining known gaps and non-H2 tells remain visible. Exact counts and source
pins are in `docs/release/0.8.8-h2-lifecycles/receipt.json` and `strict-diff.json`.

## Normal battery gate

The ordinary `reversion-chrome.mjs` check and native record paths now invoke the
behavior gate. It always requires proof for a cold H2 capture, including runs
with no literal priority delta. Missing trace, stale source or binary, altered
artifact, detached dependency, invalid parent/weight/exclusivity or incomplete
capture fails closed.

The native identity report comes from an **untraced** run. A separate traced
control uses the same executable bytes and compiled source fingerprint. Its
published H2 backend is authenticated against Cargo's actual dependency edges
and the checksum-pinned original archive. The builder cleans H2 and the engine's
own units before stamping the compile-time source fingerprint. The two raw runs
are retained and labelled separately; untraced client lifetime is not claimed
to have been directly observed. All non-parent identity fields, including H2
handshake ordering, remain gated by the untraced strict diff.

The trace uses the published crate's existing tracing feature. No private H2
source patch is used in this normal path. Selection timestamps come from queued
HEADERS events under the stream lock. Later scoped writes establish connection
identity only. Receive closure comes from post-transition committed state, not
server writes or pre-validation receive logs. Ambiguous identities, omitted
commits and unsealed traces are rejected.

Branded frozen Chrome and the Chrome-for-Testing control retain separate exact
producer hashes. Their product, revision, V8, H2 settings/preamble and priority
bands must match. Their TLS fingerprints differ and are reported as such; this
control does not establish JS or header identity equivalence.

`docs/release/0.8.8-h2-normal-gate/receipt.json` records the final genuine run.
Its untraced H2 handshake matches the frozen fixture. The raw POST parent delta
remains a `tell`. The H2 behavior gate passes; the overall native check still
returns 12 for three OS platform-version fields. This is not a full identity
parity claim. Coverage limits for harness I/O are recorded explicitly.

Use the normal builder, or supply an attested binary with its matching
`.h2-build.json` sidecar. Optional `--h2-cargo-config` selects the same explicit
Cargo source configuration for authentication, cleaning and building.

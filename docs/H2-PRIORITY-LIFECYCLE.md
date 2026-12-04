# Cold-page HTTP/2 priority evidence

A frozen dependency ID is one timing observation. Thirteen fresh-profile runs
of the unchanged Chrome 156.0.8078.80 battery produced both iframe and root GET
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

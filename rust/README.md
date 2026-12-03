# turbo-surf — Rust port

Native-speed core of turbo-surf. Premise: turbo-dom ships as a pure Rust crate,
so the browserless crawler is Rust too. The only piece that *must* stay JS is the
`@playwright/test` drop-in façade (agents `import` it inside their own Node
process); it's a thin shim over the napi addon — all the muscle is Rust.

turbo-dom is consumed through the public `turbo-dom-parser` alias and its pure-Rust
`rtdom::Tree` (handle-based `u32` DOM, no napi/wasm boundary). The workspace
pins `turbo-dom`, `turbo-dom-layout`, `turbo-dom-raster` and
`turbo-dom-browser-env` to the published 0.8.8 crates. See
[Cargo.lock](Cargo.lock) for registry checksums and [PUBLISHING.md](../PUBLISHING.md)
for release verification. The single
V8 binding is the registry `turbo-dom-v8` 158.0.0. Since 0.6 turbo-dom brings the one Chrome-checked selector engine, the
original-UTF-16 payload/name/parser APIs, native custom states and checkedness, native
mutation batches and bounded storage collection (the per-release history is in
[CHANGELOG.md](../CHANGELOG.md)).
The canonical binding consumes collection through the public API with genuine
weak wrapper roots and native job pins. Real V8 GC notifications schedule a
bounded scan after completed host operations; no Tree traversal runs inside the
GC callback. Limits are 250,000 nodes, 2,000,000 edges and 64 MiB retained payload
per Tree, with at most 256 Documents. Rejection leaves that Tree unchanged and
is retained in host diagnostics; earlier Trees in a multi-document scan may have
committed. Native DOM state is isolate-owned;
PageSessions enter their V8 isolate and native world for each future poll, then
restore the caller before yielding.

## Native document input

`PageSession::documents(page_id)` returns opaque references to live physical
Documents, including cross-origin child frames. Input, reads and evaluation use
these references; equal URLs do not identify a Document. Navigation, detachment
or closure invalidates old references. Input-triggered navigation and POST
responses commit to the actual owning Page, including popups whose opener closed.

`mouse_input` and `mouse_input_in_document` accept typed `MouseCommand` values;
`input` also accepts `{"mouse":{"kind":"move","x":120.5,"y":80.25,"steps":3}}`.
Coordinates are fractional CSS pixels in the owning Page's top-level viewport.
Position, hit testing and primary pointer coordinates retain fractions. Chrome's
legacy mouse/click/contextmenu/auxclick coordinates floor to integer CSS pixels;
movement deltas use differences between floored Page positions, including negatives.
The native hit test chooses the target, including child frames, overlays and
pointer capture. Frame conversion supports admitted affine transforms and scroll;
CSS zoom or unavailable/singular frame geometry returns an explicit error.
Moves use bounded linear interpolation with an exact final point. Down/up/click
support left, middle and right buttons, click counts 1–3 and per-command
Alt/Control/Meta/Shift modifiers. Omitted modifiers inherit the Page's held keys;
an explicit array overrides one command, and `[]` clears its flags.
`modifier_input` and `modifier_input_in_document` accept typed modifier down/up
commands. They share held state across Page frames, grant no user activation,
and reset on main-document navigation. Failed operations restore earlier holds
without fabricated keyup events. See [KEYBOARD-MODIFIERS.md](crates/turbo-surf-render/KEYBOARD-MODIFIERS.md)
for the bounded contract; full keyboard editing remains
[#542](https://github.com/miaskiewicz/turbo-surf/issues/542).
Seeded human gesture planning belongs to
[#541](https://github.com/miaskiewicz/turbo-surf/issues/541); the native primitives
here use deterministic explicit cursor positions and linear steps.
Click delay uses cancellable host time, including with accelerated Window timers.
It is bounded to 10 seconds, and a
move has 1–1000 steps. Admission validates the complete mouse batch before events.
Repeated downs and unmatched ups are no-ops in this physical-device protocol;
raw Chrome CDP can inject duplicate events and even an unmatched auxiliary click.
For valid chords, the first release consumes the shared click candidate. Later
releases emit up events with zero detail and do not manufacture another click.

New Page creation accepts `PageSessionOptions::initial_cursor` with a validated
fixed or bounded seeded `InitialCursorPolicy`. It resolves once before page
scripts and never reads system entropy. See [INITIAL-CURSOR.md](crates/turbo-surf-render/INITIAL-CURSOR.md)
for bounds, deterministic seeding and first-motion behavior.

One Page owns its pointer position, held buttons and frame routing. Explicit
`initialize_cursor` sets a finite in-viewport position without dispatching events;
the default planning origin is (0, 0), with zero movement on the first event.
Resize does not clamp the pointer or synthesize motion. Position survives
navigation; old document references do not. Failed or canceled input clears held
state and capture without inventing pointer-up events. Guest conversion that
renames a constructed event is rejected before granting trust or activation.

After dropping an input future, call `cancel_document_input` with its original
Document reference; cancellation remains valid after that document navigates or
closes. The next input also cancels an abandoned run before dispatch. Already
delivered events and admitted navigation are not rolled back. Drivers can install
a fresh `Arc<AtomicBool>` with `set_command_cancel_flag` for each command; another
thread can then stop subsequent trusted events while a synchronous guest handler
is still running. Existing execution budgets bound that active handler.

## Crates

| Crate | Scope |
|-------|-------|
| `turbo-surf-core` | Tier 1 — net / cookies / robots / url / frontier / crawl scheduling / cache / measure |
| `turbo-surf-page` | Tier 2 — `TurboNavigator` (fetch+parse over `rtdom::Tree`) |
| `turbo-surf-view` | extraction & views — extract / visible / aria / ax / locator / markdown / text / schema / query / xpath / hydration / dom-ops / actions |
| `turbo-surf-render` | Tier 3 — `deno_core` isolate + the rtdom↔V8 DOM binding (JS execution / hydration); native live layout over `turbo-dom-layout` |
| `turbo-surf-py` | PyO3 binding and PyPI wheels |
| `turbo-surf-transform` | swc TS/JSX → classic JS for the render tier |
| `turbo-surf-napi` | the `.node` addon — in-process bridge from the core to Node (+ stateful `Session`) |
| `turbo-surf-mcp` | stdio JSON-RPC MCP server — native binary, full 80-tool surface over a stateful session |

Native layout/paint, canvas rasterization and system text measurement (optional
Metal WebGL and CoreText) live in turbo-dom's `turbo-dom-raster` 0.8 family, which
mcp/napi/py depend on (forwarding its `gpu-metal` / `coretext` features, and its
`avif` / `jxl` image decoders, which are on by default); the layout engine is
`turbo-dom-layout` from that same dependency graph. turbo-surf no longer depends on
turbo-html2pdf.

`cargo test --workspace` runs the offline engine suite. Required gates also include
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check`;
the root npm test command checks versions, the addon/shim and detection harness too.

The render tier consumes `turbo-dom-layout` for native live-tree
box geometry, transforms, element scroll metrics and point-hit regions: its live-DOM
input (`turbo_dom_layout::live`) styles the page's own composed tree in place from the
rules surf matched per tree scope, and its `cssom_view` modules (moved from this crate)
compute the CSSOM-View answers. Each read lays out the DOM as it is at that read:
a capture that a mutation outdated (the tree's version moved) is taken again rather
than laid out stale. Installed fonts come from turbo-dom-layout's process-wide
`FontRegistry::system(SystemFontPolicy::Html)`. It reads private actual CSSOM state
without guest getters or HTML rewriting. Supported
contracts and remaining inline/caret/scroll/layout limits are recorded in
[LIVE-GEOMETRY.md](../harness/detection/LIVE-GEOMETRY.md).

## Build profiles and feature flags

[Build features](../docs/BUILD-FEATURES.md) lists every workspace feature,
its defaults and forwarding, toolchains, platform targets and exact release
commands. MCP/NAPI default to impersonation plus AVIF/JPEG XL; standalone
Python defaults to those image decoders with the rustls resource transport.
Cargo features unify across a build, so whole-workspace results do not prove a
standalone wheel's feature graph.

`gpu-metal`, `coretext` and `native-sdk-frame-read` are opt-in. The
[GPU bridge](../docs/GPU-BRIDGE.md) documents which embedders install execution
callbacks and how software fallback differs from actual GPU execution. A feature
name alone does not establish hardware use, native-SDK identity or pixel parity.

## Registry dependency identity

The seven direct Rust dependency aliases retain the existing source/API names.
The Deno core/extension 0.x.2 family and the unchanged V8/serde adapters resolve from crates.io. The four turbo-dom 0.8-family
crates and the single V8 binding use the exact integration pins described above. The
named distribution family is (turbo-surf publishes twelve; the V8 binding comes
from turbo-dom):

| Registry package | Exact version | Direct Surf alias or graph role |
| --- | --- | --- |
| `turbo-surf-wreq` | 0.16.1 | `wreq` |
| `turbo-surf-wreq-util` | 0.2.0 | `wreq-util` |
| `turbo-surf-btls-sys` | 0.5.6 | transport native dependency |
| `turbo-surf-btls` | 0.5.6 | transport dependency |
| `turbo-surf-tokio-btls` | 0.5.6 | transport runtime dependency |
| `turbo-dom-v8` | 158.0.0 | the native V8 binding (turbo-dom's rusty_v8 fork; the only V8) |
| `turbo-surf-deno-v8` | 0.4.2 | `v8` (the shared facade) |
| `turbo-surf-serde-v8` | 0.321.2 | shared value conversion |
| `turbo-surf-deno-core` | 0.412.6 | `deno_core` |
| `turbo-surf-deno-bench-util` | 0.253.6 | upstream test/benchmark identity |
| `turbo-surf-deno-crypto` | 0.273.6 | `deno_crypto` |
| `turbo-surf-deno-webidl` | 0.259.6 | `deno_webidl` |
| `turbo-surf-deno-web` | 0.290.6 | `deno_web` |

The core host API cancels only unfinished module work in an authenticated document
context. Compiled module maps and healthy namespaces remain available for later
imports; guest JavaScript receives no cancellation capability.

The distribution generators retain upstream versions, native archive URLs,
licenses and reviewed source pins while mapping every internal dependency to the
same named family. Transport uses wreq `4ed3cf0c`, wreq-util `5715529`,
btls `f5a8a48` and BoringSSL `f1f2556`; the V8/crypto sources retain native weak-slot
teardown and private-key construction/clone hardening. Reproduction, source pins
and actual-archive/registry consumer procedures are in
[release-deps](release-deps/README.md) and
[DENO_CRYPTO.md](release-deps/deno/DENO_CRYPTO.md); the V8 fork's patches, pins and
generator live in turbo-dom (`crates/turbo-dom-v8`).

The release/v0.8.8 graph selects V8 158 and requires its matching patched SDK
archive and binding, each with a verified SHA-256. Deno enables the `simdutf`
variant. See [SDK inputs](release-deps/deno/README.md#v8-158-candidates).
Earlier native154/155 profile results do not validate this new graph. Source,
actual-archive and real-registry checks remain separate evidence scopes.

## Tier 1 — `turbo-surf-core`

Direct ports of the JS modules, same behavior and edge cases:

- `url` — `resolve` / `canonicalize` (tracking-param strip, query sort, frag drop) /
  `is_http_url`. Frontier dedupe basis.
- `frontier` — canonical-dedup URL queue with depth + ring cursor.
- `robots` — robots.txt parse, per-agent grouping, longest-match Allow/Disallow with
  `*`/`$` wildcards (hand-rolled glob, no regex dep), TTL cache; injected
  `RobotsFetcher` → offline-testable.
- `cookies` — RFC 6265 subset `CookieJar` (domain/path scope, Secure, HttpOnly,
  Expires/Max-Age, SameSite; `storageState` round-trip). Times are `f64` ms (session
  cookie = `f64::INFINITY`). Script-visible cookie access excludes HttpOnly cookies
  and rejects script overwrites of them. Self-contained HTTP-date parser (no chrono).
- `net` — `fetch_html` over wreq/BoringSSL by default (`impersonate`), or reqwest/rustls
  with that feature disabled. `websocket` upgrades `wss:` over the same transport
  (Chrome's https ClientHello with ALPN `http/1.1` only, #179); the rustls build dials it
  with tokio-rustls and writes the head raw (#189). Charset sniff, byte
  cap, content-type gate, CookieJar round-trip, manual per-hop redirect follow, and a
  **shared pooled `build_client()`** passed via `FetchOptions::client` so connections
  + TLS sessions are reused across pages. `request_context` derives destination/mode,
  referrer/Origin and credentials policy, with PSL site classification and session-scoped
  Accept-CH opt-ins. `FetchOptions::client_hints` shares this state with page execution.
- `http_cache` / `compression_dictionary` — session-owned HTTP representations and
  partitioned, origin-scoped compression dictionaries; genuine selected hash/ID
  negotiation and bounded incremental Brotli/Zstandard decoding. The renderer owns
  policy-aware background Link
  discovery; see [controls and bounds](../harness/detection/COMPRESSION-DICTIONARIES.md).
- `crawl` — frontier-driven scheduling: global + per-host concurrency, per-host
  politeness, retry/backoff, depth/page caps, robots gate. Fetch+parse seam is the
  `Navigator` trait (tier-2 `Page` implements it).
- `cache` / `measure` — `ResponseCache` (304/storageState) and crawl summaries.

### Host origin restrictions

Set `TURBO_SURF_ALLOWED_ORIGINS` before starting the host process to restrict
Surf's native networking to a JSON array of exact origins, for example
`["http://localhost:3000","http://localhost:3301","https://auth.example.test"]`.
The policy is captured on first native use and cannot be changed by page code or
later environment changes. With the variable absent, ordinary browsing is
unchanged. A present empty array denies all network origins; malformed JSON,
non-Unicode values, wildcards, credentials, paths, queries or fragments in entries
fail closed. Scheme, canonical host and effective port must match; `ws:`/`wss:`
origins require their own explicit entries.

Admission runs before native cache access, DNS/socket connection and every
redirect hop, including scripts/modules, frames, images, stylesheets, fonts,
fetch/XHR/CORS preflights, screenshot asset fetches, native reports and WebSocket
handshakes. Existing CSP, CORS, mixed-content and TLS checks still apply. Local
`data:`/`blob:` resources retain their existing scheme/security handling.
Challenge solvers and browser sidecars are disabled while this restriction is
configured because their independent clients cannot enforce the same hop policy.

This constrains Surf's native transports, rather than acting as an OS firewall.
Host-side Node/Python code and separate provider services require their own
network restrictions. `Page.route()` alone does not cover native resource
loaders. Native denial errors and blocked script/module console diagnostics omit
URL queries; explicit network logs/traces retain their documented request
metadata and should not be printed with secret-bearing URLs.

Browser-context offline conditions are separate from host authorization. Shared
`ClientHints` state carries connectivity into tabs and frames; API request contexts
fork connectivity while retaining their transport identity. Offline mode fails
new native sends after fresh HTTP-cache admission, leaves already-started HTTP
responses running, and does not queue or replay HTTP writes. The host-origin
policy still applies before cache admission and every hop. The Playwright shim
also updates `navigator.onLine` and trusted online/offline events; established
WebSocket frames wait for reconnection on the same socket.

## Tier 2 — `turbo-surf-page`

`TurboNavigator` implements `crawl::Navigator` — fetches via `net::fetch_html`,
parses with `Tree::parse`, projects a `Nav` (title + absolute-resolved `<a href>`s).
The tier-1 `crawl::crawl(opts, nav)` driver runs unchanged over it. `parse_nav` is
pure (no network) and offline-tested end to end against the scheduler.

## views — `turbo-surf-view`

The extraction/interaction surface over the same `rtdom::Tree`: `extract`, `visible`
(cascade), `aria`/`ax`/`aria_snapshot`, `locator` (by_role/text/label), `markdown`,
`text`, `schema`, `query`, `xpath`, `hydration`, `dom_ops` (checked/editable/css/
select), `actions` (fill/submit/click-intent). All pure + offline-tested; a
differential `tests/parity.rs` checks them against a committed JS golden.

## Tier 3 — `turbo-surf-render`

The JS-execution path, end to end over a **real DOM**. The page's own scripts run on
a `deno_core` V8 isolate against a genuine `document`, mutate the turbo-dom tree in
place, and the render returns the hydrated HTML (the Lane B contract).

- Boots a **`deno_core` V8 isolate** (true isolate — host heap unreachable from
  guest; a runaway-execution **budget** watchdog terminates a wedged script).
- **The DOM is a native `rtdom`↔V8 binding** — `browser_env` from the
  [`turbo-dom-browser-env`](https://github.com/miaskiewicz/turbo-dom) crate (the
  battle-tested binding turbo-test also runs React + Testing Library on; it moved
  there from turbo-test). A JS DOM node is a V8 object holding a turbo-dom handle in
  an internal field; methods/accessors are native callbacks straight onto `Tree`. No
  JS-DOM-in-JS-VM indirection. turbo-surf-render depends on it (feature
  `host-internals`) and keeps no copy: page loads use its `install_html` /
  `install_independent_*` / `document_html`, and surf's native services over its
  documents (`src/live_layout_dom.rs`, `src/compression_dictionary_dom.rs`) use its
  host-only `host_internals`. Binding changes land in turbo-dom.
- The runtime in [`src/runtime.rs`](crates/turbo-surf-render/src/runtime.rs) grafts
  that binding onto deno_core's context, then layers the non-DOM `window` env a real
  page needs (`navigator`, `location`, virtual timers + real microtasks, `fetch`/XHR
  **over the tier-1 net stack**, `URL`, `crypto`(+`subtle`), `MessageChannel`,
  `ReadableStream`, `AbortController`, `BroadcastChannel`, `WebSocket`/`WebSocketStream`/
  `EventSource` over native transports (#144),
  `document.cookie` bridged to the shared `CookieJar`, observers, history) + the
  hydration pump (executes injected `<script>` chunks, drains to quiescence).
  Host-owned hydration diagnostics retain the last lifecycle phase and completed
  post-load pump count, including on watchdog interruption. Bounded pump completion
  is not a global-idle guarantee. The detection harness can opt into private native
  Inspector CPU profiles without changing the execution budget.
- **`fetch` is real** (async, event-loop-driven; relative URLs resolve against the
  page base) — promise/`await`/timer-driven hydration settles before serialization.
- `run_with_dom` (the sync evaluation path) retains its isolate and native DOM for
  repeated calls with identical HTML. Changing the HTML creates a fresh isolate,
  clearing lexical declarations, globals and modified intrinsics. Fresh page hydration
  also uses independent runtimes. `render_page_pooled` keeps its public compatibility
  name but currently opens a fresh runtime on every call; the former cross-page boot
  optimization was removed to preserve isolation.
- `transform` (`turbo-surf-transform`, swc) turns a TS/JSX bundle into classic JS
  so it runs under the tier.

## glue — `turbo-surf-napi` + the Playwright shim

`turbo-surf-napi` is the `.node` addon: a stateless functional surface (markdown /
text / links / extract / getBy / accessors / actions / evaluate / render / transform)
plus async `fetchHtml` / `request` / `crawl` and a stateful `Session` (retained tree,
worker thread), plus `nodeSnapshot` (a one-crossing batch of a node's state reads).
The `rust/playwright-shim/` package is the `@playwright/test` drop-in backed by it
(Page / Locator / expect's five assertion classes / BrowserContext / fixtures /
`chromium`, plus a `--import register` resolve redirect so vanilla specs run on the
no-browser Rust engine, unedited). Coverage map:
[`playwright-shim/LIMITATIONS.md`](./playwright-shim/LIMITATIONS.md).

## Build / test

```
cd rust
cargo test --workspace        # full offline suite
cargo clippy --workspace --all-targets
cargo fmt
cargo build --release -p turbo-surf-napi   # build the .node addon (then node addon tests / harness)
```

## Detection diagnostics

See [`../harness/detection/README.md`](../harness/detection/README.md) for a fresh-jar
Chrome/native comparison with all native fingerprint/raster features enabled.
The [Chrome parity runbook](../harness/detection/CHROME-PARITY-RUNBOOK.md) lists
the SDK setup, every required opt-in, executable/addon selection and validation order.
`PageSession::open_with_init_script` installs opt-in diagnostics before page scripts;
`TURBO_SURF_HTTP_TRACE` records native application HTTP requests, responses and decoded
bodies. These are raw local diagnostics, not a TLS packet capture. Current Google
observations and unresolved gaps are in
[`../harness/detection/FINDINGS.md`](../harness/detection/FINDINGS.md).

# Automatic crawl strategy

`detect_strategy` performs real native navigation in the selected session. It returns a
bounded, evidence-led decision: `fetch`, `render`, `blocked`, or `undetermined`, plus
signals, confidence, the current fingerprint, and the attempted recovery steps.
It does not select a mode from script size or vendor cookie names alone.

```json
{"name":"detect_strategy","arguments":{"url":"https://example.com/","probe":true,"allowBrowser":false,"deadlineMs":30000}}
```

A usable static response chooses fetch. An empty shell is rendered in the existing
native V8 engine; only actual new content proves that JS is required. A challenge
first runs its own scripts natively. Cookies earned there are tested by native HTTP
replay. A browser mint runs only after explicit `allowBrowser:true` and successful
`provision_browser_sidecar` in that same session. Page content never authorizes a
browser download, a command, or provider spending. Failed recovery returns its
actual evidence and an explicit escalation recommendation.

`set_mode` accepts `auto`, `no-js`, `fetch`, `fast`, `secure`, `js`, and `render`.
`fetch` is the no-JS alias; `render` is the JS alias. Setting auto probes the explicit
URL, or the current HTTP URL. Without either it reports `pending_navigation:true`.
Later lightweight navigations run the detector. Mode and animation options validate
before configuration changes.

```json
{"name":"set_mode","arguments":{"mode":"auto","allowBrowser":true,"deadlineMs":30000}}
```

Auto crawl and batch use the selected session's real jar, headers, fingerprint,
network authority, proxy configuration, and cancellation owner. One local session
navigation runs at a time; concurrency remains an upper bound for scheduler work.
Robots and actual navigation starts retain per-host pacing. Batch preserves input
order and duplicates. Crawl extracts links from the actual chosen native document,
including links created by JS.

## Per-host verdict cache

`detect_strategy` stores its final result keyed on the origin of the navigated
URL for 10 minutes, bounded at 128 hosts with oldest-first eviction. A read-only
`strategy_verdict` tool returns the fresh cached recommendation for a URL (or
the current page) without starting a navigation or any network traffic:

```json
{"name":"strategy_verdict","arguments":{"url":"https://example.com/"}}
```

It replies with `{cached, origin, ageMs, ttlMs, recommendation}` when a fresh
entry exists and `{cached:false, origin, ttlMs}` otherwise. The cache lives on
the Session and is wiped when the Session is reset.

## Auto-applied solver

The `detect_strategy` result includes an `appliedSolver` field. When a
recommendation names a solver and the session has no caller-configured one,
Surf installs the matching production path:

- `browser` when `TURBO_SURF_BROWSER_CMD` is set (or the managed sidecar is
  provisioned),
- `hyper` when a real `HYPER_API_KEY` is set,
- `scrapfly` when a real `SCRAPFLY_API_KEY` is set.

The experimental in-house scaffolds (`cloudflare`, `awswaf`, `akamai`,
`recaptcha`) are never auto-installed; the result reports the skip reason
(`experimental-opt-in-only`, `no-provider-key-or-browser-command`, or
`caller-already-configured`) so a caller can tell why.

## Denial-driven profile swap

When a denied or challenge-marked response carries a drifted caller profile
(and identity is not locked, the response is not rate-limited, and the status
is not an auth/legal block of 401/407/451), the strategy decision selects the
native baseline for one bounded replay before the render/sidecar escalation.
The attempted step is reported as `profile-compatibility-retry` with reason
`denial-with-identity-drift`; a rollback carries the actual
`access-control-not-compatibility` reason when the baseline retry also failed.

A retained Page keeps its native navigation policy. `detect_strategy`, auto crawl,
and auto batch use isolated lightweight work and merge only completed cookie changes
back into the current native jar. They preserve the retained UI and unrelated native
cookie writes. Direct retained Page navigation continues through its existing
navigation and beforeunload gates.

## Ordinary profile consistency

The bounded `ordinary-native-baseline-v1` policy handles an implicit native
identity mismatch on an ordinary, sparse, scripted 2xx page in a fresh owned
context. Its sole candidate is the measured native registry baseline. The
broader denial-driven profile retry criterion in #649 remains unimplemented.

An explicit User-Agent, identity header, fingerprint, context locale, or active
browser identity lease keeps caller control. Usable pages, denial/challenge or
vendor evidence, active rate limits, and ambiguous evidence retain the current
choice. Shared work contexts and retained native Pages retain the original
identity with `reason:"shared-or-retained-context"`; this policy does not rebind a
live realm. A retained choice reports its reason rather than a failed application.
For example, an explicit caller UA yields these selected fields:

```json
{"profileSelection":{"action":"retained","reason":"explicit-user-agent","applied":false,"committed":false,"attemptedCompatibilityRetry":false,"rollback":null,"policy":"ordinary-native-baseline-v1","scope":"exact-origin","retryLimit":1,"candidateExecution":"isolated-native-http-only","liveContextRebound":false,"crossEngineCoherenceCertified":false}}
```

The same `detect_strategy` request controls apply; selecting the native baseline
grants no browser permission:

```json
{"name":"detect_strategy","arguments":{"url":"https://example.com/","probe":true,"allowBrowser":false,"deadlineMs":30000}}
```

There is at most one isolated native HTTP candidate within the operation's
existing absolute deadline. It uses its own cookie, Web Storage, and learned
client-hint state. The candidate runs no guest JS, rendering, or environment-read
probe. `applied:true` means the baseline was staged for that isolated HTTP try;
`committed:true` means successful adoption by the original native owner. The
selected profile is scoped to one canonical HTTP(S) origin, including scheme
and port.

A usable, same-origin, non-denied, non-challenge response with no active rate limit
is eligible for adoption. Before original writes, Surf validates the cookie delta,
completed response source, exact-origin profile, bounded response-effects journal,
and remaining deadline. Adoption then synchronously merges tracked cookie writes,
the native page/response and profile into the original owner, and runs its original
response callbacks for actual captured HTTP effects. Existing cookie/storage
backings and their owners stay in place. The response journal allows at most 16
records and 256 KiB; the initial cookie snapshot allows 8 MiB. Choices belong to
one session, with at most 128 exact origins; named sessions do not share them.

Unusable, rate-limited, cross-origin, failed, or canceled candidate work is
discarded before it writes to the original owner. Candidate cookies,
Clear-Site-Data effects, and learned hints are discarded with it. When budget
remains, normal native rendering may continue with the original identity; that
fallback is not successful profile normalization. Deadline/cancellation still
ends the operation. The result reports `action`, `reason`, `origin`, `applied`,
`committed`, `attemptedCompatibilityRetry`, and `rollback`, plus registry version
evidence. Rollback reasons distinguish request failure, rate limiting, a different
final origin, access-control evidence, and no usable same-origin result. Capacity
or admission can instead report `unavailable`.

The candidate grants no browser launch, download, external provider call, or new
network authority. Its fallback does not escalate to a browser. This limited
fresh-context policy does not implement retained/shared-context atomic adoption
or automatic identity rotation after denial. `liveContextRebound` and
`crossEngineCoherenceCertified` remain false.

## Evidence bounds

Inspection is geometry-free. It excludes script/style/template/noscript text from
meaningful text, records hydration and vendor evidence separately, and caps input
at 4 MiB, 100,000 nodes, and depth 512. A vendor cookie or ordinary embedded widget
alone does not establish a blocking wall.

## Diagnostic context

The optional environment-read diagnostic uses an owned snapshot of the selected
session's fetched HTML and HTTP(S) URL, cookie jar, ordinary partition-zero
localStorage, and that tab's sessionStorage (#645). It records the fetched response
metadata and eligible request-header values at diagnostic admission. Later session
changes do not replace those frozen values. Network authority and offline
revocation remain active; script resources use the admitted request state.

### Original-document diagnostics

MCP `probe` and the optional `detect_strategy` read diagnostic run the original
fetched HTML once for the main document in a separate native isolate. They reuse
normal native script
preparation, classic execution, module loading, effective `Node.baseURI`, and the
fetched response/meta CSP. Static dependencies and dynamic imports use the native
module loader. Classic resource downloads also use that native effective base,
including an empty or first-of-multiple base element and supported `base-uri`
admission. No replacement first-base or CSP evaluator runs in MCP.

This path preserves the native support for nonce/hash checks, report-only policy,
CORS, integrity, response MIME, and redirects. Unsupported native policies stay
visible. It does not import the retained UI's live DOM. Cookie, Web Storage, and
response-side effects stay in the diagnostic copy and are discarded. IndexedDB,
Cache Storage, HTTP cache, client pools, and ephemeral storage partitions start
fresh; no diagnostic cookie or storage write commits to the selected session.

The observation scope is the main document. Attempted worker or cross-frame/new-
realm script execution is explicitly refused, not returned as a successful empty
inventory. Actual form submission is refused before Surf collects submission data
or starts navigation; a page catching the script error cannot clear the host failure.
Form-state checks and canceled submit events that never submit remain unaffected.
These are diagnostic-only boundaries, not claims about normal page-engine support.

Input containing a parsed HTML-namespace `noscript` element is unavailable before
worker admission or source execution on published turbo-dom 0.8.11. This includes
such an element inside template content or an HTML integration point. Comments,
attributes, script strings, and SVG-namespace `noscript` alone do not trigger this
input check; dynamically created elements are not blanket ancestor-blocked.
The missing native scripting-enabled initial-document parse mode is tracked in
[turbo-dom #696 (v0.8.12)](https://github.com/miaskiewicz/turbo-dom/issues/696).
Its Surf integration and removal of this explicit boundary are deferred to
[Surf #655 (v0.9.0)](https://github.com/miaskiewicz/turbo-surf/issues/655).
The diagnostic does not rewrite the input or execute extra parsed noscript scripts
as a substitute for that native capability.

Rust callers use `probe_document_with_context(DocumentProbeContext { context,
requests })`. `context.program` must be empty; a nonempty value fails rather than
being ignored or executed twice. `requests` is an owned
`diagnostic_request::DiagnosticRequestSnapshot`: eligible base headers and
origin identity leases are copied at admission, while lease expiry and native
host authority are checked at each network hop.
Rust embedders must supply the already-isolated state that MCP constructs;
passing a shared `BrowserStorage` directly still shares that backing.

The native document path has fixed whole-diagnostic work limits:

| Work | Bound |
| --- | --- |
| Admitted classic/module sources | 32 |
| Decoded script source | 1 MiB aggregate |
| Charged script network work | 1 MiB aggregate |
| Raw observed reads | 4,096 |
| Property name | 512 UTF-16 code units |
| Owned diagnostic JSON output | 4 MiB |

Before the binding copies prepared script text, a separate conservative allowance
bounds preparation work to 4 MiB and 65,536 child visits. It is not extra decoded
source or network capacity. Abandoned partial responses can consume network work;
current body reservations are reported separately. Ordinary rendering does not
inherit these diagnostic-only limits. Fatal quota, cancellation, and deadline
failures return an error instead of a partial-success result.

Fetched HTML remains capped at 4 MiB. Cookie snapshots are limited to 8 MiB and
20,000 records. Web Storage copies are limited to 4,096 areas, 65,536 entries,
and 8 MiB. Oversized or unavailable snapshot state fails before diagnostic work.

The selected session supplies an explicit immutable render identity (#646).
Normal MCP render/evaluation paths also pass that context identity, including
retained Page creation. Static evaluation caches require the same identity owner,
options, HTML, and host network authority. Equal values from another session do
not authorize reuse of its guest bindings. The standalone Rust API retains its
legacy global fallback only when `PageSessionOptions.identity` is `None`.

`environmentReadContext.snapshot` describes the diagnostic admission snapshot;
its identity record names field sources, request-UA configuration, and any
navigator/request-UA conflict. `samePageOriginAndFingerprint` denotes this bound
snapshot, not exhaustive browser equality. `completeScriptExecutionVerified`
remains false, and the read inventory is observed rather than exhaustive. It is
not a record of live retained-page execution.

### Read and source evidence

The document report keeps observed reads separate from compiler accounting:

| Field | Meaning |
| --- | --- |
| `accesses`, `shim_needed` | Aggregated observed reads and undefined properties |
| `reads.records` | Raw native observations, optional source ID, line and column |
| `reads.sources` | Native callsite IDs and advisory resource/source-URL labels |
| `sources`, `budget` | Bounded source admission and trusted compile/evaluation ledger |
| `partial`, `unsupported`, `errors` | Explicit incomplete work and capability limits |

A native callsite is evidence of a read, not source authentication. Resource names
and `sourceURL` hints remain advisory; they do not prove which admitted source
compiled or finished. `ledgerSourceId` is populated only by an actual native
compiler-ID join, with `attribution:"trusted-compile-id"`. Unknown joins remain
unbound or unattributed. The budget's `identity_sha256` hashes its source identity,
not the script body; it is not a content-integrity certificate.

Graph readiness is not top-level-await evaluation completion. A Deno module can
have actual observed reads while its trusted evaluation ledger remains
uncertified; the report retains that distinction and marks the corresponding
limit. `completeScriptExecutionVerified` remains false. Clients must inspect
`partial`, `unsupported`, and `errors` rather than infer complete execution from
an HTTP success, a source name, or an observed property.

Crawl-strategy summaries cap each `accesses`/`shim_needed` list at 128 records and
1,024 bytes per record. The separately bounded native read/source metadata keeps
its joins and actual failure state. Native `base-uri` admission does not certify
complete base-uri violation reporting or full browser policy parity.

### Supplied classic programs

`probe_globals_with_context(ProbeContext)` keeps its existing synchronous classic
program behavior: HTML scripts stay inert, and it does not drive a module graph
or asynchronous document completion. A supplied program has no proven original
script-admission provenance, so CSP response/meta documents still return an
explicit unavailable diagnostic on that path. The MCP supplied-program analysis
path keeps this restriction. Normal native page rendering keeps its own policy.

The per-navigation deadline covers fetch, native work, and opted-in browser work.
Automatic rendering carries that same absolute deadline into initial document
hydration, including synchronous JavaScript. It checks the deadline again before
accepting a rendered result; hydration does not get a fresh default render budget.
Dropping the call stops owned scheduler work and sidecar processes. Unsupported
page APIs and unsuccessful recovery remain visible; no synthetic clearance is
returned.

## Tracked remaining features

The native document path above covers main-document module diagnostics (#642),
effective-base resolution (#643), and native policy admission (#644), within the
explicit observation and capability limits above. Scripting-enabled `noscript`
setup remains deferred to [#655](https://github.com/miaskiewicz/turbo-surf/issues/655).

The ordinary consistency policy above is a limited compatibility feature.
The broader denial-driven profile retry criterion in
[#649](https://github.com/miaskiewicz/turbo-surf/issues/649) is not implemented by
this policy. Full fingerprint parity and the broader concealment/unblocking
clauses in #591/#592 are not completion claims of this work. No new turbo-dom API
requirement is established by these compatibility additions.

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
including links created by JS. Host-verdict caching is not part of this API.

A retained Page keeps its native navigation policy. `detect_strategy`, auto crawl,
and auto batch use isolated lightweight work and merge only completed cookie changes
back into the current native jar. They preserve the retained UI and unrelated native
cookie writes. Direct retained Page navigation continues through its existing
navigation and beforeunload gates.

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
revocation remain active; external classic scripts use the admitted request state.

The diagnostic runs in a separate native isolate at that fetched URL. HTML scripts
stay inert; only the bounded collected classic program runs synchronously. It does
not import the retained UI's live DOM or drive modules, timers, or asynchronous
completion. Cookie, Web Storage, and response-side changes in this copy are
discarded. IndexedDB, Cache Storage, HTTP cache, client pools, and ephemeral storage
partitions start fresh. No diagnostic storage or cookie write commits back to the
selected session.

Bounds are 32 classic scripts and 1 MiB of collected source, including source URLs
and script boundaries; fetched HTML is capped at 4 MiB. Cookie snapshots are
limited to 8 MiB and 20,000 records. Web Storage copies are limited to 4,096 areas,
65,536 entries, and 8 MiB. Oversized or unavailable state returns an explicit
optional-diagnostic error.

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

Executable modules, a document with a base element, or CSP response/meta policy
return an explicit unavailable diagnostic. Module graphs (#642), effective base
URLs (#643), and CSP diagnostic admission (#644) remain separate work. Normal
native page rendering keeps its existing module, base-URL, and CSP behavior.

The per-navigation deadline covers fetch, native work, and opted-in browser work.
Dropping the call stops owned scheduler work and sidecar processes. Unsupported
page APIs and unsuccessful recovery remain visible; no synthetic clearance is
returned.

## Tracked remaining features

Diagnostic follow-ups cover [module graphs](https://github.com/miaskiewicz/turbo-surf/issues/642),
[effective base URLs](https://github.com/miaskiewicz/turbo-surf/issues/643), and
[CSP admission](https://github.com/miaskiewicz/turbo-surf/issues/644).
These concern the optional read diagnostic, not the normal native page engine.

Automatic evidence-led profile selection/application is
[#649](https://github.com/miaskiewicz/turbo-surf/issues/649).
This release preserves the selected session profile and reports it honestly.
No new turbo-dom API requirement is established by these follow-ups.

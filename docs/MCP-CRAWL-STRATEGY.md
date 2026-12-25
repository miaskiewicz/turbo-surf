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

The optional environment-read diagnostic caps classic source at 32 scripts and
1 MiB including boundaries and source URLs. It preserves the session's HTTP
identity and resource authority. The diagnostic uses a separate classic-script
isolate; its observed reads are not exhaustive proof of page execution, origin,
fingerprint parity, or script completion. `environmentReadContext` says this
explicitly. Executable modules and documents with a base element return a clear
optional-probe diagnostic rather than probing guessed resources. Actual native
rendering retains its normal module, base-URL, and CSP behavior.

The per-navigation deadline covers fetch, native work, and opted-in browser work.
Dropping the call stops owned scheduler work and sidecar processes. Unsupported
page APIs and unsuccessful recovery remain visible; no synthetic clearance is
returned.

## Tracked remaining features

Diagnostic follow-ups cover [module graphs](https://github.com/miaskiewicz/turbo-surf/issues/642),
[effective base URLs](https://github.com/miaskiewicz/turbo-surf/issues/643),
[CSP admission](https://github.com/miaskiewicz/turbo-surf/issues/644),
[page origin and storage](https://github.com/miaskiewicz/turbo-surf/issues/645), and
[selected-session diagnostic identity](https://github.com/miaskiewicz/turbo-surf/issues/646).
These concern the optional read diagnostic, not the normal native page engine.

Automatic evidence-led profile selection/application is
[#649](https://github.com/miaskiewicz/turbo-surf/issues/649).
This release preserves the selected session profile and reports it honestly.
No new turbo-dom API requirement is established by these follow-ups.

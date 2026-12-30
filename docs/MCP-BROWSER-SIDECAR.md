# Managed browser sidecar

The default engine remains native and browserless. The managed sidecar is an
explicit optional host integration. It requires Node 20 or newer and downloads
Chrome for Testing plus the existing checksum-pinned Patchright 1.59.4 runtime.
It does not install or change system Chrome.

## Provision as an MCP task

Negotiate MCP `2025-11-25`. `provision_browser_sidecar` requires task augmentation;
ordinary older MCP calls receive a clear unsupported-task error.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"provision_browser_sidecar","arguments":{"channel":"stable","headless":true,"forceRefresh":false,"timeoutMs":600000},"task":{"ttl":900000}}}
```

Use the returned `task.taskId` with `tasks/get`, `tasks/list`, `tasks/result`, or
`tasks/cancel`. Polling status messages reflect actual setup phases. Result waits
for a terminal outcome; get/list/cancel remain available while it waits. Each
connection owns its task IDs, including tasks in its named sessions. Closing a
session aborts its tasks. Limits are four active tasks and 32 retained entries per
session, a maximum 15-minute run, and a maximum one-hour retention request. The
reported TTL is authoritative.

Stable is the default channel; beta, dev, and canary are explicit alternatives.
Supported host mappings are Linux x64/arm64, macOS x64/arm64, and Windows x64.
The manifest and exact archive URL are restricted to the official CfT endpoints.
Redirected, oversized, invalid, or unsafe archives fail before readiness.

The install records the exact version and archive SHA-256 and audits the cache's
files and internal links. CfT's manifest does not supply an authenticated SHA-256:
the recorded digest proves local cache integrity, while provenance is HTTPS to the
fixed official manifest and bucket. It is not described as an upstream signature.
Install and refresh are locked, staged, and atomic. Cancelled blocking workers
retain their lock until they stop.

Readiness checks the executable version, the pinned Node dependency, and an actual
sandboxed browser context/page startup. Health performs no page navigation. A
sandbox failure is an error; no disabling retry is made. Only then can a task
atomically register the sidecar and complete. Cancellation or expiry cannot race
that registration.

The result includes version, executable path, safely quoted legacy `command`,
`commandArgv`, cache/provenance evidence, raw package version, and actual startup
diagnostics. Npm's `v1.59.4` spelling and `1.59.4` are the same accepted pinned
version; other versions fail. Browser engine version and native profile version
are reported separately. A successful startup is not real-vendor clearance
certification.

The `hardening` block carries the honest driver report plus two new fields:

- `certifiedProfileParity` is `true` when the sidecar's own health-time
  `identity.majorMatch` holds — that is, the launched Chrome's major matches
  the native wire profile Surf targets. The provision result also carries a
  `parityEvidence` block pointing at the sidecar's identity reply.
- `manualInjections` lists the exact anti-automation overrides the sidecar
  runs as the first script on every page, on top of Patchright's own masking:
  `navigator.webdriver=undefined`, removal of `cdc_*` driver globals and a
  `window.chrome.runtime` placeholder.

A second read-only MCP tool, `inspect_browser_sidecar`, reports the current
provisioned state (version, path, archive hash, provenance, headless, the
hardening fields above) without starting a download, a task or a browser —
useful before deciding whether to pay for another provision.

`TURBO_SURF_BROWSER_CACHE` selects a persistent managed cache. Otherwise use
`XDG_CACHE_HOME`/the user's cache directory, or Windows `LOCALAPPDATA`.
Downloads and locked runtime installs are opt-in. Host-restricted networking and
offline mode reject opaque browser operations before process launch. Tightening
session domain authority aborts pending provisioning work.

## Mint and verify cookies

```json
{"name":"mint_cookie","arguments":{"url":"https://example.com/protected","waitMs":500,"timeoutMs":30000}}
```

The sidecar uses a fresh private browser profile for each call. It navigates the
real page, collects actual browser cookie records, and returns real HTTP/browser
evidence. The caller's jar is not shared across named sessions. Proxy configuration
uses `TURBO_SURF_PROXY` for mint and native HTTP replay. HTTP/HTTPS proxies
support bounded percent-decoded Basic credentials. SOCKS4 uses local IPv4 target
DNS; SOCKS5 and its SOCKS5h alias use proxy target DNS. Shared SOCKS routing
rejects credentials, including empty userinfo markers, and SOCKS4a. See the
[proxy route contract](NETWORK-PROXY.md). Native configuration is
fixed at first transport use; restart to change it. An explicit proxy overrides
system bypass and the browser's implicit loopback bypass. Bad settings fail
before network or browser launch; no direct fallback occurs.

Cancellation stops the operation and starts owned process retirement. On Unix,
cleanup first sends TERM so the Node driver can close its detached Chrome child;
it waits for both the command and its process group before removing the profile.
A separate cleanup budget allows three seconds of graceful retirement and two
seconds after forced termination. This does not change the operation deadline.
If forced shutdown cannot certify detached browser retirement, cleanup reports an
error and retains the owned profile for diagnosis instead of claiming success.

Configured external commands are trusted host code. On Unix, native supervision
owns the command's process group; a custom adapter must keep its subprocesses in
that group or close its detached children when terminated. This is not a process
namespace or container boundary. The supplied managed driver handles termination
and closes its detached Chrome before it exits. Windows uses a whole-process job.
A completed native drain certifies its owned supervision work; it cannot certify
an arbitrary custom command that violates that child-ownership contract.

A cancellation reply is not a cleanup acknowledgement. At stdio EOF, the server
finishes the active accepted request and drains its accepted request queue. It
then drops the session, aborts remaining owned work, and drains sidecar cleanup
before the runtime exits. That final drain has an eight-second bound and reports
failure explicitly; the bound starts after accepted requests finish, not at EOF.
Active requests retain their own execution deadlines. To cancel a busy request,
send `notifications/cancelled` before closing stdin. Embedders that stop their
own runtime must first stop new sidecar work and await
`turbo_surf_core::browser_sidecar::drain_cleanup()`.

A mint preserves domain, host-only, path, Secure, HttpOnly, SameSite, and real
expiry, including session cookies and server deletions. It rejects invalid,
partitioned, foreign-host, or ambiguous records. Cookie presence alone is not
success: native HTTP must replay the admitted records and return usable content
on the requested origin before the session jar/page/header state commits. Failed
or timed-out attempts leave those active states intact. Actual expiry is honored
by subsequent native navigation, script/fetch/XHR/image requests, and favicons.

Only User-Agent, Accept, and Accept-Language transfer as browser request headers.
Names follow HTTP case rules; conflicting aliases fail. Custom/auth headers fail
before launch rather than being silently dropped. Header leases are origin-scoped
and expire with live cookies; explicit identity setters release older leases.
There are at most 128 active header origins per session. Cross-origin final mint
navigation and native replay are rejected. Use the final canonical site URL.

Native replay and default browser startup do not attest clearance of every
Cloudflare/Akamai/AWS/reCAPTCHA/DataDome/PerimeterX deployment. Manual/visual and
unsupported flows return their actual failed or unavailable evidence. Automatic
strategy attempts the provisioned sidecar only with explicit caller opt-in; it
never silently calls a paid provider.

The existing `TURBO_SURF_BROWSER_CMD` contract remains available through the
returned legacy adapter command. The adapter preserves full managed cookie records
for the new scoped solver API and rejects ambiguous cookie-name flattening.
Unscoped older provider maps keep an explicit conservative TTL; their missing
cookie flags are not invented as browser evidence.

## Asset and restart checks

The standalone Rust crate embeds five files under
`rust/crates/turbo-surf-mcp/src/sidecar_assets`: managed.mjs, profile-observations.mjs,
legacy.mjs, package.json, and package-lock.json. They must be byte-identical to their canonical
files under `scripts/browser-sidecar`. They are crate-local so `cargo package`
does not require an external checkout. The runtime installs them in a managed
content-addressed directory with `npm ci --ignore-scripts --no-audit --no-fund`.
No Node/browser process is part of default native navigation.

The opt-in localhost acceptance harness is
`harness/mcp/crawl-sidecar-0811.py`. It proves real browser startup, server-issued
HttpOnly cookies, native replay, path/expiry/session isolation, remint, and actual
auto crawl/batch behavior. Its controlled challenge is not a third-party vendor
acceptance claim. Validation receipts and recovery paths accompany the release
handoff; no tag or registry publication follows these checks.

## Versioned profile handoff

The managed request accepts an optional `profile` object with `version:1` (#647).
The native builder derives it from the selected registry release, explicit session
identity, eligible HTTP identity headers, context locale, and actual session
viewport. The envelope is bounded to 16 KiB and includes provenance and unsupported
fields. Invalid versions, fields, dimensions, or conflicting explicit identity
headers fail before browser work.

The managed driver passes supported User-Agent, Accept-Language, platform,
UA metadata, viewport, device scale, and optional locale through its browser
configuration. Requested hardware, screen, vendor, language-list, and other
unsupported presentation values are carried as requests and reported; they are
not silently described as applied. This contract does not certify full UA-CH or
browser/native equality.

### Measured profile coherence

`identity.profileApplication` keeps `requested`, `applied`, and `observed` facts
separate. Its outer `status` remains `commands_accepted_unverified` and `certified`
remains false. The added `observed.userAgentData` records actual low-entropy
`brands`, `mobile`, and `platform`, plus the fixed high-entropy fields
`architecture`, `bitness`, `model`, `platformVersion`, `uaFullVersion`,
`fullVersionList`, and `wow64` (#648). Missing, invalid, and rejected values stay
explicit; they are not filled from the requested profile. Both basic and UAData
observations read the actual page main world, with
`observed.observationRealm:"page-main"`. They include page-installed getters rather
than an isolated-world substitute. The observation status
is `observed`, `unavailable`, `invalid`, or `error`, with separate `low`, `high`,
`unavailable`, and `invalid` values. Brand lists allow at most eight entries;
UAData strings allow at most 256 UTF-16 code units rather than truncation.

`observed.clientHints` contains at most eight actual request records: the final
main navigation, then naturally occurring same-origin nonnavigation resources.
Each record has `url`, `phase` (`navigation` or `same-origin-resource`), and the
fixed UA-CH `headers` subset. Collection adds no request to make hints appear.
Header values are limited to 1,024 UTF-8 bytes; extra resource records set
`truncated:true`. Missing hints remain unavailable. This ledger contains no Cookie
or Authorization headers. It is diagnostic evidence only: Sec-CH values are not
added to the native replay/identity-lease allowlist.

Native admission recomputes `identity.profileApplication.coherence` from the
observations. Its version is 1, with these separate outcomes:

| Field | Values |
| --- | --- |
| `fields[].status` | `match`, `mismatch`, `unavailable`, `invalid` |
| `status` | `matched`, `mismatched`, `incomplete`, `invalid` |
| `supportedContractMatch` | True only when the bounded supported comparison matches |
| `certified` and `identity.profileMatch` | Always false |

Every field includes provenance. Basic navigator/platform, device scale, optional
viewport and locale fields, plus the actual request Accept-Language, are compared
again from observations. Empty sidecar warning arrays cannot hide a mismatch or
a known unsupported requested override. A brand comparison preserves every brand/version
pair and duplicate count, ignoring order only. Actual request records remain
distinct; a summary does not invent a request containing all observed hints.
Truncation, absent observations, unsupported fields, and malformed measured values
cannot become a complete match. Malformed envelopes, foreign-origin wire records,
or an oversized application fail admission. Older profile reports without the
new observations produce an incomplete comparison.

The `majors` record keeps the physical browser, native registry, requested UA,
navigator UA, and wire UA separate. Physical Chrome 159 versus native 158 remains
a mismatch even if reported UA values agree. Example selected identity fields
illustrate that schema; this is not a validation receipt:

```json
{"profileMatch":false,"profileApplication":{"certified":false,"coherence":{"version":1,"certified":false,"status":"mismatched","supportedContractMatch":false,"majors":{"physicalBrowser":159,"native":158}}}}
```

This is a bounded compatibility comparison, not full fingerprint certification.
The 32 KiB application cap applies before and after the native comparison; managed
output remains capped at 1 MiB. UAData and request-header observation share the
existing whole-operation deadline and cancellation owner, followed by the same
owned context/profile cleanup. There is no fresh timeout after navigation.

Only profile-aware navigation performs this comparison. Health checks and
navigation without a profile remain unmeasured for this contract; their startup
diagnostics do not stand in for page-main profile evidence. A reported browser
major or a successful launch alone cannot establish profile coherence.

The profile-aware factory runs only when the selected command exactly matches
the known managed registration. A custom BYO command keeps its chosen command
and existing legacy contract. Registration alone grants no launch permission;
quiet automatic mode keeps browser execution disabled.

## Tracked remaining features

The bounded observation/comparison above addresses the measured compatibility
part of [#648](https://github.com/miaskiewicz/turbo-surf/issues/648). It does not
certify every fingerprint surface or repair a different physical browser version.
Ordinary native-baseline consistency work is described in
[crawl strategy](MCP-CRAWL-STRATEGY.md#ordinary-profile-consistency).
The broader denial-driven criterion in
[#649](https://github.com/miaskiewicz/turbo-surf/issues/649) remains outside that
limited feature. These additions do not claim the broader concealment/unblocking
clauses from #591 or #592 are complete.

Shared HTTP/HTTPS and SOCKS4/5 routes use the configured endpoint, including
native CSP reports and WebSocket connections (#651–#653). The
[proxy route contract](NETWORK-PROXY.md) describes HTTP report forwarding,
WebSocket CONNECT requirements, separate proxy/target TLS verification, and
bounded owner cancellation. Invalid routes and proxy failures do not fall back
to direct origin connections.
[Custom fetch clients](CUSTOM-FETCH-CLIENTS.md) use the supported ClientHints
builder factory while retaining trust, timeout, pooling and network authority.
Opaque external reqwest clients still fail closed when proxy enforcement cannot
be verified; this supported route does not retrofit such a client.

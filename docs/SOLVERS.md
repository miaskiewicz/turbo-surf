# Challenge solvers and browser sidecars

Normal turbo-surf navigation is browserless: Rust networking and a V8 isolate run
without Chrome. Challenge solving is optional. A configured external provider or
browser command can introduce a separate service or Chrome process; it does not
replace the native engine. Browser-backed search is a separate configuration.

The optional [managed browser sidecar](MCP-BROWSER-SIDECAR.md) adds task-based
provisioning and verified native cookie replay. It registers inside the selected
session. It does not change process environment variables or select a legacy
solver automatically. [Automatic crawl strategy](MCP-CRAWL-STRATEGY.md) uses its
own explicit browser opt-in and recovery ladder.

## Selection and configuration

MCP constructs its solver when `Session::new` runs. The core loader reads the
first existing `.env` among `.env`, `../.env`, `../../.env`, and `../../../.env`,
relative to the process working directory. Existing process variables win. The
parser accepts `KEY=value`, trims whitespace and surrounding double quotes, and
skips blank/comment lines; it does not implement shell expansion, `export`, or
full dotenv quoting. `.env.local` is not searched. Restart the session after
changing configuration.

`TURBO_SURF_SOLVER` is case-insensitive. These are the implemented selections:

| Value | Status | Requirements and current boundary |
| --- | --- | --- |
| `hyper` | Production (keyed) | `HYPER_API_KEY`; the adapter implements Hyper's Akamai sensor-generation and submission flow. Other detected vendors return unsupported. |
| `scrapfly` | Production (keyed) | `SCRAPFLY_API_KEY`; requests ASP with JS rendering and imports returned cookies. Provider acceptance is external to turbo-surf. |
| `browser` | Production (opt-in) | Nonblank `TURBO_SURF_BROWSER_CMD`; invokes the challenge sidecar described below. The managed Chrome provisioned via `provision_browser_sidecar` is the reliable production path. |
| `akamai` | **Experimental, unvalidated** | No provider key. Native `sensor_data` scaffold; `generate_sensor` is not completed and the module is not validated against live Akamai edges. Do not use for a production crawl without a live validation set. |
| `cloudflare` | **Experimental, unvalidated** | No provider key. Parses recognized challenge parameters, optionally computes extracted inline challenge JS in V8, and submits for `cf_clearance`. Structural answer fallback remains when computation is unavailable. This is not universal managed-challenge or interactive Turnstile support; not validated against live Cloudflare edges. |
| `awswaf` or `aws` | **Experimental, unvalidated** | No provider key. Extracts inline challenge JS for a V8 token; otherwise returns a structural placeholder token. CAPTCHA-tier pages return unsupported. Live edge acceptance is not established by local fixtures. |
| `recaptcha` | **Experimental, unvalidated** | No provider key. MCP injects the V8 token-flow engine. Visual image-grid challenges return an error; producing a token does not establish server acceptance or a sufficient score. |
| Empty, unset, or any other value | Production default | Selects the first usable provider key: Hyper, then Scrapfly; otherwise no solver. An unknown value does not disable solving when keys exist. |

> **In-house solver status.** The four in-house selections above (`akamai`,
> `cloudflare`, `awswaf`, `recaptcha`) are opt-in experimental paths. Their
> scaffolds parse vendor-specific payloads and route PoW/token work through the
> V8 isolate, but none has been validated against production edges. Callers
> must opt in by setting `TURBO_SURF_SOLVER` explicitly; automatic crawl
> strategy (`set_mode auto`) never selects them on its own, and will prefer the
> browser sidecar and third-party keyed solvers.

Only `HYPER_API_KEY` and `SCRAPFLY_API_KEY` are provider-key inputs. Empty keys,
keys beginning `your_`, and keys containing `_here` count as unset. An explicit
`hyper`/`scrapfly` selection with a missing key gives no solver; it does not try
the other provider. The plain core `solver_from_env()` does not inject V8 engines;
MCP uses `solver_from_env_pow()` with both engines.

For each in-house selection (`akamai`, `cloudflare`, `awswaf`/`aws`, `recaptcha`),
a nonblank `TURBO_SURF_BROWSER_CMD` wraps it in browser fallback. The browser runs
only when the primary solver returns an error. A returned token later rejected
by the target does not itself trigger that fallback. Merely setting the browser
command with no in-house or explicit `browser` selection does not select it.

Launch from the repository root, for example:

```bash
TURBO_SURF_SOLVER=cloudflare node cli.js
```

For provider use, supply the corresponding real key through the environment or a
local `.env`; never put it in a committed example. See the [challenge-sidecar
setup](../harness/browser-solver/README.md) for explicit browser selection and
optional native-first fallback.

## Status and navigation behavior

MCP `stealth_status` returns `solver: null`, the selected solver's name, or
`"fallback"` for a wrapped in-house solver. This describes configuration, not
provider health or a successful solve. `solve_recaptcha` is a separate MCP tool
that invokes the V8 reCAPTCHA flow independently of the environment selection.

On a detected ordinary navigation wall, MCP tries the configured solver once.
A solve error leaves the original challenge page in place. The scoped solver API
preserves full cookie records from the managed legacy adapter: domain, host-only,
path, Secure, HttpOnly, SameSite, and real expiry. Other providers retain their
existing name/value contract. Those unscoped cookies use host-only `Path=/`
compatibility defaults and an expiry bounded by the returned token TTL; these
local defaults are not recovered server metadata. Returned legacy solver headers
still apply to that session. MCP then refetches once. A token or a refetch alone
does not certify clearance; the returned page can still be a challenge.

The browser command runs through the shared owned-process runner: a 30-second
execution limit, 1 MiB stdout and 64 KiB stderr caps, process-tree cancellation,
reaping, and private-profile cleanup. Failure diagnostics do not echo child
stderr or credential-bearing response JSON. `managed-legacy-v1` preserves full
cookie records; older map envelopes remain explicitly unscoped. Identity headers
alone do not count as a new credential. Fallback keeps scoped metadata from the
provider that succeeds.

`TURBO_SURF_PROXY` configures shared HTTP/HTTPS and SOCKS4/5 proxy routing for
native HTTP and the managed browser. SOCKS4 uses local IPv4 target DNS; SOCKS5
(and SOCKS5h) uses proxy target DNS. Shared SOCKS credentials and SOCKS4a reject.
See the [proxy route contract](NETWORK-PROXY.md). The native setting is fixed at first transport use;
restart after changing it. Explicit routing overrides system/no-proxy bypass,
including the browser's implicit loopback bypass. Malformed or unsupported proxy
settings fail before network contact or mint; there is no direct fallback.
Proxy authentication stays on the proxy hop. Private trust anchors and session
host admission remain active. Scrapfly still interprets this value only as a
residential-pool hint, rather than using the supplied URL. Other token binding
checks can still reject a token. Native report and WebSocket transport rules are
in the [proxy route contract](NETWORK-PROXY.md).

Automatic mode uses the same session authority and cookie state, but temporarily
suppresses the configured solver while it evaluates native fetch/render and the
opted-in managed mint. It reports an external-solver or manual recommendation
when those attempts fail; it never silently spends a provider key. The standalone
`mint_cookie` action imports scoped cookies and commits its jar/page/origin-scoped
identity-header lease only after native HTTP returns usable content. See the
managed-sidecar guide for its atomic failure and expiry rules.

## Two distinct browser commands

| Variable | Purpose | Command parsing |
| --- | --- | --- |
| `TURBO_SURF_BROWSER_CMD` | Challenge token sidecar: URL/vendor/UA/proxy in; legacy cookie/header maps or managed scoped records out. | Trusted host command through `sh -c` on Unix or `cmd.exe /d /s /c` on Windows; shell quoting applies. |
| `TURBO_SURF_BROWSER_FETCH_CMD` | Search fetch or ENID cookie mint: URL or mint request in; HTML or cookie array out. | Split on whitespace into executable and arguments; shell quoting/expansion is not interpreted. Use a wrapper executable when paths contain spaces. |

Both are opt-in external processes, not a Chrome dependency of the normal
engine. Their JSON envelopes are incompatible. See [search-sidecar setup and
limitations](../scripts/browser-sidecar/README.md).

## Evidence boundary

Local Rust fixtures exercise detection, solver adapters, fallback, and replay;
they do not prove current live Cloudflare, AWS WAF, Akamai, CAPTCHA, Google, or
provider acceptance. The reference browser solver collects cookies after a
navigation and short wait; it neither confirms clearance nor solves an image
grid. Browser automation, a provider key, or a successful status field alone
cannot establish target acceptance.

The recorded managed-sidecar acceptance uses actual Chrome for Testing
159.0.8154.112 while the published native profile remains Chrome 158. Passing a
requested native User-Agent changes that request identity, not the installed
browser engine version. The result reports the mismatch and keeps `profileMatch`
false. Pinned Patchright 1.59.4 and observed browser diagnostics are not proof that
native and managed versions, permissions, plugins, WebGL, or all runtime surfaces
share one fingerprint profile. Shared-profile reconciliation remains separate
from the tested provisioning, cookie transfer, replay and task lifecycle.

Implementation: [selection and sidecar contract](../rust/crates/turbo-surf-core/src/challenge.rs),
[MCP session integration](../rust/crates/turbo-surf-mcp/src/lib.rs),
[Cloudflare](../rust/crates/turbo-surf-core/src/cloudflare.rs),
[AWS WAF](../rust/crates/turbo-surf-core/src/aws_waf.rs), and
[reCAPTCHA](../rust/crates/turbo-surf-core/src/recaptcha.rs).

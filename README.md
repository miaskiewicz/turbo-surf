# turbo-surf

**Give your AI agent the web.** turbo-surf is a browserless web crawler and
browser automation engine, with an MCP server for agents. It fetches pages,
runs their JavaScript when needed, and lets you extract content or interact
with the live page.

It is built in Rust on [turbo-dom](https://github.com/miaskiewicz/turbo-dom).
The default engine uses a native DOM and a V8 isolate, without launching Chrome.
Optional challenge solvers and browser sidecars can be configured separately.

Retained pages expose [geometry and computed styles](docs/MCP-INSPECT.md),
[attribute and indexed locators](docs/MCP-LOCATORS.md), and
[control hints](docs/SNAPSHOT-HINTS.md) for ambiguous snapshot controls.
They also support [bounded snapshot shaping](docs/SNAPSHOT-SHAPING.md),
[annotated screenshots](docs/ANNOTATED-SCREENSHOTS.md), and a documented
[accessibility audit profile](docs/ACCESSIBILITY-AUDIT.md).
Use [trusted double-click input](docs/MCP-MOUSE.md) and inspect bounded
[navigation/resource timing](docs/MCP-PERFORMANCE.md).
Read [network details](docs/MCP-NETWORK.md) and [page events](docs/MCP-EVENTS.md),
or compare pages with [visual and URL diffs](docs/MCP-DIFF.md).

Status: **v0.8.11 release candidate**. See the [changelog](./CHANGELOG.md) for
release notes.

Retained [storage tools](docs/MCP-STORAGE.md) and opt-in [content boundaries](docs/MCP-OUTPUT-POLICY.md) expose bounded storage and output controls.
[Session network policy](docs/MCP-NETWORK-POLICY.md) adds immutable host allowlists and a separate, default-off `blockTrackers` flag.

Crawl policy and forced-colors: [crawl controls](docs/MCP-CRAWL-POLICY.md),
[effective media](docs/FORCED-COLORS-0811.md).

## What can I do with it?

- **Research and collect:** fetch pages, crawl a site, gather links, extract
  structured fields, and return clean Markdown or text to an agent.
- **Interact with pages:** navigate, inspect accessibility trees, click, fill
  forms, work with retained pages and frames, and run JavaScript in the live page.
- **Capture and move data:** take synthetic screenshots, compare snapshots,
  upload files, and capture downloads as bounded artifacts.
- **Use it in your stack:** connect an MCP client, run Playwright-style tests,
  call the Python bindings, or embed the Rust crates.

## Why turbo-surf?

A single native engine handles crawling and page interaction. Simple pages can
be parsed without running a browser; pages that need scripts can run them in an
isolated V8 runtime against the native DOM. Screenshots are rendered on demand
by the native layout and paint engine. This gives agents a useful page interface
without requiring a browser process for the default path.

The screenshot tools render page content with native layout and paint; they do not
capture a Chrome compositor. The Playwright facade supports a defined subset of
Playwright, with behavior and gaps listed in the
[compatibility guide](./rust/playwright-shim/LIMITATIONS.md). Challenge solvers
are optional: some run natively or use a provider, while a separately configured
sidecar can use a browser. See the [solver guide](./docs/SOLVERS.md).
Benchmarks await a fresh run; see [benchmarks](#benchmarks--pending-re-run).

## Quick start

For the MCP server, install Node.js 20 or newer. On supported platforms, the npm
launcher downloads a matching native binary; no Rust toolchain or browser is
needed.

```sh
npx --yes --package turbo-surf turbo-surf-mcp
```

This starts a stdio server, so connect it through an MCP client rather than
expecting a web page. Alternatively, install it with `npm install -g turbo-surf`
and run `turbo-surf-mcp`.

### Codex

Register the server for Codex CLI or the Codex IDE integration:

```sh
codex mcp add turbo-surf -- npx --yes --package turbo-surf turbo-surf-mcp
codex mcp list
```

Start Codex and ask, for example: “Use turbo-surf to visit example.com and
summarize the page.”

### Claude Code

```sh
claude mcp add turbo-surf -- npx --yes --package turbo-surf turbo-surf-mcp
claude mcp list
```

Start Claude Code and ask it to use turbo-surf. See the
[Claude Code setup](#set-it-up-in-claude-code-step-by-step) below for project
configuration and troubleshooting.

### Claude Desktop and other local MCP clients

Add this server to the client's MCP configuration, then restart the client:

```json
{
  "mcpServers": {
    "turbo-surf": {
      "command": "npx",
      "args": ["--yes", "--package", "turbo-surf", "turbo-surf-mcp"]
    }
  }
}
```

### ChatGPT

ChatGPT custom MCP connections use a server URL or a Secure MCP Tunnel. The
package above is a **local stdio server**, so it cannot be entered as a remote
URL directly. To use it in ChatGPT, connect it through an MCP-compatible bridge
or tunnel supported by your setup, then add that connection in ChatGPT. See
[OpenAI's custom MCP guide](https://developers.openai.com/api/docs/guides/custom-mcp-server)
and [connection requirements](https://help.openai.com/en/articles/12584461-connecting-custom-mcp-servers-in-chatgpt)
for current availability and steps.

## Use it in code

- **Python:** `pip install turbo-surf`, then pass HTML to its text, Markdown,
  extraction, and rendering functions. See [Python](#python).
- **JavaScript tests:** run Playwright-style tests with the native facade. See
  [Playwright drop-in](#playwright-drop-in-run-your-e2e-specs-with-no-browser).
- **Rust:** use the published engine crates in your application. See
  [the Rust guide](./rust/README.md).

The npm launcher, Python wheels, and Rust crates serve different use cases:

### What ships where

turbo-surf publishes to **three registries** (see [PUBLISHING.md](./PUBLISHING.md)):
a **`v*`** git tag ships the npm launcher + the Rust crates; a separate **`pyv*`**
tag ships the PyPI wheels.

| Artifact | Registry | What it is | For |
|---|---|---|---|
| [`turbo-surf`](https://www.npmjs.com/package/turbo-surf) | **npm** | Launcher, Playwright facade and matching optional platform packages carrying the MCP executable and NAPI addon (darwin arm64, linux x64/arm64-gnu, win x64; Intel macOS builds from source). | MCP/CLI runs the executable; the Playwright facade loads the addon in-process. Prebuilt installs need no Rust toolchain or browser. |
| [`turbo-surf`](https://pypi.org/project/turbo-surf/) | **PyPI** | A PyO3 binding, shipped as prebuilt abi3 wheels (CPython 3.8+) for Linux (x86_64/aarch64), macOS (arm64), Windows (x64). | Calling the engine **from Python** — `markdown`/`text`/`links`/`extract`/`render`/…. No Rust toolchain, no Chromium. |
| `turbo-surf-core`, `-view`, `-page`, `-render`, `-mcp` | **crates.io** | The Rust crates, in dependency order (the screenshot tier is turbo-dom's `turbo-dom-raster`). | **Embedding** the engine in a Rust program. |

The `turbo-surf-napi` and `turbo-surf-transform` Rust crates are not published
to crates.io. The native addon is distributed in the npm platform packages, and
the npm package includes the Playwright facade and `turbo-surf-test` command.
See [the artifact matrix](./docs/BUILD-FEATURES.md) and
[the addon loader](./rust/crates/turbo-surf-napi/README.md) for exact paths and
source-build overrides.

## MCP server (agents)

Compact `snapshot` views, scoped action refs, semantic baselines, and synthetic PNG
comparisons are described in [Bounded snapshots](docs/SNAPSHOTS.md).

```sh
npx --yes --package turbo-surf turbo-surf-mcp   # stdio MCP server, e.g.:
# navigation:  goto, go_back, go_forward, reload, set_user_agent
# content:     interactive_elements, accessibility_tree, aria_snapshot, markdown,
#              text, html, links, requests, snapshot, query, get_by,
#              hydration_state, extract, set_content (retained)
# screenshot:  screenshot (PNG/SVG of the page or a dom_history snapshot),
#              set_viewport, capture_assets (retained); screenshot accepts deviceScale
# interaction: click, fill, submit, click_selector, fill_selector, select_option,
#              check, uncheck, fill_many, find_text, extract_links,
#              set_bypass_consent, set_consent_socs
# accessors:   get_attribute, text_content, inner_html, input_value, count,
#              is_visible, is_checked, is_enabled, is_editable, is_focused,
#              is_empty, aria_role, accessible_name, accessible_description
# bulk:        crawl, batch
# search:      web_search, web_search_set_engine, web_search_setup_browser,
#              web_search_strategies, web_search_load_strategy, web_search_reset_strategy
# fetch:       fetch_markdown, fetch_markdown_batch, fetch_json, fetch_raw
# render/JS:   render, set_mode, eval_js, inject_js, latest_dom, dom_history,
#              evaluate, detect, detect_js, run_playwright, probe, human_interact
# targets:     list_targets, close_target, create_page, select_target, close_session
# events:      events_read, events_clear             # #524 cursor-keyed diagnostics
# targets:     auxiliary_state, auxiliary_wait, wait_for_popup, adopt_target
#              target_history, configure_targets, opening_state, close_opening_target, close_actor
# frames:      frame_select, frame_main
# dialogs:     dialog_configure, dialog_pending, dialog_respond, dialog_cancel (retained)
# input:       mouse, mouse_actions, drag, keyboard, gestures, input_profile  # trusted native device (retained)
# perception:  scan_affordances, element_handlers, set_of_mark_screenshot, list_scripts,
#              frame_map, network_inventory, storage_inspect
# live waits:  wait_for_selector, wait_for_text, wait_for_url, wait_for_element_stable, wait_for_load_state
#              wait_for_function (retained)
# initial load: initial_hydration_status, continue_initial_hydration (retained actor root)
# workflow:    workflow, form_plan, form_commit, collect, extract_contract, ad_refresh_watch
# artifacts:   artifact_create, artifact_list, artifact_read, artifact_delete
# files:       set_input_files, download_arm, download_read, download_wait, download_delete
# stealth:     stealth_status, set_fingerprint, set_emulation, set_proxy, probe_mint
# strategy:    set_mode, detect_strategy, strategy_verdict
# sidecar:     provision_browser_sidecar, inspect_browser_sidecar, mint_cookie
# session:     get_cookies, set_cookie, set_extra_headers, robots_check,
#              session_create, session_list, session_checkpoint, session_restore,
#              checkpoint_delete, checkpoint_clean
```

The retained additions in #609/#611/#613 have targeted native
acceptance and coverage. See [dialog controls](docs/DIALOGS.md),
[capture/content limits](docs/MCP-CAPTURE.md), and
[predicate waits and initial-load continuation](docs/RETAINED-WAITS.md).

### Retained targets, event diagnostics, and artifacts

Popup discovery, lifecycle controls and history use the existing native owner:
see [target tools](docs/MCP-TARGETS.md). Stateful frame selection and caller Page
labels are described in [frames and labels](docs/MCP-FRAMES-LABELS.md).

- `list_targets` returns retained pages and their live frame IDs. Use
  `select_target` to switch pages, and `close_target` to close one. Frame IDs
  identify native documents and retire when those documents are replaced.
- `events_read(after?)` returns cursor-keyed session diagnostics; `events_clear`
  clears retained events. See the tool schemas for supported event types.
- `artifact_create(bytesBase64, name?, mime?)` registers bounded bytes under
  an opaque id and returns `{id, name, mime, size, createdAtSecs}`. Suggested
  names are sanitized to a bare basename (a value like `../../etc/passwd`
  can never choose a host write path). Per-artifact 32 MiB; aggregate
  session 128 MiB and 256 retained artifacts; empty files are supported.
  `artifact_list`, `artifact_read` (exact base64 bytes), and `artifact_delete`
  complete the lifecycle. IDs are isolated by a random session namespace.
- `set_input_files` targets a retained Page/frame's real input. Pass `selector`
  and `files: [{name, bytesBase64, mime?}]` or `files: [{artifactId}]`;
  `files: []` clears selection. MIME is inferred when an inline file omits it.
  Native validation rejects non-file, disabled, and invalid multiple selection;
  trusted input/change events run the application's handlers. At most 64 files,
  32 MiB each and 128 MiB combined, are admitted per operation.
- `download_arm` must precede the action that creates a blob, HTTP attachment, or same-origin download link.
  Pass its `downloadId` to `download_read` (poll) or `download_wait` (bounded wait).
  Completion consumes the capture and returns `artifactId`, sanitized name, MIME,
  and byte length; `artifact_read` retrieves the original bytes without refetching.
  Waiting on a held body remains pending; failures and unavailable bytes are errors.
  A timeout retains the capture. `download_delete` releases it without claiming to
  cancel the application's HTTP request. Captures are bound to physical documents;
  retired Page/frame artifacts are removed on the next host operation, and session
  close/EOF releases all state. Upload artifacts remain session-owned. No file tool
  grants page JS or suggested filenames access to host paths.
  Limitation: replacing the realm's `String` constructor can make the dependency's
  trusted Event constructor fail; the tool reports that error. File selection may
  already have changed before input/change event construction fails.

### Trusted native input: mouse and keyboard

A retained Page (`create_page`) owns a **trusted native input device** — real
pointer and keyboard events (`isTrusted: true`, native cursor/button/modifier
state that persists across calls), not synthetic `dispatchEvent`. Guest page JS
cannot reach the device. Six retained-tier MCP tools drive it (each is addressed
through the retained owner — `session_name`/`target`/`frame`/`timeout_ms` — and
returns the post-input live-document snapshot; key text is never echoed in a
receipt or error):

- **`mouse`** — one raw primitive: `move`/`down`/`up`/`click`/`wheel`.
  `move`/`click` go to viewport CSS `x,y`; `down`/`up`/`wheel` act at the retained
  cursor. `button`, `click_count` (1–3), `delay_ms`, interpolation `steps` and a
  `modifiers` override are supported.
- **`mouse_actions`** — an ordered `actions` batch (up to 256) dispatched as one
  atomic input turn, sharing the retained cursor/buttons/modifiers; a runtime
  failure stops the sequence and non-idempotent clicks are never retried.
- **`drag`** — one native HTML5 drag-and-drop (`dragstart`→`drag`/`dragenter`/
  `dragover`→`drop`/`dragend`) with an operation-owned `DataTransfer`, distinct
  from a held-pointer drag. Args: `source`, optional `destination`, `steps`, and
  seeded string `data` items.
- **`keyboard`** — one raw key event: `down`/`up`/`press`/`type`. `down`/`up`/
  `press` take a physical US-QWERTY `code` (e.g. `KeyA`, `Enter`, `ShiftLeft`);
  `press` accepts a modifier chord; `type` takes `text` with optional per-key
  `hold_ms`/`interval_ms` cadence. `insert_text` is rejected as an explicit
  unsupported capability (no guest-script fallback). Modifier and focus state
  persist across calls and across the mouse/gesture tools.
- **`gestures`** — a bounded, ordered human batch (`move_to`/`click`/`hover`/
  `pointer_drag`/`wheel`/`focus`/`type`/`key_down`/`key_up`/`press`/`wait`)
  serialized as one native input run. Pointer motion is planned by a native
  gesture planner under a resolved **human-likeness profile** (library `human-v1`
  → Page default → request → per-action); `direct` mode is instantaneous and
  robotic. A `seed` makes planned motion and sampled timing deterministic.
- **`input_profile`** — atomically `get`/`set`/`reset` the session-default gesture
  profile (the Page precedence layer): path/curvature, velocity/ease,
  motion budget, jitter, overshoot, speed/accel caps, and reaction/pause/hold/
  inter-click/inter-key delay bands. `set` validates the complete resolved profile
  before committing and carries no keys or text.

The Playwright shim routes `page.mouse`/wheel/drag/hover, keyboard and
`Locator.press`, `Locator.selectText`, and child-frame/popup input through this
same native stack — see
[LIMITATIONS.md](./rust/playwright-shim/LIMITATIONS.md).

### Perception, frames, and workflows (retained Page)

- `scan_affordances` groups a page/frame's actionable elements (form controls,
  submission points, links, buttons/click-handlers, ARIA widgets, overlays,
  load-more triggers), each with a stable ref and an effect-honesty tag; on a
  retained Page it reads live listeners (`include_handlers`) and live-layout
  geometry (`include_geometry`). `element_handlers` lists one element's listeners.
- `set_of_mark_screenshot` draws numbered boxes over the actionable elements on a
  synthetic screenshot and returns a legend mapping each mark to its ref/role/
  name/bbox.
- `frame_map` enumerates the live iframe tree (nested frames, src, same/cross-
  origin, sandbox, geometry, loaded state, ad/tracker/embed classification).
  `list_scripts` inventories every `<script>` (resolved src or inline hash, type,
  attributes, classification, execution evidence), optionally descending into
  nested same-origin frames.
- A `frame` argument addresses a child document on the read/extract/snapshot/
  `screenshot` tools; `storage_inspect` reports cookies + local/session storage
  and an IndexedDB summary, per frame. `network_inventory` is a structured
  per-request log with per-frame attribution, ResourceTiming, and beacon/keepalive
  markers; `ad_refresh_watch` detects ad-slot refresh and creative swaps over time.
- `wait_for_text` and `wait_for_element_stable` join the real-time wait states.
- `workflow` runs an ordered, bounded, approval-gated sequence of retained tools;
  `form_plan`/`form_commit` verify a live form fill and commit it once; `collect`
  resumably collects items across a paginated or virtualized list; and
  `extract_contract` validates a selector-bound extraction against a JSON Schema
  with per-field evidence.

An optional **compact tool profile** (`TURBO_SURF_MCP_PROFILE=compact`) advertises
a curated browsing+extraction subset to cut schema tokens; every tool stays
callable by name, and version-matched guidance is served over the
`turbo-surf://workflow` MCP resource.

The server speaks newline-delimited JSON-RPC 2.0 (MCP `2024-11-05`, `ping`
included). A tool that runs and fails answers a normal result with `isError: true`
and the message as its text; protocol failures use the JSON-RPC codes (`-32700`
unparseable line, with `id: null`; `-32600` not a request; `-32601` unknown
method; `-32602` missing `name`, non-object `arguments` or unknown tool).
`screenshot` refuses surfaces over 16384x16384 px, and `screenshot`/`set_viewport`
refuse a dimension over Chrome's 10,000,000 px bound.

`render`/`set_mode` switch the Page into the JS render tier (a true V8 isolate over
the native DOM); then `eval_js` and `inject_js` run against the **live render heap**
(page globals, handlers) and each mutation appends to a DOM-history trail readable
via `latest_dom`/`dom_history`.

`run_playwright` executes a **Playwright-style script** directly — `page` /
`locator` / `getBy*` / `expect` (with `.not`) / `test()` blocks — over the engine,
no browser. Args: `{ script, url?, testIdAttribute? }` (a `url` navigates first,
honoring `set_mode` so an SPA hydrates). It returns `{ ok, ran, logs }` or
`{ ok:false, error, logs }` — a failed assertion is a result, not a tool error:

```jsonc
// tools/call run_playwright
{ "url": "https://example.com", "testIdAttribute": "data-test-id",
  "script": "await expect(page.locator('h1')).toHaveText('Example Domain');\nawait page.fill('#q','rust');\nawait expect(page.locator('#q')).toHaveValue('rust');" }
```

### Set it up in Claude Code (step by step)

Never set up an MCP server before? This is the whole thing — three commands.

**1. Check the prerequisites.** You need [Node ≥ 20](https://nodejs.org)
(`node -v`) and the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code)
(`claude --version`). That's it — **no Rust, no Chromium, no build step**. `npx`
downloads a small launcher plus the prebuilt native binary for your OS the first
time you run it.

**2. Register the server.** Run this once (the `--` separates Claude's flags from
the command Claude will spawn):

```sh
claude mcp add turbo-surf -- npx --yes --package turbo-surf turbo-surf-mcp
```

That writes the server into your Claude Code config. `npx --yes --package turbo-surf turbo-surf-mcp`
resolves + spawns the native binary over stdio — one process, no Node hosting it,
no browser.

**3. Verify it's connected.** List your servers (look for `turbo-surf` →
`✓ connected`):

```sh
claude mcp list
```

Now start (or restart) Claude Code and ask it to, e.g., *"use turbo-surf to fetch
the markdown of example.com"* — the MCP tools above are available. Remove it later
with `claude mcp remove turbo-surf`.

**Scope (where the server is registered).** To share it with a repo, add
`--scope project` — that writes a
`.mcp.json` you can commit:

```jsonc
// .mcp.json — committed; teammates get the server automatically
{
  "mcpServers": {
    "turbo-surf": { "command": "npx", "args": ["--yes", "--package", "turbo-surf", "turbo-surf-mcp"] }
  }
}
```

**Running from a checkout** (contributors) — point at a local build instead of npm:

```sh
cargo build --release -p turbo-surf-mcp --manifest-path rust/Cargo.toml
claude mcp add turbo-surf -- "$PWD/rust/target/release/turbo-surf-mcp"
```

**Troubleshooting.** `command not found: claude` → install the Claude Code CLI.
`npx` hangs the first run → it's downloading the binary; let it finish (or pre-warm
with `npx --yes --package turbo-surf turbo-surf-mcp` in a terminal, then Ctrl-C). Shows `✗ failed` in
`claude mcp list` → run the command directly to see the error; on an unsupported
platform there's no prebuilt binary (build from a checkout as above).

**Other MCP clients** (Claude Desktop, Cursor, …) — point their MCP config's
`command` at `npx` with args `["--yes", "--package", "turbo-surf", "turbo-surf-mcp"]`, or at the binary path.

## Looking like a real browser (fingerprint + anti-bot)

The default profile reports **Chrome 158** through its UA and client hints
(`sec-ch-ua`, `sec-fetch-*`, …), with a configured per-version header order
and a corresponding `navigator` (`platform`, `vendor`,
`webdriver: false`, plugins, `window.chrome`, native-`toString`, coherent
`userAgentData` brands + `fullVersionList`) inside the JS render tier. This is an
emulated browser surface; successful identity probes do not establish complete
Chrome parity or acceptance by a site's anti-bot system.

Version-specific fingerprint data (reported major, full build for high-entropy
UA-CH, the navigation **header order** and the measured per-request-class orders,
`Accept`/`Priority` per destination — all of which Chrome changes across releases)
lives in a data registry (`turbo-surf-core/src/browser_releases.json`, compiled into
the `browser` module): one coherent, measured config per supported Chrome version,
defaulting to Chrome 158.0.8127.108. Wire headers and the render-tier navigator read
from it. A new release is measured and written by one command —
[`harness/detection/reversion-chrome.mjs`](harness/detection/CHROME-REVERSION.md)
runs the Chrome identity battery (TLS/H2/headers/client hints/JS identity) and
diffs Chrome against turbo-surf; a reported version change does not upgrade V8
(the JS-engine gap stays recorded).

### Quick start (challenge solvers)

The native engine runs without a solver. The reliable production path for
pages behind an anti-bot wall is the managed [browser sidecar](docs/MCP-BROWSER-SIDECAR.md):

```sh
cargo build --manifest-path rust/Cargo.toml --release -p turbo-surf-mcp
# then, from an MCP session:
provision_browser_sidecar { channel: "stable", headless: true }
mint_cookie { url: "https://protected.example/" }
```

Automatic crawl strategy (`set_mode "auto"` + `detect_strategy`) auto-applies
the browser sidecar when `TURBO_SURF_BROWSER_CMD` is set, and auto-applies the
third-party keyed solvers (Hyper, Scrapfly) when their API keys are real. The
in-house solver scaffolds (`cloudflare`, `awswaf`, `akamai`, `recaptcha`) are
**experimental and unvalidated**; they are only used when the caller opts in
by setting `TURBO_SURF_SOLVER` explicitly, and `SOLVERS.md` flags each one.

### Configuration reference

| Variable | Behavior |
| --- | --- |
| `TURBO_SURF_SOLVER` | Explicit solver opt-in: `browser` (reliable), `hyper`/`scrapfly` (production, keyed), or the experimental in-house scaffolds `cloudflare`/`awswaf`/`akamai`/`recaptcha`. |
| `HYPER_API_KEY` | Key for the Hyper challenge provider. |
| `SCRAPFLY_API_KEY` | Key for the Scrapfly ASP/cookie provider. |
| `TURBO_SURF_BROWSER_CMD` | Explicit browser solver command; also optional fallback when an in-house solve returns an error. |
| `TURBO_SURF_PROXY` | Process-wide native/browser proxy endpoint, frozen at first native transport use; see [proxy routing](docs/NETWORK-PROXY.md). A per-session override is available via `set_proxy`. |

See [SOLVERS.md](./docs/SOLVERS.md) for provider dispatch, placeholder-key
handling, sidecar protocols, and limitations. The in-house paths are opt-in
scaffolds; configured solving and fixture success do not guarantee acceptance
by a live challenge, CAPTCHA, or cookie replay.

### Animation presentation

Contexts can select `animations: "disabled"` for deterministic underlying effect
presentation while preserving ordinary callbacks and canonical animation lifecycle.
The default is `enabled`. Rust, NAPI and MCP configuration share the same policy;
see [ANIMATION-POLICY.md](./docs/ANIMATION-POLICY.md).

### Build features and GPU bridge

[BUILD-FEATURES.md](./docs/BUILD-FEATURES.md) is the feature/default matrix for all
eight crates, release artifacts, toolchains and platform requirements. Cargo
features are additive: disabling a package's defaults does not necessarily disable
defaults enabled through its dependencies.

- **`impersonate`**: BoringSSL-backed transport, enabled in stock MCP/NAPI builds.
  The lower-level core can be built with its defaults disabled for rustls; consult
  the dependency matrix before assuming a top-level flag changes the full graph.
- **`gpu-metal`**: optional macOS wgpu/Metal replay for supported canvas/WebGL
  operations. MCP and NAPI install the corresponding callbacks; Python's feature
  forwarding alone does not install a guest WebGL callback.
- **`coretext`**: optional macOS canvas-text rasterization. It is independent of
  WebGL replay and does not establish Chrome PNG or arbitrary-scene pixel parity.
- **`native-sdk-frame-read`**: a separate opt-in browser-environment capability;
  enabling a feature does not install a Chrome SDK or make every SDK operation
  available.
- **`avif` / `jxl`**: enabled in stock screenshot-capable package builds; see the
  matrix for individual crate defaults and decoder/build requirements.

The [GPU bridge guide](./docs/GPU-BRIDGE.md) distinguishes Metal replay, CoreText,
SDK/frame integration, capability checks and fallback behavior. GPU/CoreText
features are off in stock release artifacts. Historical matching fingerprint
scenes are bounded measurements, not a general parity or fallback guarantee.

MCP tools for stealth and emulation:

- **`set_fingerprint`** overrides navigator fields.
- **`set_emulation`** wires the built emulation surface
  (prefers-color-scheme, prefers-reduced-motion, locale/Accept-Language,
  geolocation + permission grants, extra HTTP headers, HTTP basic-auth
  credentials, offline).
- **`set_proxy`** installs a per-session HTTP/HTTPS or SOCKS proxy; the
  reported label strips credentials.
- **`stealth_status`** inspects the active profile, solver, render fingerprint
  overrides, emulation state, proxy override, and timezone.
- **`probe`** and **`probe_mint`** run a page's own integrity JS in-isolate
  to report the env surface it reads and any cookies earned.
- **`human_interact`** plays scripted input — curved mouse motion, real
  mousedown→dwell→mouseup→click, human typing, hover + focus/blur — as a
  generic step sequence or a saved `routine`.

**Human interaction (`human_interact`).** This MCP tool plays a `steps` array or
saved `routine` through the private native input device. The `google-serp` routine
moves to the search box, clicks, focuses, types `{query}` and presses Enter.
Motion planning keeps curved paths, start offsets, delays and click dwell; native
input provides real focus, trusted events and cancellable editing. Unsupported
focus steps without a CSS selector return an error. `{click:true}` clicks at the
current pointer. Guest scripts cannot access the native dispatch capability.
Static calls honor `timeout_ms` (1–30000 ms): one deadline covers rehydration,
input and navigation. The default is 10000 ms; the `google-serp` routine declares
30000 ms, and an explicit caller value wins. Timeout or cancellation stops further
input. A timeout after setup preserves an already committed native response.
Cancellation or timeout during setup leaves the prior static document current.
Input completion does not establish server acceptance. Fresh native-cookie Google
controls complete genuine consent
and form navigation, but reliable native SERP acceptance remains unresolved. See
the [latest sanitized capture](./harness/detection/GOOGLE-LAST-RUN.json),
[reusable differential harness](./harness/detection/README.md),
[exact Chrome155 setup and flags](./harness/detection/CHROME-REVERSION.md) and
[dated observations](./harness/detection/FINDINGS.md).

**Render-tier realism.** The isolate is shaped to match real Chrome structurally, verified by
diffing a shared collector against real headed Chrome (the reusable probes under
[`scripts/browser-sidecar/probes/`](./scripts/browser-sidecar/), run in Chrome via `run-probe.mjs`
and in-isolate via the `fp_snapshot` example). Highlights:

- **`navigator` is a real `Navigator` instance** — zero own properties, all ~84 members on
  `Navigator.prototype` (native-marked getters/methods), `instanceof Navigator`, `webdriver`
  a prototype getter (not an own prop).
- **Window surface breadth** includes many Chrome interface constructors, `on*`
  slots and API objects. Exact property counts differ by document/version, and
  presence does not establish implementation parity.
- **Private helpers.** Render helpers live on the engine namespace, a V8 private
  that page script cannot reach by any property or symbol route (turbo-dom#222);
  driver scripts reach it through the engine eval entry points (`__tsNs`).
- **Native-fn shape**: masked shims report `[native code]` **and** have no own `prototype` (like
  real native functions); the `toString` anti-hook trap is itself shapeless.
- **Canvas 2D**: `getImageData` returns the real rendered pixels (byte-identical to Chrome for
  selected solids/shapes), `measureText` uses the faces live layout uses (system faces plus the document's loaded `@font-face` / `FontFace` faces, #130; static `screenshot`s load the page's `@font-face` faces themselves, #142), context
  class-tags as `CanvasRenderingContext2D` + `getContextAttributes`.
- **WebGL**: full enum-constant set on the context prototype; under `--features gpu-metal`,
  `readPixels` matched Chrome for the shared gradient scene when Metal was accessible.
  Unsupported draws/device failures can fall back to synthetic readback.
- Real **page-load lifecycle** (`readyState` loading→interactive→complete with `DOMContentLoaded`
  → window `load` → `pageshow`, in order), a Chrome-shaped **coherent high-resolution clock**
  (fractional `performance.now`/`timeOrigin`, batched rAF) with spread `performance.timing`. Observable
  time is **real**: `performance.now()`/`Date.now()` derive from real monotonic hrtime + virtual timer
  advance, so `setTimeout(fn, 100)` observes ~100ms elapsed (was 0ms — a chronometric-trap tell) and
  `timeOrigin + performance.now() == Date.now()` holds (verified by the shared clock probe, not a Google clearance result);
  timer *delays* default to virtual scheduling for fast crawling. The detection
  example selects real-time Window/frame timers before hydration; Rust consumers
  can opt in with `PageSessionOptions`. Plus **distinct**
  `Intersection`/`Resize`/`MutationObserver` constructors, real `MessagePort`/`MessageChannel`/
  `MessageEvent` instances, spec-shaped `navigator.permissions`, and general **nested-iframe realms**
  (loaded iframe/`srcdoc` scripts have their own V8 contexts and ECMAScript intrinsics,
  share the isolate and session cookies, and have a depth cap. DOM API wrappers and
  cross-origin enforcement still have limits).

Search strategies also take optional **`headers`** + **`internal_hosts`** maps (e.g. `Referer` +
`sec-fetch-site` for a real in-site-navigation shape). Opt into a coherent timezone with
**`TURBO_SURF_TZ`**. The synthetic google/youtube consent (`SOCS`) cookie is param-driven —
**`set_consent_socs`** overrides the value, and `""` seeds none so the *real*
`consent.google.com/save` Accept-all handshake runs instead of the shortcut (measured: both paths
still yielded the JS-gated shell in those historical runs). The probes cover selected
interfaces; they do not establish complete Chrome parity. Current fixes parse stylesheet
rules, expose parsed hidden-control values, allocate independent frame intrinsics and
execute classic scripts on the host pump with document source locations. Session-scoped
Accept-CH and resource metadata now distinguish navigation, scripts and fetches. GPU
renderer identity comes from the real adapter. See the [dated comparison](./harness/detection/FINDINGS.md)
for acceptance results and remaining limits.
A shell must be executed before classifying the final outcome; `/sorry` alone does not
prove IP reputation is the cause.

For the Turbo-DOM 0.8.11 native tap and canvas capture paths, see
[host integration and current limits](docs/DOM-0.8.11-HOST.md).

### Historical Chrome parity (0.6.0)

Remeasured on 2026-10-29 (turbo-surf 166d2d6, turbo-dom 0189e4d) against frozen headless
Chrome 156.0.8078.47 / V8 15.6.75.19, localhost only, with the stock V8 15.0 engine and all
four features (`impersonate`, `trust-anchors`, `gpu-metal`, `coretext`):

| measure | before | 0.6.0 |
|---|---|---|
| API inventory, same 75 interfaces: missing own members | 142 (Chrome 155, 2026-10-21); 52 (0.5.5) | **2** (`HTMLCanvasElement` `captureStream`, `transferControlToOffscreen`) |
| API inventory difference paths | 374; 264 | **4** (370 resolved, none introduced) |
| Render parity, surf corpora (383 outputs) | — | 52 changed, all declared (turbo-dom#142, #176); 0 undeclared |

These are descriptor/ownership measurements, not a claim of full Chrome parity. The
comparison crosses an oracle change (Chrome 155 → 156) and an engine change.
Google SERP acceptance for 0.6.0 is a separate run: see GOOGLE-SERP-0.6.0 (pending,
[turbo-surf#114](https://github.com/miaskiewicz/turbo-surf/issues/114)).

Known gaps, each tracked in its own issue:
[workers](https://github.com/miaskiewicz/turbo-surf/issues/104),
[canvas captureStream / offscreen / PiP, WebGL](https://github.com/miaskiewicz/turbo-surf/issues/106),
[IndexedDB event-path residuals](https://github.com/miaskiewicz/turbo-surf/issues/148),
[placeholder APIs (caches, cookieStore, Navigation, locks)](https://github.com/miaskiewicz/turbo-surf/issues/108),
[WebTransport over HTTP/3](https://github.com/miaskiewicz/turbo-surf/issues/175),
[abort reaction / microtask order](https://github.com/miaskiewicz/turbo-surf/issues/136),
[fetch residuals: compression-dictionary, Range, consumed-body text](https://github.com/miaskiewicz/turbo-surf/issues/137),
[CSP directives / reporting](https://github.com/miaskiewicz/turbo-surf/issues/110),
[form submissions to `_blank` / unknown names: no new windows, they throw (no-browser limit)](https://github.com/miaskiewicz/turbo-surf/issues/140),
[synchronous XMLHttpRequest](https://github.com/miaskiewicz/turbo-surf/issues/138),
[blob: script/style/image/frame sources](https://github.com/miaskiewicz/turbo-surf/issues/146),
[V8 15.0 vs 15.6](https://github.com/miaskiewicz/turbo-surf/issues/112),
[transport identity](https://github.com/miaskiewicz/turbo-surf/issues/113),
[Google SERP](https://github.com/miaskiewicz/turbo-surf/issues/114),
[GC / memory reclamation](https://github.com/miaskiewicz/turbo-surf/issues/115),
audio ([#27](https://github.com/miaskiewicz/turbo-surf/issues/27)); in turbo-dom:
[XPath](https://github.com/miaskiewicz/turbo-dom/issues/185),
[XML parsing](https://github.com/miaskiewicz/turbo-dom/issues/186),
[CSS animations](https://github.com/miaskiewicz/turbo-dom/issues/187),
[focus / pickers / dialog](https://github.com/miaskiewicz/turbo-dom/issues/188),
[FileList / selector error text](https://github.com/miaskiewicz/turbo-dom/issues/189),
[RTL / vertical writing / quirks](https://github.com/miaskiewicz/turbo-dom/issues/190),
[shaping / font metrics](https://github.com/miaskiewicz/turbo-dom/issues/191),
[inset box-shadow](https://github.com/miaskiewicz/turbo-dom/issues/192), plus the
block/table layout residuals already filed there. Measurement history:
[findings](./harness/detection/FINDINGS.md),
[runbook](./harness/detection/CHROME-REVERSION.md),
[remaining work](./harness/detection/PARITY-GAPS.md).


---

**TLS/HTTP-2 fingerprint (`impersonate`).** rustls can't forge Chrome's
JA3/JA4 + Akamai HTTP-2 fingerprint. The default MCP build uses BoringSSL
(`wreq`) with the [upstream Chrome 154 profile](https://github.com/0x676e67/wreq-util/blob/5715529002738f46eea86a7271f918f9374d3582/src/emulate/profile/chrome/tls.rs)
and the measured Chrome 158 navigation identity. Registry packages
`turbo-surf-wreq` 0.16.8 and `turbo-surf-wreq-util` 0.2.4 retain the Rust aliases
`wreq` and `wreq-util`. Their HTTP/2 closure uses `turbo-surf-http2` 0.5.23
(the Chrome opening-burst ACK fix), `turbo-surf-wreq-proto` 0.2.9 and
`turbo-surf-wreq-rt` 0.2.2-rc.8. BoringSSL
remains `turbo-surf-btls`, `turbo-surf-btls-sys` and `turbo-surf-tokio-btls` 0.5.6.
The wreq base is upstream 0.16.5 (`bb52ee29`), with checksum-pinned patches for
Chromium TLS capabilities, public connection metadata, post-ALPN HTTP/1 header
exclusion, and request-owned HTTP/2 priorities. The wreq-util, btls and BoringSSL
source revisions remain unchanged. Exact revisions and the reproducible licensed
distributions are recorded in [transport provenance](rust/release-deps/transport/README.md).
These APIs require Rust 1.98.0,
pinned in `rust/rust-toolchain.toml`.

```bash
cd rust
cargo build --release -p turbo-surf-mcp --features impersonate
cargo test -p turbo-surf-core --test client_hello
```

The offline ClientHello regression checks the cipher sequence, signature-algorithm
GREASE, ML-DSA44/65/87, and exact public trust-anchor IDs against a local Chrome
154.0.8037.98 capture. The former empty trust-anchor patch is superseded by upstream
support. Surf libraries published from this source use the explicit named registry dependency
graph, so consumers do not need the former workspace Git patches. Preparing or
publishing those dependencies is separate from a passing
[actual packaged-consumer check](rust/release-deps/surf-consumer/README.md);
source review alone does not establish distribution compatibility.

The development candidate also negotiates genuine compression dictionaries from
partitioned native session state and decodes selected Brotli/Zstandard responses.
Policy-aware document/link discovery, independent encoder fixtures and Chrome
controls are described in the [dictionary parity notes](harness/detection/COMPRESSION-DICTIONARIES.md).
Dictionary-coded bodies now have bounded incremental decoding and cancellation
controls. Fresh live traces also show native dictionary acquisition/negotiation;
that does not demonstrate live dictionary decoding, complete browser parity or
Google acceptance. See the [live header boundaries](harness/detection/COMPRESSION-DICTIONARIES.md#final-live-google-observation--2026-10-16).

Native WebCrypto uses a reproducibly hardened Deno provider and genuine Rust
X-Wing keys for Chrome 155's `MLKEM768-X25519`. Key permissions and private native
cloning have adversarial regression coverage; the covered localhost algorithm
queries and KEM roundtrips match Chrome 155. The render crate's `deno_crypto`
alias resolves `turbo-surf-deno-crypto` 0.273.7 (upstream 0.273.0 plus the reviewed
patch), preserving the reviewed hardening and native clone API through its
matching Deno/V8 registry graph. See the
[provider provenance](rust/release-deps/deno/DENO_CRYPTO.md) and the
[itemized browser parity backlog](harness/detection/PARITY-GAPS.md) for remaining
behavior and validation limits.

Deno Web, WebIDL and Crypto JavaScript is compiled into the render crate in both
stock and native SDK builds; no runtime opt-in or build-machine Cargo source tree
is required. The [crate-local source manifest and reproducer](rust/crates/turbo-surf-render/DENO-EXTENSIONS.md)
documents the 28 exact licensed modules, taken from the Deno distributions'
`embedded_sources` tables (nothing vendored); the render tests check every module's
SHA-256 and length against reviewed pins. Installed-artifact JavaScript tests remain
a separate portability gate.

The release/0.8.11 render tier selects `turbo-surf-deno-core` 0.412.7 and
`turbo-surf-deno-v8` 0.4.2, sharing turbo-dom's `turbo-dom-v8` 158.0.0
with `turbo-dom-browser-env` 0.8.11. Source builds require the matching patched
V8 158 SDK archive and binding with verified SHA-256 values; see the
[Deno build requirements](rust/release-deps/deno/README.md#v8-158-candidates).
The Deno core port validates startup flags and uses scoped local handles.
Engine identity and the harness's browser identity remain separate measurements.
The [Chrome 155 source profile](harness/detection/engine-155/README.md) and
[Chrome 154 profile](harness/detection/engine-154/README.md) describe historical
SDK integrations; their earlier validation does not establish support with the
V8 158 dependency graph. [TRANSPORT-155.json](harness/detection/TRANSPORT-155.json)
retains the earlier measured ClientHello, HTTP/2 and navigation header controls.
The differential harness records which engine was built; this experimental profile
does not change the published default or establish complete browser parity.

Enabled by default in `turbo-surf-core` and the MCP binary. Use
`--no-default-features` for the rustls backend. The differential harness enables the
`trust-anchors` compatibility alias, `gpu-metal` and `coretext`.

**Fingerprint seed pool.** `turbo-surf-core::fingerprint` holds ~4000 internally
coherent real-Chrome identities (UA ↔ client hints ↔ `navigator` all agree),
selected deterministically by a client key — the same host always gets the same
profile, while the fleet spreads across the pool. The MCP session and the crawl
navigator select profiles per host, but `FetchOptions.profile` only controls default
headers on the rustls backend. The wreq backend currently pins `default_profile()`;
rotating the render profile there can produce a mismatch. The differential harness
pins the native default in both layers. For rustls, use:

```rust
use turbo_surf_core::{fingerprint, net::{fetch_html, FetchOptions}};
let profile = fingerprint::select("example.com");      // stable per key
let opts = FetchOptions { profile: Some(&profile), ..Default::default() };
let res = fetch_html("https://example.com/", opts).await?;
```

**Challenge solvers.** `ChallengeSolver` adapters can solve a detected
challenge and return cookies for native replay. The reliable production
paths are the managed browser sidecar (`provision_browser_sidecar` +
`mint_cookie`) and the keyed third-party providers (Hyper, Scrapfly). The
in-house scaffolds for Cloudflare, AWS WAF, Akamai and reCAPTCHA are opt-in
experimental paths and are flagged as such in
[SOLVERS.md](./docs/SOLVERS.md); automatic crawl strategy never selects
them on its own.

**Controllable render fingerprint.** Every render-tier `navigator` field has a
default from the registry's default release and is overridable at runtime via the MCP `set_fingerprint`
tool (or `turbo_surf_render::set_fingerprint(json)`):

```jsonc
// MCP: set_fingerprint
{ "overrides": {
    "userAgent": "...", "platform": "Win32", "vendor": "Google Inc.",
    "languages": ["en-GB", "en"], "hardwareConcurrency": 16, "deviceMemory": 8,
    "chromeMajor": 150, "screen": { "width": 2560, "height": 1440 },
    "devicePixelRatio": 2,
    "connection": { "effectiveType": "4g", "rtt": 50, "downlink": 10 },
    "userAgentData": { "platform": "Windows", "brands": [ /* … */ ] }
} }   // {} resets to the default release's macOS defaults
```

`stealth_status` reports the active profile, the wired solver, the pool size,
the render fingerprint overrides, the live emulation state (colorScheme,
reducedMotion, locale, geolocation, extra headers, masked HTTP credentials,
offline), the per-session proxy override (host and scheme only — credentials
stripped) and the current timezone status.

**Debug mode (`probe`).** To see *what* a page's anti-bot JS reads — and what's
still missing — run the `probe` MCP tool (or `turbo-surf-render::probe_globals`):
it runs the page's scripts with `navigator`/`screen`/`window.chrome`/canvas
instrumented and reports every property touched plus the reads that returned
`undefined` (your shim to-do list). The runnable example
`cargo run -p turbo-surf-render --example probe-script -- script.js` does this on
any real captured challenge script.

## Playwright drop-in (run your e2e specs with no browser)

turbo-surf's page API is Playwright-shaped, and `rust/playwright-shim/` is a
**Playwright-compatible facade** backed by the native engine — **no Chromium**.
A `register.mjs` module-resolution hook redirects imports of `@playwright/test`
(and `playwright` / `playwright-core`) to the facade. Compatible existing specs
can run on `node:test`:

```sh
node --import ./rust/playwright-shim/register.mjs --test 'e2e/**/*.spec.mjs'
```

It provides **Page**, **Locator**, **expect** (five assertion classes),
**BrowserContext**, **APIRequestContext**, and **test + fixtures** over the engine:
navigation, every `getBy*` locator, locator composition/filtering, DOM actions
(`click`/`fill`/`check`/`selectOption`/…), `evaluate`/`render` in the V8 tier,
cookies + real `setExtraHTTPHeaders`, and supported matchers. Most of the surface
is pure JS and never crosses into Rust; only genuine DOM/render semantics do (and
an `expect(locator)` chain is batched into one crossing).

`page.screenshot()` renders a **synthetic** image (PNG, JPEG or SVG) from a native
layout+paint of the current HTML — no browser, no Chromium. It's *reasonably
representative*, not pixel-faithful (`position`/`z-index` are honored via CSS
stacking order; `<img>` + `background-image` are fetched and painted —
PNG/JPEG/GIF/WebP/BMP/ICO/AVIF/JPEG XL + SVG, unknown formats fall back to a placeholder). `fullPage`
grows to the content height. Runs only when asked, over any HTML snapshot; the
viewport is configurable. See the `screenshot` MCP tool + `screenshot`/`screenshotSvg`
napi functions.

The facade includes live DOM geometry and input, but remains a bounded browser
replacement. Current behavior is summarized below; the per-method
[coverage map](./rust/playwright-shim/LIMITATIONS.md) is authoritative.

| Surface | Current behavior |
| --- | --- |
| Geometry and media | Native bounding boxes, scrolling, viewport/media settings and live frame operations, subject to documented resource/layout admission. |
| Input | Locator actions, keyboard, hover, mouse/touch and drag event paths operate on the live engine; physical input and compositor behavior are not provided. |
| Network | Page-scoped fetch/XHR interception, callbacks and HAR playback; general document/resource interception and context routes have separate limits. |
| JS↔host | `exposeFunction` and `exposeBinding` callbacks, including asynchronous replies. |
| Waiting and events | Driven live-session timers, waiters and console/network events; static snapshots do not run a continuous background browser loop. |
| Unavailable capture | PDF, video, element screenshots and visual snapshot assertions remain explicitly unsupported. Page screenshots use the native synthetic tier. |

Client-rendered applications can execute their own scripts in the V8 tier.
Compatibility depends on the APIs and layout features the application uses, not
on whether it is called an SPA. Synthetic screenshots are representative native
renders; they are not browser compositor captures. Animation support remains
separate from geometry on an animated target: unaffected local reads are scoped,
while unsupported dependent reads still fail explicitly. Set
`animations: "disabled"` on a Playwright shim context to use underlying geometry
without sampling presented animation values.

## Python

The engine is also a **PyO3 binding** on [PyPI](https://pypi.org/project/turbo-surf/) —
prebuilt abi3 wheels (CPython 3.8+) for Linux (x86_64/aarch64), macOS (arm64), and
Windows (x64), **no Rust toolchain, no Chromium**. It's fetch-free: you pass a
page's HTML in and get a view out (Markdown, visible text, links, a typed
extraction, an a11y tree); for JS-gated pages it runs the page's **own scripts** in
the same V8 isolate over a native DOM.

```sh
pip install turbo-surf
```

```python
import turbo_surf as ts

html = open("page.html").read()
ts.markdown(html, base_url="https://example.com/")   # -> Markdown str
ts.text(html)                                        # -> visible text
ts.links(html, base_url="https://example.com/")      # -> list[str]

# Typed extraction: a JSON schema maps field names to selector specs.
schema = '{"title": {"selector": "h1"}, "prices": {"selector": ".price", "list": true}}'
ts.extract(html, schema, base_url="https://example.com/")   # -> JSON str

# JS-gated page: run its own scripts, read the hydrated DOM.
hydrated = ts.render(html, script, base_url="https://example.com/")
```

Fatal faults (malformed schema JSON, a render-tier failure) raise
`turbo_surf.TurboSurfError`; the non-JS views never raise. Full function table:
[`rust/crates/turbo-surf-py/README.md`](./rust/crates/turbo-surf-py/README.md).

## Benchmarks — pending re-run

Current release performance has not been established by the historical benchmarks.
The 0.6.0 consolidation and subsequent engine changes invalidate using those numbers
as a v0.8.11 speed claim. Current same-workload validation and profiling must identify
the exact source, build profile, workload, passing case counts and timing conditions. The last measured (pre-consolidation) runs
— the Playwright-routine comparison against Chromium/Firefox/WebKit and the
crawler-vs-crawler races — are kept in
[`docs/BENCHMARKS-history.md`](./docs/BENCHMARKS-history.md). Harnesses:
[`harness/competitive/`](./harness/competitive/README.md) (`npm run harness`) and
[`harness/crawlers/`](./harness/crawlers/README.md) (`npm run crawl-bench`,
`crawl-bench:js`).

## Development

The engine is Rust (`rust/` workspace); the only JS is the launcher (`cli.js`/
`index.js`) + the dev harness.

```sh
cd rust
cargo test --workspace                      # the offline suite
cargo clippy --workspace --all-targets
cargo fmt
cargo build --release -p turbo-surf-mcp    # the MCP binary the launcher spawns
cargo bench -p turbo-surf-view             # Rust microbench (parse / views)
```

From the repo root: `npm run check` lints/formats the launcher JS, runs the Rust
gate, and runs the **Playwright shim** suites (`npm run test:playwright` =
`build:addon` → `test:shim` offline unit tests → `test:e2e` drop-in specs through
`register.mjs`, no Chromium). `npm run harness` / `crawl-bench` / `hotpath` run the
benchmarks (install `playwright` + `crawlee` ad-hoc for the competitor engines).

### Gates

Branch CI runs automatically when a PR is opened, reopened, or updated, regardless
of its target branch. A branch push without an open PR does not start CI.
To run the full CI workflow without a PR, use **Actions → CI → Run workflow** and
select the branch, or dispatch it with GitHub CLI:

```sh
gh workflow run ci.yml --repo miaskiewicz/turbo-surf --ref release/0.8.11
gh run list --repo miaskiewicz/turbo-surf --workflow ci.yml --branch release/0.8.11 --event workflow_dispatch
```

Replace the ref with your branch. It must contain the `workflow_dispatch` trigger;
merge the latest `main` into older branches first. Manual CI on a branch does not
publish packages. Release-tag and explicit manual release workflows remain separate.

PR CI (`.github/workflows/ci.yml`) runs on ubuntu:

- **lint + test** on Node 22 (launcher lint, the Rust workspace, and Playwright shim).
- **Coverage, blocking**: a sharded `cargo tarpaulin` (`coverage-shard` matrix: render,
  mcp, and core+view+page+transform), merged by the `coverage` job, which fails below the
  workspace `fail-under` (95.0, `rust/tarpaulin.toml`) or any per-crate floor in
  `rust/coverage-floors.json` — render 94.0, core 99.5, mcp 99.7, view 99.9, page and
  transform 100; the napi/py bindings are excluded.
- **Complexity, blocking**: `complexity / rust` and `complexity / js` (cc <= 15 per function)
  gate the workflow; one limit for the whole repo, no allow-list.

macOS, Windows and Linux binaries and wheels are built only by the release workflows
(`release.yml`, `release-py.yml`). Details: [`docs/QUALITY-GATES.md`](./docs/QUALITY-GATES.md).

Current release guides cover [automatic crawl strategy](docs/MCP-CRAWL-STRATEGY.md),
[managed browser sidecars and cookie replay](docs/MCP-BROWSER-SIDECAR.md),
[clipboard text](docs/MCP-CLIPBOARD.md),
[input tools](docs/MCP-INPUT.md), [session init scripts](docs/MCP-INIT-SCRIPTS.md),
[trusted single taps](docs/TRUSTED-TOUCH.md), and
[native dialog exposure](docs/DIALOG-ACCEPTANCE.md).

## License

MIT

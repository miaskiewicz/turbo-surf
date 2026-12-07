# Re-versioning turbo-surf to a new Chrome release

This handbook is for whoever (human or agent) moves turbo-surf's emulated browser
identity to a new Chrome stable. That happens about 20 times a year. The work is
data-driven: one command measures the new Chrome, diffs it against the current
identity and against turbo-surf, and rewrites the registry. A person is needed only
when a delta can't be expressed as data. The tool stops and says so when that
happens.

This is the single canonical reversion runbook. Two living artifacts stay
separate: [REVERSION-LOG.md](./REVERSION-LOG.md) (append-only, one entry per
reversion) and [PARITY-GAPS.md](./PARITY-GAPS.md) (the current turbo-surf vs
Chrome difference record this process refreshes). The former Chrome-155 parity
runbook, the Chrome-156 API-inventory remeasure note and the oracle-recapture
workflow are consolidated here as appendices A–C.

## Every-2-weeks reversion (quick path)

Chrome ships a stable about every two weeks. Each time:

```sh
# 1. Is there a newer stable than the registry default? (no browser, no build)
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app" --check

# 2. Freeze that branded stable as the parity ORACLE, and fetch the matching
#    Chrome-for-Testing headless-shell as the DISTINCT capture PRODUCER (so oracle
#    evidence is cross-validated by a second, independently built binary).
node harness/detection/reversion-fetch.mjs --version <X.Y.Z.W> --kind chrome-headless-shell \
  --out .native-builds/producers        # prints the producer executable + sha256

# 3. Producer-side recapture + cross-version fixture diff + a log-entry template:
node harness/detection/reversion-playbook.mjs --version <X.Y.Z.W> \
  --oracle "/Applications/Google Chrome.app"

# 4. Native-engine parity + the H2 behavior gate (needs the built turbo-surf binary):
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app"

# 5. Review the diff (§5), refresh PARITY-GAPS.md for any moved gap, append a
#    REVERSION-LOG.md entry, run the gates (§7), then commit (§3 step 5).
```

The branded stable is the oracle (frozen by `freeze-chrome.mjs`); Chrome-for-Testing
is only ever the distinct producer, never the claimed identity. Do not claim a
stable that is too new to have shipped widely (e.g. Chrome 159 at v0.8.9 time).

Contents:

1. [What the identity is made of](#1-what-the-identity-is-made-of)
2. [The battery: what each check measures](#2-the-battery-what-each-check-measures)
3. [Bump procedure](#3-bump-procedure)
4. [CI / scheduled mode (`--check`)](#4-ci--scheduled-mode---check)
5. [Handling deltas](#5-handling-deltas)
6. [Never fake](#6-never-fake)
7. [Tests, fixtures and gates](#7-tests-fixtures-and-gates)
8. [Failure modes](#8-failure-modes)
9. [Worked example: 155 → 156](#9-worked-example-155--156)
10. Appendix A — Engine/SDK parity setup (was CHROME-PARITY-RUNBOOK.md)
11. Appendix B — Re-measuring API-INVENTORY.json (was REMEASURE-156.md)
12. Appendix C — Oracle recapture / oracle-scan workflow (was docs/ORACLE-RECAPTURE.md)

Files:

| Path | Role |
| --- | --- |
| `harness/detection/reversion-chrome.mjs` | The one entry point: detect, freeze, battery, diff, write, report |
| `harness/detection/reversion-fetch.mjs` | Resolve + download + sha-verify a pinned Chrome-for-Testing producer |
| `harness/detection/reversion-playbook.mjs` | Fetch producer, recapture Chrome-side controls, cross-version diff, log template |
| `harness/detection/REVERSION-LOG.md` | Append-only record of every reversion run |
| `harness/detection/chrome-identity-battery.mjs` | The battery collector (`--chrome` or `--native`) |
| `harness/detection/identity-server.mjs` | Loopback HTTPS/H2/H1 servers with ClientHello and H2-frame taps |
| `harness/detection/identity-wire.mjs` | ClientHello, JA3/JA3N/JA4, H2 frame and Akamai parsers (pure) |
| `harness/detection/identity-diff.mjs` | Parity and version diff, classification, registry derivation (pure) |
| `harness/detection/chrome-identity-probe.js` | The JS identity probe (hash-pinned) |
| `harness/detection/chrome-identity-known-gaps.json` | Every tolerated turbo-surf/Chrome difference, with its reason |
| `harness/detection/chrome-identity-import.mjs` | Builds a partial fixture from pre-battery captures (used once, for 155) |
| `harness/detection/chrome-identity.test.mjs` | Offline unit tests for all of the above |
| `harness/detection/fixtures/chrome-identity-<major>.json` | One measured Chrome identity per release |
| `harness/detection/TRANSPORT-<major>.json` (+ `fixtures/transport-*<major>-client-hello.bin`) | Chrome vs turbo-surf TLS/H2 record |
| `harness/detection/wss-hello.mjs` (+ `fixtures/wss-hello-chrome<major>.json`) | The battery's `wss:` TLS row: Chrome's https and WebSocket ClientHellos, diffed against `turbo-surf-core`'s `wss_hello` example (#179) |
| `rust/crates/turbo-surf-core/src/browser_releases.json` | The registry (compiled by `turbo-surf-core/build.rs`) |
| `rust/crates/turbo-surf-mcp/examples/identity_battery.rs` | turbo-surf's side of the battery (no-JS and render tiers) |

## 1. What the identity is made of

### The registry

`rust/crates/turbo-surf-core/src/browser_releases.json` is the only place a Chrome
version lives. `turbo-surf-core/build.rs` compiles it into `browser::RELEASES`
(newest first) and `browser::DEFAULT_MAJOR`. The build fails with a clear
`src/browser_releases.json: …` panic if the file is malformed. That covers releases
out of order, a `fullVersion` that doesn't start with its major, or a default with
no entry. Each release has these fields:

| JSON field | Rust field | Used by | Measured from |
| --- | --- | --- | --- |
| `major` | `major` | UA `Chrome/<major>.0.0.0`, `sec-ch-ua`, GREASE seed, seed pool | Browser.getVersion |
| `fullVersion` | `full_version` | `Sec-CH-UA-Full-Version(-List)`, `uaFullVersion`, `fullVersionList` | `getHighEntropyValues` |
| `headerOrder` | `header_order` | client-level wreq `OrigHeaderMap` (navigation order, with the `cookie` slot) | cold top-level navigation |
| `navigationAccept` | `navigation_accept` | `Accept` for documents and iframes | cold navigation |
| `defaultDeviceMemory` | `default_device_memory` | `navigator.deviceMemory`, `Device-Memory` hints | `navigator.deviceMemory` on the measuring Mac |
| `transportBaseMajor` | `transport_base_major` | `net::emulate` picks `wreq_util::Profile::Chrome<N>` | not measured: the recipe whose hello/frames matched |
| `requestOrders` | `request_orders` | per-request `OrigHeaderMap` in `net::send` | every battery request, merged per class |
| `accept` | `destination_accept` | `request_context` `Accept` per `Sec-Fetch-Dest` | cold subresources |
| `priority` | `destination_priority` | `request_context` `Priority` per `Sec-Fetch-Dest` | cold subresources |
| `evidence` | (not compiled) | provenance: fixture path, browser, V8, bundle hash | the run |

The following are not stored as data because they derive from `major` in code:

- the UA template (`fingerprint::default_profile`, `profile_at`)
- the GREASE brand algorithm (`fingerprint::brand_versions`, mirrored by
  `brandVersions` in identity-diff.mjs)
- the `Sec-CH-UA-*` value formats (`request_context::hint_value`)

The TLS/H2 recipe isn't stored here either. It belongs to the pinned wreq fork.

**Request classes.** `browser::request_class(method, headers)` mirrors `requestClass`
in identity-diff.mjs. It picks one of:

- `navigate`, `no-cors`, `cors-resource` (CORS script, style or font), `cors` (fetch
  or XHR), `preflight`
- the same with `-hinted` appended when any high-entropy client hint is present
- `navigate-hinted-restart`: the navigation Chrome re-sends after a Critical-CH
  response (the battery's second `critical` request); net.rs uses it only for that
  restart

Chrome orders headers differently in each class, and differently again once hints
are negotiated. Each class order is a merge of every measured request in that class,
so every sample's relative order is kept. Names keep Chrome's HTTP/1.1 spelling
(`User-Agent`, `Sec-Fetch-Site`, lowercase `sec-ch-ua`). wreq uses the spelling only
on HTTP/1.1 and lowercases it on H2. Releases measured before the battery (155 and
older) have empty `requestOrders`/`accept`/`priority` and fall back to the earlier
behaviour: the navigation order for everything, and request_context's built-in tables.

### Keeping the wire and the render tier coherent

- **Wire (no-JS tier).** `fingerprint::default_profile()` reads the default release.
  `net::build_headers` and `net::emulate` use that profile. `net::send` applies the
  class order per request. `request_context` reads `accept_for`/`priority_for`.
  `ClientHints::headers` renders the hints from the same profile.
- **Render tier.** `op_fingerprint` in `turbo-surf-render/src/runtime.rs` passes
  `defaultMajor`, `fullVersion`, `defaultUserAgent`, `architecture` and
  `platformVersion` from the same `default_profile()`. `op_browser_brands` and
  `op_browser_device_memory` read the registry. The navigator JS takes its major
  from the UA string, so `userAgentData` and `userAgent` always agree. Version
  numbers no longer appear in JS literals.
- **MCP.** `set_fingerprint` overrides go on top of these defaults. `{}` resets them.

### What the registry does not change

- **The JS engine.** The default SDK is V8 15.8.62.31-rusty. The frozen Chrome
  156 controls use V8 15.6. Native behavior, not the profile string, determines
  compatibility. `default_engine_chrome` checks the frozen engine battery and
  real WindowProxy navigation. See [§6](#6-never-fake).
- **The TLS/H2 recipe.** That is the wreq fork pinned in `rust/Cargo.toml` and
  `rust/release-deps/transport`.

## 2. The battery: what each check measures

`chrome-identity-battery.mjs` starts these loopback origins (`identity-server.mjs`).
Each TLS listener captures the exact ClientHello and taps the decrypted
client→server HTTP/2 frames before Node's own HTTP/2 server sees them.

| Label | Origin | Protocol |
| --- | --- | --- |
| A | `https://127.0.0.1:P1` | H2 (ALPN h2, http/1.1) — the battery page |
| AX | `https://localhost:P1` | same listener, a cross-site origin for CORS |
| B | `https://127.0.0.1:P2` | TLS, HTTP/1.1 only |
| C | `https://127.0.0.1:P3` | H2 — client-hint opt-in origin |
| CX | `https://localhost:P3` | H2 — Critical-CH origin |
| D | `http://127.0.0.1:P4` | plain HTTP/1.1 |
| W | `wss://127.0.0.1:P5` | TLS, HTTP/1.1 only — the page's `wss:` socket (#187) |

Ports, the per-run tier prefix (`/t/<tier>/`) and host names are labelled
(`<A>`, `<A-host>`, `/t/~/`), so two runs compare structurally. The certificate is
ephemeral. Chrome trusts it only via `--ignore-certificate-errors-spki-list=<pin>`.
turbo-surf trusts it only via `ClientHints::with_client_builder(client_builder_with_trust)`.
That flag changes trust, not identity.

### Request kinds (`requests[]`)

| Kind | What it is | Tier(s) on the native side |
| --- | --- | --- |
| `nav` | cold top-level navigation to A (sets a `Secure` first-party cookie) | nojs, render |
| `style`, `script`, `module`, `img`, `iframe`, `font-style`, `font` | subresources; the web font lives in the iframe | render |
| `fetch`, `fetch-post`, `xhr` | same-origin CORS-mode requests | render |
| `fetch-cors`, `fetch-preflight` | cross-site GET, and an `OPTIONS` + `PUT` pair with author headers | render |
| `form-post` | scripted POST submission into a named iframe | render |
| `click-nav` | trusted click → `location.assign` (user-activated, same-origin, with cookie) | render |
| `h1-nav`, `http-nav` | typed navigations to B and D (HTTP/1.1 header casing, `Host`/`Connection`) | nojs |
| `ch-accept` → `ch-sub`, `ch-next` | `Accept-CH` opt-in, then a hinted subresource and a hinted navigation | nojs + render |
| `critical` (×2) | `Accept-CH` + `Critical-CH` → Chrome restarts the request with the hint | nojs |
| `favicon` | Chrome's UI fetch of `/favicon.ico`; timing-dependent, keyed by origin | Chrome only |

For every request the fixture keeps the full header list. It records order, the
original casing, values, protocol, connection id and the HEADERS-frame stream
priority.

### Connections (`connections[]`)

Each connection records:

- the full ClientHello: ciphers, ordered extensions, groups (`X25519MLKEM768`, …),
  key-share groups, signature algorithms, ALPN, the ALPS codepoint (17613 is the
  new one, 17513 the old), certificate compression, ECH, trust anchors (51764),
  `rawBase64`
- JA3, JA3N (sorted extensions) and JA4
- for H2, the frame preamble (SETTINGS order and values, WINDOW_UPDATE, PRIORITY
  frames), pseudo-header order and the Akamai string

The diff uses the first fresh (non-PSK) connection per origin and ALPN: A over
h2, B over HTTP/1.1, and W, the battery page's `new WebSocket()` (#187). W answers
the upgrade with a 101 and a close frame and logs no request, so only its
ClientHello is compared. Chrome offers only `http/1.1` there, with no ALPS.
turbo-surf's render tier dials it without the loopback trust anchor, so its
handshake fails after the ClientHello, which is all the row reads.

### JS identity (`js`, from chrome-identity-probe.js)

- `navigator.*`: the UA family, platform, vendor, languages, memory, plugins and
  MIME types, own keys
- `userAgentData`: brands, `toJSON()`, every high-entropy hint
- `screen`
- `intl`: resolved options, `supportedValuesOf` counts, fixed formatting samples
  (ICU data)
- `engine`: the Error stack shape, `stackTraceLimit`, the V8 message wording for
  seven errors, `Function.prototype.toString` forms
- `features`: typeof for 25 recent builtins, `CSS.supports` for 20 recent CSS
  features, `window.chrome` keys, own names of eight prototypes, and the full
  `Object.getOwnPropertyNames(globalThis)` list

Page state lives under `Symbol.for(...)` keys, so the battery adds no globals.

### Reading a diff

Every delta is an object: `{ area, type, tier?, kind?, key?, header?|path?, expected, actual, class|action, gap? }`.

- `area`: `request`, `transport` or `js`.
- `type` (requests): `request-missing`, `request-extra`, `protocol`,
  `pseudo-order`, `header-order` (the relative order of the shared names
  differs), `header-missing`, `header-extra`, `header-value`, `header-casing`
  (HTTP/1.1 only), `stream-priority`.
- `type` (transport/js): `value`, or `order` for a list that has the same members
  in a different order. List deltas carry `added` and `removed`.
- **Parity mode** (`diffParity(chrome, native, {knownGaps})`) sets `class`:
  - `tell`: an unexplained difference. This fails `--check` (exit 12).
  - `environment`: depends on the measuring machine or network. That means
    `downlink`, `rtt`, `ect`, `sec-ch-viewport-width`, `hardwareConcurrency`,
    `screen.*`, the time zone and the connection type.
  - `collector`: an artifact of how Chrome was driven. CDP remote debugging makes
    `navigator.webdriver` true; turbo-surf must report `false`.
  - `known-gap`: matches a rule in `chrome-identity-known-gaps.json` (`gap` names
    it). For list deltas the rule's `allowAdded`/`allowRemoved` pin the exact
    tolerated members, so a new extra global is still a tell.
- **Version mode** (`diffVersions(old, new)`) normalizes every spelling of each
  fixture's own version first: `Chrome/{MAJOR}.0.0.0`, `{FULL}`, `{BRANDS}`,
  `{FULL_BRANDS}`, and brand arrays that follow the GREASE algorithm. What remains
  is the release delta, and each one gets an `action`:
  - `registry`: becomes data (header orders, `accept`/`priority`, `deviceMemory`)
  - `engine`: a V8/ICU/binding delta, recorded for the engine step
  - `human`: [§5](#5-handling-deltas)
  - `info`: environment, collector, favicon or stream-priority noise
- A **partial** baseline (`"partial": true`, from chrome-identity-import.mjs)
  constrains only what it recorded.

## 3. Bump procedure

Prerequisites: macOS arm64, Node 22+, `npm ci` at the root, a Rust toolchain (the
pinned 1.98.0), cmake, and the new Chrome stable installed. Run everything from the
repository root of your worktree.

```sh
# 0. Which Chrome is installed, and is it newer than the registry?
plutil -extract CFBundleShortVersionString raw "/Applications/Google Chrome.app/Contents/Info.plist"
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app" --check --offline
#    exit 10 = a newer stable exists; 0 = registry is current.

# 1. The whole flow (about 1 min warm, 4–5 min with a cold example build).
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app"
```

Step 1 does the following, in order. It is safe to re-run.

1. Reads the version from `Info.plist` (or `--version` for a bare executable).
2. Freezes the app to `.native-builds/oracles/chrome<major>-<build>.<patch>/` with
   `freeze-chrome.mjs`. A re-run reuses the copy when the source bundle hash still
   matches the provenance receipt. It refuses if the receipt doesn't match.
3. Runs the battery against the frozen executable and writes
   `fixtures/chrome-identity-<major>.json`. Re-measuring the same build first
   reports drift against the saved fixture.
4. Diffs the current default fixture against the new one (version mode) and
   collects blockers.
5. Runs the optional engine hook (see below).
6. **Stops with exit 3** if any blocker exists. The registry is not touched; read
   the printed reasons and [§5](#5-handling-deltas).
7. Derives the release entry (`measuredRelease`). It inserts or replaces the entry,
   sets `defaultMajor` to the newest measured major and writes `browser_releases.json`.
8. Builds `identity_battery` (`cargo build -p turbo-surf-mcp --example
   identity_battery`), runs the battery against turbo-surf and diffs in parity mode.
   The battery's own W row (above) compares the page's `wss:` hello. The parity also
   gets the standalone `wss:` TLS row (area `wss`, `wss-hello.mjs`): turbo-surf's
   wss ClientHello must differ from its https one exactly where Chrome's does (ALPN
   `http/1.1` only, no ALPS), and match Chrome's wss hello apart from deltas its https
   hello shares (class `oracle-https`). Step 3 records its control
   (`fixtures/wss-hello-chrome<major>.json`) from the same frozen executable;
   `--native-wss <wss_hello>` reuses a built example, `--skip-wss` skips the row.
9. Writes `TRANSPORT-<major>.json` and the two raw ClientHello `.bin` files, then
   formats the JSON with biome.
10. Prints the delta report and saves it to
    `harness/detection/artifacts/reversion-<major>-<stamp>.json` (an ignored path).
    The exit code is 12 if parity has unexplained tells.

Options:

| Option | Effect |
| --- | --- |
| `--native <path>` | Reuse a built `identity_battery`. It must already contain the new registry: build.rs re-runs on JSON changes, so rebuild after step 7. |
| `--skip-native` | Skip turbo-surf parity. |
| `--fixture-only` | Stop after step 5. |
| `--skip-engine` | Skip the engine hook. |
| `--engine-mode --resolve\|--check` | Mode passed to the engine step (default `--resolve`, read-only). |

**Engine hook (optional, marked in `engineStep`).** If
`harness/detection/engine/reversion_v8.py` exists, the tool runs `python3
reversion_v8.py --chrome-version <x> <mode>`. The script's JSON goes into
`report.engine`, and `report.engineIdentity` compares Chrome's V8 with the native
build's `v8Version`. If the script is absent, the report says `absent`. If it fails,
the report says `failed` and includes stderr. Neither case blocks the identity
bump: the engine gap stays a recorded known gap until the engine moves.

Then the human steps:

```sh
# 2. Review the data diff. Every changed field must match the report.
git diff rust/crates/turbo-surf-core/src/browser_releases.json harness/detection/TRANSPORT-*.json

# 3. Gates (see §7). The tests read the new default from the registry and fixture.
node --test harness/detection/chrome-identity.test.mjs
(cd rust && cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --check)
npx oxlint && node_modules/.bin/biome format .
npm run test:detection

# 4. Prose that names the current version (not data): README.md "Fingerprint" and
#    "set_fingerprint" sections, PARITY-GAPS.md if a gap moved. Version bumps and
#    CHANGELOG entries belong to the release integrator.

# 5. Commit: the fixture, TRANSPORT-<major>.json, the .bin files and the registry
#    together in one commit, any code or known-gap change in its own commit.
```

A new release that matches the old recipe needs no Rust edits at all. A new major
added to the registry joins the fingerprint seed pool automatically, because
`fingerprint::MAJORS` is `RELEASES.len()`. Older releases stay selectable through
`browser::release(major)`, the pool, and the render tier's
`set_fingerprint({chromeMajor, fullVersion, userAgent})`.

## 4. CI / scheduled mode (`--check`)

`--check` never writes the registry, a fixture or an oracle. It only writes a report
under the ignored `artifacts/` directory.

```sh
# Is there a newer stable? No browser launch, no build. Suitable for a cron job.
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app" --check --offline
# Full drift check: re-measures Chrome (unfrozen, read-only) and turbo-surf.
node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app" --check [--native rust/target/debug/examples/identity_battery]
```

| Exit | Meaning | Next step |
| --- | --- | --- |
| 0 | Current: no drift, no unexplained tell | — |
| 10 | A newer stable exists (new major or new build) | run §3 |
| 11 | Chrome's identity drifted from its own fixture at the same build: a field trial, profile default or OS change, or `collector-changed` (the collector's hashes differ) | re-run §3 to re-measure; review |
| 12 | turbo-surf has unexplained tells against the default fixture | read the `[tell]` lines; fix the code or document a gap |
| 2 / 1 | Usage error / crash | — |

## 5. Handling deltas

The tool's `blockers()` reasons say which case applies.

**Header order changed for a known header** (`header-order`, action `registry`).
No work is needed. The class orders and `headerOrder` are re-derived. Check that
`navigate` still contains `cookie` in Chrome's slot. `withCookieSlot` re-anchors it
after the header that preceded it in the previous release when no cookie was sent.
The battery's first-party cookie measures that slot directly for every class except
the cold navigation.

**A brand-new header** (`header-extra`, "new header X on K": stop). Nothing in
turbo-surf can emit it, so the registry can't fix it.

1. Identify the header in the Chromium source or release notes.
2. Implement it where it belongs: `request_context::RequestContext::headers` for
   fetch metadata, `ClientHints::headers`/`hint_value` for client hints, `net` for
   transport-owned headers.
3. Re-run. The class orders pick up its position automatically.

**A removed header** (`header-missing` in version mode): stop. Delete it from the
code that emits it, then re-run.

**A changed value other than Accept/Priority** (for example a new `Accept-Encoding`
token): stop. Change the code that owns it (`net::emulate` owns `accept-encoding`).

**Client hints.**

- A new hint name in Chrome's `Accept-CH` response handling shows up as
  `header-extra` on `ch-sub`/`ch-next`. Add it to `hint_value`, and to
  `HIGH_ENTROPY_HINTS` in both `browser.rs` and identity-diff.mjs if it's high
  entropy.
- A changed hint value format (for example `Sec-CH-UA-Form-Factors`) means editing
  `hint_value`.
- If the GREASE brand algorithm changes, `diffVersions` reports an error ("sec-ch-ua
  for Chrome N is …, not the brand algorithm's …"). Port the new algorithm to both
  `fingerprint::brand_versions` and `brandVersions` (identity-diff.mjs). The unit
  test checks the JS mirror against every measured fixture.

**TLS/H2 recipe** (any `transport` delta: stop, "TLS/H2 changed at …").

1. Read `fixtures/chrome-identity-<major>.json` `connections[0].hello` against the
   previous fixture. Typical changes are new extensions or codepoints (ALPS 17513 →
   17613 was one), group order, new signature algorithms, certificate compression,
   and H2 SETTINGS order or values.
2. Check whether upstream wreq-util has a newer `Chrome<N>` profile that matches. If
   it does, adopt it through your own branch of the fork pinned in `rust/Cargo.toml`
   (see `rust/release-deps/transport`). Add its arm to `net::transport_recipe` and
   set `transportBaseMajor`.
3. If no recipe can express the change, keep the closest measured recipe. Add a
   known-gap rule with the exact field and why the fork can't express it, then re-run.
   Never edit fixture bytes.

**JS identity** (`navigator.*`/`userAgentData.*` value changes: stop). These values
are code in `runtime.rs` (`__navData`). Change the code, never the fixture. A
`deviceMemory` change is data (`defaultDeviceMemory`).

**Engine, ICU, builtins, CSS features or globals** (action `engine`). The bump goes
ahead; these are recorded. Parity classifies them through the `js-engine-version`,
`css-feature-support` and `window-global-inventory` gap rules.

- When an extra or missing global appears, update the pinned `allowAdded`/
  `allowRemoved` list only if the reason still holds.
- Otherwise fix the interface (API-INVENTORY.json / issue #28 workflow).

## 6. Never fake

The registry records what a measured Chrome sends. Some things must not be
satisfied by changing strings:

- **The V8/JS-engine version.** Error message wording, builtins (`Iterator.zip`,
  `Iterator.prototype.includes`), ICU data counts and stack shapes come from the
  embedded V8. The default V8 15.8 (Chrome 158) passes the frozen Chrome 156 engine rows, so
  the old `js-engine-version` tolerance is removed. Patching messages or adding
  builtin shims would make behavior and identity disagree.
- **`CSS.supports`.** It must answer from turbo-dom's real parser. If it said `true`
  for an unsupported feature, `getComputedStyle` on the same page would contradict it.
- **Transport.** A ClientHello the fork does not really produce must never be
  claimed, and `TRANSPORT-*.json` must not be edited by hand.
- **Fixtures.** Never hand-edit `chrome-identity-*.json`. Re-measure it. Never
  relabel a capture from one browser version as another (REMEASURE-156.md
  labelling rules).
- **`navigator.webdriver`.** It stays `false`. The measured `true` is the CDP
  collector's artifact.
- **Missing behaviour.** Don't emit requests to look busy. Favicon and web-font
  gaps stay gaps until the behaviour really exists.

The Chrome156 fixture has an explicit `composite-environment-refresh` provenance
record in `fixtures/chrome-identity-156-os-refresh.json`. Five OS values and three color-scheme headers were
refreshed from the independently retained exact branded Chrome156 capture on
macOS27.3, independently confirmed with branded Chrome158: JS `platformVersion`, three request platform-version headers and the
host `osRelease`, plus the three `sec-ch-prefers-color-scheme` values. The original branded capture is retained separately. The
current fixture keeps that original capture's brands, executable/bundle hashes,
transport and all other browser values; it is not a new full branded capture.
The offline OS-refresh tests verify both source hashes, every changed field and
that incorrect Surf OS and theme values still produce tells. No classification rule changed.

`--check` also records a fresh Chrome battery immediately before and after the
native capture. `colorSchemeGate` keeps those full captures, the native artifact,
capture time windows and host/source/binary pins. A stable same-host control may
explain only the exact color-header value deltas for `ch-sub`, `ch-next` and the
origin-C favicon. Raw `parity` and `chromeDrift` deltas keep their original values
and classifications; no fixture or known-gap rule is changed. The exit gate
subtracts only these individually proven tells. Fresh Chrome disagreement with
native still fails even when native matches the frozen fixture. Missing, stale,
malformed or mismatched proof, or a color change between the two fresh controls,
fails closed. This bounds the evidence to the sampled requests; it does not
claim to monitor appearance continuously between them. Offline and skipped-native
checks cannot supply this proof.

Native evidence requires its supported `ch-sub` and `ch-next` rows. The native
origin-C favicon is optional because Surf does not fetch it yet; its missing
request remains an unchanged raw known gap. If a native favicon is present, its
color value and row identity must pass the same strict checks. Both fresh Chrome
controls still require all three color rows.

## 7. Tests, fixtures and gates

Version-agnostic tests read the expected default from the registry or its fixture:

- `harness/detection/chrome-identity.test.mjs`:
  - the registry entry equals `measuredRelease(fixture)`
  - the fixture's collector hashes match the current files
  - the GREASE mirror reproduces every fixture
  - JA4 and Akamai strings parse the same way
  - diff and known-gap classification
  - blockers, `applyRelease`, `releaseStatus`, drift, and the engine hook (with a
    fake script)
- `rust/crates/turbo-surf-core/tests/browser_registry.rs`: the UA, `sec-ch-ua`,
  full version, navigation order, Accept/Priority per destination and class orders
  come from `chrome-identity-<DEFAULT_MAJOR>.json`. Every release stays selectable
  in the seed pool.
- `rust/crates/turbo-surf-render/tests/chrome_identity.rs`: runs the same probe in
  the render tier and compares it with the fixture field by field. The machine-bound
  `architecture`/`platformVersion` come from the profile. The webdriver collector
  artifact is pinned, and `navigator.userAgentData` is checked as a real
  `NavigatorUAData` instance, `toJSON()` included.
- `rust/crates/turbo-surf-render/tests/browser_release.rs`: compares the default
  identity with the fixture, and a pinned 155 identity with the independent
  `browser-release-chrome155.json` control. This is the explicit "older release
  stays selectable" coverage.
- `turbo-surf-core/src/browser.rs` tests: the registry shape, fallbacks, and the
  per-version behaviour that really differs (153 vs 154 order, 155's image/jxl
  Accept).
- `fingerprint.rs` `brand_headers_match_the_captured_low_and_full_versions` pins
  measured brand strings per major. Add the new major's measured pair there; it is
  the one per-version literal a bump adds.

Tests that keep a version literal on purpose:

- Behaviour fixtures named `*-chrome155.json` assert the browser that produced
  them, which is provenance, not the default identity. Leave them alone unless you
  re-measure that behaviour.
- `browser-release-fixture.test.mjs` pins the historical 155 control's provenance.

Hash-pinned files: `chrome-identity-probe.js` is listed in `biome.json`
`files.ignore` and in the `VENDORED` regex of `.githooks/pre-commit`. Reformatting
it would change its hash. The JSON outputs are biome-formatted by the tool.

Gates for the bump commit (turbo-surf):

- `cd rust && cargo test --workspace`: 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo fmt --check`
- `npx oxlint`: 0 errors
- `node_modules/.bin/biome format .`: clean except the known `API-SHAPE-LAST-RUN.json`
  size notice
- `npm run test:detection`

## 8. Failure modes

| Symptom | Cause | Fix |
| --- | --- | --- |
| `TLS handshake … alert decode error` / no requests seen | A non-RSA certificate encoding that Chrome rejects | Keep `identity-server.mjs` on `rsa:2048` |
| `battery page did not finish; requests seen: …` | The page script threw before setting the done symbol, or Chrome's first-run UI | Read `pageErrors`; check the flags (`--no-first-run`) |
| `exists but does not match … move it aside to re-freeze` | `.native-builds/oracles/chrome<major>-<build>` holds a different bundle | Move it aside (never delete someone else's oracle) and re-run |
| `frozen executable reports X, not Y` | The app updated itself between detection and freeze | Re-run |
| Parity shows many `header-value … user-agent` tells | `--native` points at a binary built before the registry changed | Drop `--native` (the tool rebuilds) or rebuild |
| `orders A / B inconsistently within request class C` | Chrome orders one class two ways | Split the class in both `request_class` (Rust) and `requestClass` (JS), then re-run |
| `collector-changed` drift (exit 11) | The battery files changed since the fixture | Re-run §3 to re-measure with the new collector |
| `favicon` counts vary between runs | Chrome's favicon fetch races the next navigation | Expected; favicons are keyed by origin and are `info` in version diffs |
| `identity_battery exited …` | A render or no-JS error | The tail of stderr is in the message; `nativeRun` in the fixture shows per-step status |
| ECH extension length differs between connections | Chrome's ECH GREASE payload is randomly 186/218/250/282 bytes | Expected; normalization drops the ECH length |

## 9. Worked example: 155 → 156

This is the first run of these helpers, on 2026-10-25, on a MacBook (arm64, 128 GiB,
macOS 27.2).

The oracle was the installed stable, `156.0.8078.47` (V8 15.6.75.19, revision
`1d17a2e2`), frozen to `.native-builds/oracles/chrome156-8078.47`. Its bundle hash
was `465e3ecf…`, the same bundle the REMEASURE-156.md trial froze. Chrome for
Testing in `chromium-1248` is `156.0.8078.4`; `--check` reports it as `older`.

The 155 baseline is `fixtures/chrome-identity-155.json`. It was imported with
`node harness/detection/chrome-identity-import.mjs 155` from TRANSPORT-155.json (one
cold H2 navigation plus its raw ClientHello) and `browser-release-chrome155.json`
(UA-CH). It is partial; nothing else was measured for 155, and no Chrome 155
binary remains on this machine.

Release deltas between 155.0.8059.80 and 156.0.8078.47, after version
normalization: **0**. In detail:

- **Version tokens.** UA `Chrome/156.0.0.0` (reduced). The full version
  `156.0.8078.47` appears in `Sec-CH-UA-Full-Version(-List)`, `uaFullVersion` and
  `fullVersionList`.
- **GREASE brands.** `"Not:A-Brand";v="8", "Chromium";v="156", "Google Chrome";v="156"`
  (155 was `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"`).
  The existing seed algorithm reproduces both. Only the seed changed, not the
  algorithm.
- **Navigation header order and Accept.** Unchanged (the classic order, `image/jxl`
  Accept).
- **TLS.** The normalized ClientHello is identical. JA4 is
  `t13i1516h2_8daaf6152771_cb7bf5808d99` for Chrome 155, Chrome 156 and turbo-surf.
  Details:
  - X25519MLKEM768 first
  - ALPS 17613
  - Brotli certificate compression
  - ECH GREASE
  - the same 186-byte trust-anchor list
- **H2.** The Akamai string is `1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p`,
  and the HEADERS priority is exclusive, dependency 0, weight 256 for documents.
  This is the same for Chrome 156 and turbo-surf. The 155 capture had only Node's
  settings object; the values agree.
- **`navigator.deviceMemory`.** 32. The registry's 155 value of 16 came from an
  earlier control that can't be re-checked, so 156 records the measurement on this
  128 GiB Mac.
- **JS engine.** Not comparable with the 155 baseline (unmeasured).

Measured for the first time (new registry data for 156): seven request-class orders
(`navigate`, `navigate-hinted`, `no-cors`, `cors`, `cors-hinted`, `cors-resource`,
`preflight`), and Accept/Priority per destination. The image Accept gained
`image/jxl` and the image Priority is `i`; turbo-surf had sent the Chrome 154-era
Accept and `u=2, i`.

turbo-surf parity against the 156 fixture:

- **Before the bump** (registry 155, empty known-gap list): 170 unexplained deltas.
- **After** the registry update and three small code fixes (no client hints on CORS
  preflights, the `ect` hint, registry-driven Accept/Priority/order per request
  class): **0 tells**, 57 known-gap, 10 environment and 1 collector delta.

The 57 known-gap deltas fall under 13 rules:

| Rule | Deltas | Rule | Deltas |
| --- | --- | --- | --- |
| css-feature-support | 18 | dpr-hint | 2 |
| h2-stream-priority | 11 | author-header-position | 1 |
| user-agent-data-interface | 9 | critical-ch-retry | 1 |
| favicon | 5 | form-submission-to-frame¹ | 1 |
| js-engine-version | 3 | web-font-loading | 1 |
| h1-connection-header | 2 | window-global-inventory | 1 |
| h1-priority-header | 2 | | |

Since closed in 0.7.1: `user-agent-data-interface` (turbo-surf#164, a real
`NavigatorUAData`) and `web-font-loading` (turbo-surf#166, used faces load before
the load event, frames included, with Chrome's same-origin `Origin`).

¹ Retired in 0.7.1: native form submission into a named child frame works since
#111 (landed in #141), and the battery no longer records the `form-post` delta.

Timings: the battery takes about 12 s for Chrome and 8 s for turbo-surf. The first
full run took 52 s with a warm build. A re-run that recompiled `identity_battery`
took 2.5 min. Two consecutive re-runs gave zero same-build drift.

## 10. Re-version 156.0.8078.47 → 156.0.8078.80 (0.8.0, #154)

The 0.8.0 oracle is branded Google Chrome `156.0.8078.80` (V8 15.6.75.27), copied so it
cannot auto-update to `~/.cache/turbo-consolidation/chrome156-80/Google Chrome.app` and
frozen by `reversion-chrome.mjs` to `.native-builds/oracles/chrome156-8078.80` (bundle
`d6a91183…`). It was run with `--use-mock-keychain --password-store=basic`, localhost only.

- **Identity.** `reversion-chrome.mjs --chrome <that app> --skip-engine` re-recorded
  `fixtures/chrome-identity-156.json` and `TRANSPORT-156.json`, after the
  `identity-server.mjs` / `identity-wire.mjs` refactor changed the collector hashes.
  `browser_releases.json` now defaults to `156.0.8078.80`. The full version and the
  evidence block are the only registry changes; header orders, Accept and Priority are
  unchanged. Native parity: 38 known gaps, 11 environment, 1 collector
  (`navigator.webdriver`), 0 tells.
- **Headed controls.** The controls that need a normal headed browser were
  re-recorded on the same frozen .80, with the original window size and device pixel
  ratio: csp-report-endpoint (http and https), storage, live-text-geometry,
  native-iframe-layout and leading-space-geometry (`--force-device-scale-factor=2`,
  `headed-direct-cdp`). Their data matches the Chrome 155 / 156.0.8078.4 controls they
  replace. The only differences are the `sec-ch-ua` GREASE brand, which is version noise,
  and the order and age of Reporting-API deliveries.
- **Headless controls** stay on the Chrome for Testing headless shell `156.0.8078.47`
  (`~/.cache/turbo-consolidation/chrome156/chrome-headless-shell-mac-arm64`). The headless
  shell differs from headed Chrome:
  - no Reporting-API delivery over HTTPS
  - `requestStorageAccess` rejects
  - a different default serif font
  - device pixel ratio 1
  - headless UA-CH headers


---

## Appendix A — Engine/SDK parity setup (consolidated from CHROME-PARITY-RUNBOOK.md)

> Consolidated 2026-12-06 from the former `CHROME-PARITY-RUNBOOK.md` (originally titled for Chrome 155). Measurement provenance and version-specific controls below are preserved as recorded; use the §"Every-2-weeks reversion" quick path for the current process.


This runbook reproduces the dated Chrome 155 experimental profile. Its frozen
Google capture uses9304df9, whose native/default gates pass1,509/1,464 Rust
tests with strict checks, formatting and verified addon consumers. The later
release-dependency candidate repeats those full Rust gates against the prepared
named dependency archives. Its rebuilt native155 addon passes shim96+1 intentional
skip and E2E20 on Node20/22; full detection passes206 on Node22 and197+9
WebSocket-capability skips on Node20. These staged release checks do not replace
final registry/package consumers or a fresh Google capture. Both native Google
baselines finish initial hydration with one pump inside the unchanged budget,
then save consent, submit real forms and end429 with zero results. The two
interface-instrumented native captures still exhaust initial hydration. Both
Chrome baselines fail effective consent dismissal, so the current SERP comparison
is incomplete. The earlier546d511 Chrome baseline reached a SERP. Native clearance and full Chrome
parity remain unresolved. Keep historical checkpoints tied to their recorded
source/binary. See [PARITY-GAPS.md](./PARITY-GAPS.md),
[FINDINGS.md](./FINDINGS.md), audio [issue27](https://github.com/miaskiewicz/turbo-surf/issues/27)
and broader [issue28](https://github.com/miaskiewicz/turbo-surf/issues/28).

For the current v0.8.3 GPU implementation, default shipping features, callback
installation and fallback boundaries, read [GPU-BRIDGE.md](../../docs/GPU-BRIDGE.md).
Metal/CoreText are separate from the source-built V8 profile. Ordinary release
MCP/NAPI builds do not enable either GPU/text opt-in, and Python forwarding alone
does not install guest WebGL hooks. Keep the counts/captures below historical;
record fresh source/artifact/engine identities for a new acceptance run.

Order: environment → verified SDK → all-feature binary → localhost controls → final gates → fresh comparison → evidence
review. Run timed checks sequentially; do not overlap builds, Chrome collectors or other heavy workloads.

## Required switches at a glance

| Surface | How to enable it | How to verify it |
| --- | --- | --- |
| Default V8 158 and native WindowProxy | Use the verified published SDK setup in the root README. The `engine-155/build.py` path is historical. | Actual `--build-info` engine version and `stableWindowProxy`; `default_engine_chrome` and native ownership tests. |
| wreq/BoringSSL transport | MCP/NAPI `impersonate` feature, normally on by default; keep it explicit in parity builds. | `features.impersonate` and both transport-major fields; request/response evidence. |
| Chromium trust-anchor IDs | MCP `trust-anchors` or `turbo-surf-core/trust-anchors`. This is a compatibility alias for the transport profile. | `features.trustAnchors`; do not infer a separate implementation from the alias. |
| Real GPU and canvas text | `gpu-metal` and `coretext`, both off by default. MCP and NAPI install their compiled hooks. | Both feature booleans plus actual WebGL readback and text/pixel probes. |
| Wall-clock Window timers | Detection example installs `WindowTimerMode::RealTime` before hydration. Other Rust consumers must select it with `PageSessionOptions`. | `trace.windowTimerMode`, paired host/guest clock controls. Default crawler mode remains virtual. |
| Shared page interface tracing | The matrix automatically runs baseline and `interfaces` captures; `--interface-script` selects the shared tracer. | Coverage/skipped/dropped fields and baseline/interface differences. |
| Compiled JS source inventory | `--debugger`; `--native-cpu-profile` additionally enables native CPU/layout profiles. | Inventory acknowledgements, saved sources and profiler errors. |
| Native HTTP diagnostics | The detection example always writes its own `network.jsonl`. | Request/response records, final document status and capture completion. |
| Independent signed-out Chrome | `--chrome-backend cdp --chrome-incognito --chrome-path ...`. | Created nondefault context, empty initial cookie state and captured actual browser/V8 versions. |
| Genuine submission and bounded observation | `--require-native-form-navigation --no-form-fallback --observation-ms 2500`. | Correct focused query/trusted input, consent effects, real form commit and complete observation. |

These experimental-profile switches enable the implemented comparison surfaces; they do not close the remaining Chrome parity gaps. The
`detection_trace` example installs MCP raster/measurement/WebGL hooks through `initialize_render_hooks()`, without solver or `.env` initialization. Production `Session::new()` installs the same hooks. A custom embedder
using `turbo-surf-render` directly must install the public measurement/raster/WebGL callbacks itself; compiling a raster
feature alone does not wire those callbacks into an unrelated embedder. See
[`initialize_render_hooks`](../../rust/crates/turbo-surf-mcp/src/lib.rs) and the public setters in
[`turbo-surf-render`](../../rust/crates/turbo-surf-render/src/lib.rs).

## 1. Environment, from the repository root

The verified native profile is macOS arm64 with a real accessible Metal GPU, CoreText, Apple Command Line Tools, Python 3.12+,
Rust 1.98.0 and Node 22+. CI covers Node 20 and 22; raw CDP needs Node's native `WebSocket`, absent in Node20. Select Node22
with your installed version manager before these commands.

```sh
set -e
PARITY_ROOT="$PWD"
PARITY_NODE="$(command -v node)"
PARITY_CHROME="${TURBO_SURF_CHROME_PATH:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
PARITY_SDK="$PARITY_ROOT/.native-builds/sdk155-8059.79"
PARITY_STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
"$PARITY_NODE" -e 'if(+process.versions.node.split(".")[0]<22||typeof WebSocket!=="function")process.exit(1);console.log(process.version)'
"$PARITY_CHROME" --version
df -h "$PARITY_ROOT"
```

Check Chrome's actual reported version; a newer installed browser is a different oracle. Read the captured
`browserV8Version` as well: the product version or a configured155 identity does not prove the linked V8 version. Source/native builds and linked test
executables can consume tens of GB. There is no guaranteed free-space threshold: measure space before each build, bound jobs,
and remove only audited, consumed artifacts. Preserve SDK source, verified archive/bindings, logs, raw captures and binaries
still needed by tests.

The installed Chrome updated from155.0.8059.80 to155.0.8059.85 during October20 controls. A run spanning that update is not
a fixed-version comparison. Use an owned, version-pinned Chrome app bundle for repeatable collection, pass its executable
explicitly, and record its version/hash before and after the run. An executable copied alone is insufficient: its matching
framework/resources must remain available. Keep existing .80 controls historical; recapture rather than changing their
version fields. The native SDK remains sourced from .79 and the current native full-version identity is .80.
The verified frozen .85 capture reports V815.5.35.25; native remains15.5.35.23-rusty. These are different engine patches,
tracked in issue28, even though both report Chrome155.

```sh
parity_env() {
  env -u RUSTY_V8_ARCHIVE -u RUSTY_V8_ARCHIVE_SHA256 -u RUSTY_V8_SRC_BINDING_PATH \
    -u V8_FROM_SOURCE -u V8_FORCE_DEBUG -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS \
    -u NODE_OPTIONS -u NODE_PATH -u LIBCLANG_PATH -u GN_ARGS -u RUST_TEST_THREADS -u TZ \
    -u CARGO_TARGET_DIR -u TURBO_SURF_ENGINE -u TURBO_SURF_ENGINE_VERSION \
    -u TURBO_SURF_NAPI_PATH -u TURBO_SURF_JS_TRACE -u TURBO_SURF_JS_PROFILE \
    -u TURBO_SURF_TZ -u TURBO_SURF_EXPECTED_V8_VERSION -u TURBO_SURF_WEBGL_DEBUG \
    -u TURBO_SURF_HTTP_TRACE -u TURBO_SURF_HTTP_TRACE_BODY \
    PATH="$(dirname "$PARITY_NODE"):$PATH" RUSTUP_TOOLCHAIN=1.98.0 \
    CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 TURBO_SURF_CHROME_PATH="$PARITY_CHROME" \
    TURBO_SURF_BROWSER_CMD= TURBO_SURF_BROWSER_FETCH_CMD= python3 -c '
import os, sys
for key in tuple(os.environ):
    if key.startswith(("CARGO_PROFILE_RELEASE_", "CARGO_PROFILE_DEV_", "CARGO_PROFILE_TEST_")):
        os.environ.pop(key)
os.execvp(sys.argv[1], sys.argv[1:])
' "$@"
}
```

Production MCP `Session::new()` also loads the first readable `.env` among the working directory and three parents,
without replacing existing environment values. The current diagnostic example initializes hooks directly to avoid that
side effect. Rebuild before relying on this isolation; older binaries or custom session-based collectors can restore unset
tracing/timezone options. This optional preflight rejects conflicting settings without printing values:

```sh
python3 - <<'PY'
from pathlib import Path
for parent in [Path.cwd(), *list(Path.cwd().parents)[:3]]:
    candidate = parent / '.env'
    try:
        lines = candidate.read_text().splitlines()
    except OSError:
        continue
    keys = {line.strip().split('=', 1)[0].strip()
            for line in lines if '=' in line and not line.strip().startswith('#')}
    blocked = sorted(key for key in keys if key.startswith('TURBO_SURF_'))
    if blocked:
        raise SystemExit('Conflicting parity .env keys in ' + str(candidate) + ': ' + ', '.join(blocked))
    break
PY
```

Run `parity_env npm ci` if root development dependencies need installing. Raw CDP does not need Patchright. Optional legacy
`--chrome-backend patchright` requires `parity_env npm ci --prefix scripts/browser-sidecar`; it is an oracle backend, not
permission to acquire/import its cookies into native. Incognito verification requires `cdp`; both backends run headed.
Both collectors now honor the explicit executable path, then `TURBO_SURF_CHROME_PATH`; Patchright falls back to installed channel `chrome` when neither is set. Actual selected-browser controls remain required.

### Freeze a complete Chrome oracle before controls

```sh
PARITY_APP="$PARITY_ROOT/.native-builds/oracles/chrome-$PARITY_STAMP/Google Chrome.app"
parity_env "$PARITY_NODE" harness/detection/freeze-chrome.mjs \
  '/Applications/Google Chrome.app' "$PARITY_APP"
PARITY_CHROME="$PARITY_APP/Contents/MacOS/Google Chrome"
"$PARITY_CHROME" --version
```

The helper refuses an existing destination or a link escaping the bundle. It copies the complete app without Finder/resource
fork metadata, leaves the installed app untouched, verifies the copy's deep strict macOS signature, and requires source
before/after and copied file contents, modes and internal symlink targets to match. Its adjacent `.provenance.json` records
the full manifest. An incomplete receipt is a failed freeze. Keep macOS trust services accessible for signature verification;
a sandbox-only signature error is not evidence that Chrome's executable was modified.

Recheck the frozen bundle before and after a capture batch; do not assume an unchanged top-level executable proves unchanged
framework/resources:

```sh
parity_env "$PARITY_NODE" --input-type=module - "$PARITY_APP" <<'JS'
import { readFile } from 'node:fs/promises';
import { snapshotBundle } from './harness/detection/freeze-chrome.mjs';
const app = process.argv[2];
const receipt = JSON.parse(await readFile(`${app}.provenance.json`, 'utf8'));
const actual = await snapshotBundle(app);
if (receipt.complete !== true || actual.sha256 !== receipt.snapshot.sha256)
  throw new Error('Frozen Chrome changed or was never verified');
console.log(JSON.stringify({bundleSha256: actual.sha256, verifiedUnchanged: true}));
JS
```

## 2. Verify or bootstrap the separate native SDK

An existing prepared SDK is reverified by `engine-155/build.py`, including archive, bindings, actual engine, native
WindowProxy/module/code-generation controls and the async-admission transaction. Inspect its `provenance.json`,
`validated.json` and logs. Do not substitute an old155/154 archive or manually set a V8 version. For an existing prepared tree
needing provenance verification use:

```sh
parity_env python3 harness/detection/engine-155/prepare.py "$PARITY_SDK" --adopt
```

A prepared SDK **copied from another checkout** (for example with `cp -cR`) still holds that checkout's
generated paths: the `surf-workspace` symlink farm, `surf-workspace/sdk-release-aliases` and
`surf-workspace/rust/.cargo`. `build.py` refuses the stale links (`Unexpected workspace link`). In the copy only,
delete the symlinks under `surf-workspace` (`find "$PARITY_SDK/surf-workspace" -type l -delete`) and those two
generated directories, then run `prepare.py --adopt` and `build.py`; both regenerate them for this checkout. Keep
the copy's `surf-workspace/rust/Cargo.lock`.

For a **new empty destination**, choose a new `PARITY_SDK` path and run preparation without `--adopt`. Never run fresh
preparation over a nonempty tree:

```sh
parity_env python3 harness/detection/engine-155/prepare.py "$PARITY_SDK" \
  --profile-file harness/detection/engine-154/profiles/155-8059.79.json
```

See [native155 bootstrap](./engine-155/README.md), [shared build/cache procedure](./engine-154/README.md), and [async
admission](./engine-155/ASYNC-ADMISSION.md). Importing a separately verified source artifact requires **all three** build
options: `--archive PATH`, `--bindings PATH`, `--archive-sha256 HASH`. The helper verifies them and still runs SDK controls.
`--jobs 2` precedes `--surf`; Cargo arguments follow `--surf`. The helper owns its SDK target/private Cargo workspace and
preserves the production lock.

The shared build helper also supports the explicit `turbo-surf-deno-*` 0.x.1
registry package names and the `turbo-dom-v8` native binding used by the release
dependency preparation. It creates metadata aliases inside the private Surf
workspace (`turbo-surf-deno-core` 0.412.1, `turbo-surf-deno-v8` 0.4.1 and
`turbo-dom-v8` 150.4.0 over the SDK's `v8-exact`), preserving the verified SDK
source files, original manifests and native archive, and enables Surf's
`native-sdk-frame-read` forwarding feature. That feature also selects the SDK's v8 152.2.0 interceptor API
(setter/definer callbacks take `ReturnValue<Boolean>`, not 150.4.0's `ReturnValue<()>`; turbo-surf#126). The facade still points to that SDK's
`v8-exact`; it must not resolve the stock150 backend. Keep the generated
`sdk-release-aliases/metadata-bridge.json` with the build evidence. This
compatibility path has offline guards; a new dependency release still requires
fresh stock and native155 integration tests before claiming build support.

## 3. Build the actual browserless engine with every required bridge

```sh
PARITY_MCP_FEATURES='turbo-surf-mcp/impersonate,turbo-surf-mcp/trust-anchors,turbo-surf-mcp/gpu-metal,turbo-surf-mcp/coretext'
PARITY_ALL_FEATURES="$PARITY_MCP_FEATURES,turbo-surf-napi/gpu-metal,turbo-surf-napi/coretext"
parity_env python3 harness/detection/engine-155/build.py "$PARITY_SDK" --jobs 2 \
  --surf build --manifest-path rust/Cargo.toml --release -p turbo-surf-mcp \
  --example detection_trace --features "$PARITY_MCP_FEATURES"
PARITY_BIN="$PARITY_SDK/target/release/examples/detection_trace"
"$PARITY_BIN" --build-info
```

The six cross-crate switches cover MCP and NAPI; the CLI reports **four capability booleans**, not six capabilities:
`impersonate`, `trustAnchors`, `gpuMetal`, `coretext`. All must be `true`; `debugAssertions` must be `false` for live timing.
Expect actual native `15.5.35.23-rusty` and `stableWindowProxy: true`. The MCP session installs the compiled
GPU/text/measurement hooks; there is no additional `--gpu` switch. Compiled GPU support does not establish successful GPU
readback: inspect the shared WebGL probe pixels/metadata. Software fallback is not GPU parity proof.

The target identity is the registry default (`browser_releases.json`, now 158; see
[CHROME-REVERSION.md](./CHROME-REVERSION.md)); its upstream wreq TLS/H2 recipe is154. Record `reportedChromeMajor`, `transportChromeMajor`
and `transportBaseChromeMajor` separately. Matching pixels/headers/version strings is not complete browser parity.
Default builds link V8150; probe the selected addon after the gate below.
Standalone Python wheels also use reqwest/rustls resource loading and software
rasterization by default; workspace feature unification through MCP/NAPI does
not establish the wheel profile. Node's `process.versions.v8` and npm package
version are different identities. Keep `PARITY_BIN` pointing to the SDK155 executable.

## 4. Local controls and final gates

Deno extension source embedding is automatic in both stock and native builds;
it requires no comparison flag or environment variable. All 28 licensed
Web/WebIDL/Crypto modules are compile-time inputs taken from the Deno
distributions' `embedded_sources` tables (no vendored copy), so installed
artifacts must not read build-machine Cargo paths. `cargo test` (part of
`npm test`) checks every embedded module's SHA-256 and length against the reviewed
pins in `deno_extension_sources_tests.rs`. See the
[crate provenance](../../rust/crates/turbo-surf-render/DENO-EXTENSIONS.md).
Thirteen literal shipping MIT/notice paths are byte-preserved (`-text -whitespace`). Root tests
reproduce their old Windows CRLF drift and require complete canonical bytes
in fresh checkouts, including `rust/LICENSE` and all eight member license copies.
The unmodified notices checker also runs in controlled Windows-style checkouts;
removing only the workspace license rule must reproduce its failure. Artifact
audits still compare exact bytes; complete license text with altered line
endings is not accepted as an identical published payload.
Three authored Python paths (package module, type stub and installed smoke-test
source) use explicit `text eol=lf` rules so their artifact bytes and receipt
hashes also match canonical source on Windows. Real Git controls verify all
three with LF and CRLF attribute files and reproduce the missing-rule drift.
This check proves source reproduction, not installed runtime success. Release
artifacts must also pass actual native JavaScript smoke tests outside the build
source tree; a successful MCP initialize response alone does not exercise V8.

These first controls are localhost-only and verify consent/input/query/clock and slow-form/retry observation stages using the
explicitly selected binary:

```sh
parity_env env TURBO_SURF_DETECTION_BINARY="$PARITY_BIN" "$PARITY_NODE" --test \
  --test-concurrency=1 harness/detection/action-parity.test.mjs \
  harness/detection/native.test.mjs harness/detection/navigation-observation.test.mjs \
  harness/detection/chrome-cdp-trace.test.mjs harness/detection/collector-interruption.test.mjs
parity_env env TURBO_SURF_DETECTION_BINARY="$PARITY_BIN" TURBO_SURF_EXPECTED_V8_VERSION=15.0.245.2-rusty npm run check
parity_env "$PARITY_NODE" -e 'console.log(require("./rust/crates/turbo-surf-napi").engineVersion())'
parity_env python3 harness/detection/engine-155/build.py "$PARITY_SDK" --jobs 2 \
  --surf test --manifest-path rust/Cargo.toml --workspace --features "$PARITY_ALL_FEATURES"
parity_env python3 harness/detection/engine-155/build.py "$PARITY_SDK" --jobs 2 \
  --surf clippy --manifest-path rust/Cargo.toml --workspace --all-targets \
  --features "$PARITY_ALL_FEATURES" -- -D warnings
(cd "$PARITY_ROOT/rust" && parity_env cargo fmt --check)
```

The public TLS echo is a separate live diagnostic. Default workspace gates
record it as ignored; network errors no longer count as asserted passes. Its
request has a30-second deadline, and explicit failures remain failures. Run:

```sh
parity_env cargo test --manifest-path rust/Cargo.toml -p turbo-surf-core \
  --features impersonate --test impersonate -- --ignored \
  --exact presents_a_chrome_tls_and_http2_fingerprint --nocapture
```

For the native155 SDK, use the same test arguments after `build.py ... --surf`
instead of ordinary Cargo. The default localhost `client_hello` test still checks
actual TLS bytes. Neither control alone proves complete Chrome transport parity.

Both Chrome backends and the control suites use the explicit frozen executable.
The earlier546d511 checkpoint passes sixteen paired controls without skips, including both rootless
document cases. Full detection passes200 tests on Node22 and191 on Node20 with
nine documented browser skips, plus two Python checks each. The genuine resource
oracle retains every observed value; only collector source hashes change, with
the updated stock Rust consumer passing. The stock/native Rust workspaces pass
1,451/1,496 tests on3a77122; optimized native compile/addon consumers retain their
original4a evidence through reviewed source bridges. The later9304df9/46f4340 checkpoint passes1,464 stock/1,509 native Rust tests and206 Node22 detection controls; retain each receipt's source identity. Latest CI belongs to the
[PR checks](https://github.com/miaskiewicz/turbo-surf/pull/26/checks).

A current document may temporarily have no root or remove it itself. Both Chrome
collectors read root presence, markup and result markers atomically. Missing
roots produce empty HTML/zero results and incomplete final observation while
preserving actual loader-scoped HTTP evidence. No readiness retry, added dwell,
fake pending navigation or older-page fallback is used. Preserve the original
failed null-root capture and other dated failures in the findings.

Consent input must have an observable effect. A dispatched click alone does not
prove a save request, cookie or dismissed overlay. The earlier546d511 matrix preserves
one Chrome baseline with ineffective consent and an obscured query field;
it stops before typing. Its cause is unproved. A separate fresh Chrome baseline
saves consent and reaches nine result markers. Both native baselines save consent,
complete all six actions and navigate a real form, then receive429/zero results.
The later9304df9 matrix has two ineffective Chrome baseline consent attempts and no completed paired SERP baseline. No fresh Google comparison follows the standalone probe-selector correction. Keep failed preconditions separate from anti-bot rejection and reliability.
Native pointer input currently dispatches to the selected node at its measured center; Chrome routes the coordinates through
browser hit testing. Occlusion, clipping and `pointer-events` behavior remain tracked in issue28. Verify actual consent and
query effects rather than claiming complete pointer-routing parity from coordinates or trusted event flags alone.

If collector code changed, refresh its oracle in §6 before freezing code. Retain actual command/toolchain/source/binary
hashes, logs, failures and skips. `npm run check` includes default workspace test/strict Clippy/fmt, rebuilt stock addon,
shim/E2E and serial detection/Python checks. It does not certify the separate native155 engine or addon. Repeat the required
Node20/22 CI matrix separately; never relabel a Node20 raw-CDP skip as a pass.
Verify the actual addon loaded: a packaged `turbo-surf.<platform>.node` shadows a newly built development library. The
`engineVersion()` check distinguishes SDKs but cannot prove the addon contains current source. Retain Cargo artifact/source
hash provenance and the loaded `.node` path; on macOS ad-hoc signing changes the file hash, so compare unsigned private
copies if proving equivalence to the Cargo dylib. Likewise `--release` alone does not prove optimization level3: retain
the actual Cargo JSON artifact profile and check for profile overrides in local Cargo configuration.
The commands use the node selected by `PARITY_NODE`. For the Node20 gate, select
Node20 with your version manager and reset `PARITY_NODE="$(command -v node)"`
before repeating `npm run check`; restore Node22 and reset that variable before
running raw-CDP controls.

For native155 addon consumers, build/freeze/select the actual native library:

```sh
parity_env python3 harness/detection/engine-155/build.py "$PARITY_SDK" --jobs 2 \
  --surf build --manifest-path rust/Cargo.toml --release -p turbo-surf-napi \
  --features turbo-surf-napi/impersonate,turbo-surf-napi/gpu-metal,turbo-surf-napi/coretext,turbo-surf-core/trust-anchors
mkdir -p "$PARITY_SDK/frozen"
PARITY_ADDON="$PARITY_SDK/frozen/parity-$PARITY_STAMP.node"
test ! -e "$PARITY_ADDON" || exit 1
cp "$PARITY_SDK/target/release/libturbo_surf_napi.dylib" "$PARITY_ADDON"
codesign --force --sign - "$PARITY_ADDON"
parity_env env TURBO_SURF_NAPI_PATH="$PARITY_ADDON" "$PARITY_NODE" \
  -e 'console.log(require("./rust/crates/turbo-surf-napi").engineVersion())'
parity_env env TURBO_SURF_NAPI_PATH="$PARITY_ADDON" TURBO_SURF_EXPECTED_V8_VERSION=15.5.35.23-rusty npm run test:shim
parity_env env TURBO_SURF_NAPI_PATH="$PARITY_ADDON" npm run test:e2e
```

## 5. Fresh Google comparison and available flags

```sh
PARITY_OUT="$PARITY_ROOT/harness/detection/artifacts/chrome155-$PARITY_STAMP"
test ! -e "$PARITY_OUT" || exit 1
parity_env "$PARITY_NODE" harness/detection/run.mjs --live --binary "$PARITY_BIN" \
  --chrome-path "$PARITY_CHROME" --chrome-backend cdp --chrome-incognito \
  --repeat 2 --probes --debugger --native-cpu-profile \
  --require-native-form-navigation --no-form-fallback --observation-ms 2500 \
  --page-budget 20000 --capture-timeout 180000 --out "$PARITY_OUT"
```

Chrome gets a fresh temporary profile plus a disposable empty nondefault context; require `browserContext.nonDefaultContext`
and `createdContextVerified` in its trace. Native uses a fresh independent jar. The example does not call a sidecar, read an
ENID cache or import Chrome cookies; the wrapper also clears sidecar commands for every subprocess. Do not add cookie/profile
imports or reuse a signed-in UI session. Consent dispatch is conditional; verify its204/cookie effects before search.

**IP contamination between paired captures.** google.com rate-limits per source IP across cookie jars: an earlier Chrome SERP
for the same query taints the native half of the same paired run and every subsequent paired run from the same IP, so a native
/sorry429 inside a paired matrix does not prove a native rejection. Run **one** Chrome baseline on a fresh IP state (or cached
oracle) to validate the control, then capture native with `--repeat N` on its own — do not loop paired captures as a quick
probe. Record the Chrome baseline timestamp and IP state separately from the native captures; a paired run is only valid when
Chrome's final capture also preserves its SERP (no /sorry, no throttle). The same holds for ambient user actions in the Chrome
window during capture: any manual input into google.com from the host machine during the matrix contaminates both halves of
later pairs — avoid interacting with the live Chrome window until the run exits.

| Actual CLI option | Meaning/default |
| --- | --- |
| `--live`, `--binary`, `--out` | Explicit live opt-in, native executable, private capture directory. |
| `--url`, `--query`, `--selector` | Google homepage, `rust lang`, shared nonhidden `q` control by default. |
| `--dismiss-selector` | Google `#W0wltc`; empty string disables dismissal. |
| `--chrome-path`, `--chrome-backend`, `--chrome-incognito` | Explicit executable in both CDP and Patchright; `cdp` default; verified Incognito context requires CDP. |
| `--chrome-arg FLAG` (repeatable; also `--chrome-arg=FLAG`), env `TURBO_SURF_CHROME_ARGS` | Extra Chrome switches appended verbatim to both collectors' launch (env entries whitespace-separated, first). Only `--flag[=value]`; none by default. On macOS pass `--chrome-arg=--use-mock-keychain --chrome-arg=--password-store=basic` so Chrome never opens a keychain prompt. |
| `--repeat`, `--native-first` | 1..10 repeats; reverse Chrome/native order within each pair. |
| `--probes`, repeatable `--probe PATH` | Shared post-verdict probes and separate localhost pair; hashes retained. |
| `--debugger`, `--native-cpu-profile` | Instrumented source inventory; native CPU flag implies debugger. |
| `--wait`, `--observation-ms` | Dwell2500ms; fixed Enter window defaults to `--wait`; each0..60000. |
| `--page-budget`, `--capture-timeout` | 20000ms/180000ms; maxima120000/600000. Do not relax tests to obtain a pass. |
| `--width`, `--height`, `--tz` | 1280×800; `America/Los_Angeles`. Outer height is inner+88. |
| `--steps PATH`, `--no-interaction` | Replace steps with validated JSON; or no default interaction. |
| `--ready-selector`, `--success-selector`, `--interface-script` | Search readiness (empty for custom/no-interaction plans); organic `h3`; tracer path. |
| `--require-native-form-navigation`, `--no-form-fallback` | Require a real native form commit; prohibit serialized GET fallback. |
| `--allow-reduced` | Diagnostic exception to feature checks; unsuitable for all-feature parity claims. |

Language/locale (`en-US`, `['en-US','en']`),1920×1080 screen and scale2 are fixed runner configuration, not invented CLI
flags. Verify actual snapshot values; native languages must match its ordered HTTP profile. Extension disabling is a direct
collector JSON setting `disableExtensions: true`, not a runner CLI flag. This setting is restricted to authored localhost
controls; the collector rejects it for Google or other remote URLs. The same holds for `headless: true` (keyboard-driven
authored controls, so host keystrokes cannot reach a focused headed window; turbo-surf#51). The matrix sets native `TURBO_SURF_TZ` from `--tz`;
set it explicitly when invoking the native example directly. The detection example selects `WindowTimerMode::RealTime` before
hydration/frames/form replacements; there is no `--real-time` flag. Normal crawler constructors remain virtual. The host API's
one-shot `initial_hydration_budget_ms` can bound a redirect open without reducing later configured operation budgets. The
observation deadline starts before the last Enter, never renews per redirect or stops early on results. Actual overrun,
pending/failed navigation and incomplete snapshots remain explicit; equal configured windows do not prove equal elapsed time.
In the earlier timing-boundary capture, a20ms timer was scheduled after document startup, not immediately after Enter.
Measured startup put its deadline beyond a100ms observation window in either browser. Retain the short boundary diagnostic and use the separately declared1000ms
positive control; never force a future timer to fire or erase incomplete evidence to manufacture matching terminal pages.
For a direct collector JSON config, `readyTimeoutMs` defaults to5000 and `inputCadenceMs` to110; the matrix uses the shared
110ms minimum cadence and does not expose either as a CLI flag. Review the per-step selected value and focus, trusted
events and `interaction.typed` evidence before attributing a challenge to the engine. A completed input call with the wrong
value or BODY focus is a failed action, even if the collector reaches a final snapshot.

## 6. Profiles, genuine oracle refresh and evidence

For direct Rust/MCP embedding, the lower-level diagnostic environment variables are:

| Environment variable | Actual effect |
| --- | --- |
| `TURBO_SURF_TZ=America/Los_Angeles` | Pins the native process timezone before V8 platform initialization; set before launching the process. |
| `TURBO_SURF_HTTP_TRACE=/absolute/private/network.jsonl` | Appends application-layer HTTP diagnostics; no packet-level TLS/HTTP2 transcript. |
| `TURBO_SURF_JS_TRACE=/absolute/private/native-js` | Enables native Inspector source inventory for new page runtimes. Presence enables it; unset it to disable. |
| `TURBO_SURF_JS_PROFILE=1` | Enables native CPU/layout profiling when Inspector inventory is active. Other values do not enable it. |
| `TURBO_SURF_NAPI_PATH=/absolute/frozen/addon.node` | Selects that exact addon; otherwise the loader prefers a packaged addon, then release, then debug. |
| `TURBO_SURF_EXPECTED_V8_VERSION=15.5.35.23-rusty` | Test expectation for the shim's engine assertion; it does not select or upgrade the loaded engine. |
| `TURBO_SURF_CHROME_PATH=/absolute/Chrome` | Executable for both Chrome collectors, overridden by explicit `--chrome-path`. |
| `TURBO_SURF_DETECTION_TEST_ARTIFACTS=/absolute/private/test-captures` | Retains successful interruption-test evidence as well as failures; absent uses temporary directories and removes successful fixtures. |
| `TURBO_SURF_WEBGL_DEBUG=1` | Optional WebGL bridge diagnostics; presence enables logging. It does not enable the GPU backend. |

The example owns its HTTP/inventory/profile destinations: config `debugger` and `nativeCpuProfile` set or clear the latter
two variables, so externally setting them does not override its config. Use runner flags for the example. The SDK helper
owns `TURBO_SURF_ENGINE`, `TURBO_SURF_ENGINE_VERSION` and matching `RUSTY_V8_*` paths after verification; manually exporting
these is not an engine installation procedure. Captured-page replay and GC heap-snapshot settings are focused debugging
tools, not required parity switches; their separate procedures are in the [detection README](./README.md).

Interface wrappers change observable function identity and cover selected interfaces with explicit skip/drop limits. The
baseline still uses CDP and emulation. Inspector inventories record compiled sources; HTTP diagnostics record application
traffic. None alone proves that every JavaScript operation or every wire-level transport difference was observed.

The layout profile's `animationInspection` stage counts actual canonical lifecycle
queries. Scenes admitted by the original native resource policy should make zero
queries; layout-build/cache-hit counts alone do not measure pre-cache capture work.

`--native-cpu-profile` writes private Inspector `cpu-profile.json` and host `layout-profile.json` under native isolate
inventories, initial hydration only. Check profiler acknowledgements/errors; host spans overlap and cannot be summed. Cold
font initialization precedes guest profiling. There is no runner `--host-profile` flag; external OS sampling is a separate
diagnostic, with its own process/timing proof.

For font startup, the pinned turbo-html2pdf producer includes
[`font_startup.rs`](https://github.com/miaskiewicz/turbo-html2pdf/blob/8f0aa139490573e7ef7a27a4c392195f265f900f/crates/turbo-html2pdf-core/examples/font_startup.rs).
From that producer checkout, build with `cargo build --release -p turbo-html2pdf-core --example font_startup
--message-format=json-render-diagnostics`, then run the actual Cargo-reported executable directly in a fresh process.
On macOS, wrap the executable with `/usr/bin/time -l` to retain peak RSS without including compilation. Its directory
arguments select font files for diagnostic fingerprints; they do not change the registry's normal discovery policy.
Compare the same installed-file manifest, face count, selection/index/program hashes, metrics and glyph rows. Registry
initialization timings exclude later fingerprinting; whole-process peak RSS includes it. Process-cold initialization
does not establish cold OS disk caches or whole-browser startup performance.

For a saved profile, use `node harness/detection/cpu-profile-summary.mjs /absolute/private/cpu-profile.json`.
The helper aggregates sampled self time across recursive call stacks. It preserves Inspector script IDs and zero-based
line/column locations; resolve those against the same capture's `inventory.json`. Sample counts are not invocation counts,
and inclusive host layout stages must not be added together. URLs are omitted, but function names can contain page data:
keep this analysis private and review any later publication separately.

To isolate native homepage startup from interface-wrapper overhead, copy a capture config into a fresh private directory
and explicitly set `debugger: true`, `nativeCpuProfile: true`, `interfaces: false`, `probes: []`, `steps: []`,
`dismissSelector: ""`, `readySelector: ""`, `waitMs: 0`, `observationMs: 0` and `requireNativeFormNavigation: false`.
Keep the original `pageBudgetMs`, identity and native feature settings. Invoke the same optimized `detection_trace` executable
with that config and a fresh output directory. This is a homepage-only diagnostic with no consent or search actions;
it is not a successful Google flow or SERP acceptance measurement. Record the binary's actual build source and hash rather
than attributing a preserved executable to uncompiled checkout edits.

The October21 rebuilt diagnostic and subsequent full native gate select the same
optimized executable bytes. Its two fresh Google baselines complete homepage
hydration; the interface-instrumented passes still exhaust the original budget.
Keep those passes separate. Four current Chrome flow captures dispatch consent
clicks without a save request and stop before query input. A dispatch acknowledgement
does not prove the intended element handled the click or consent succeeded.
The two standalone Chrome probes separately fail inherited search readiness on
a blank fixture; the probe configuration repair does not change those saved failures.
The runner now clears `readySelector` for that probe-only fixture; interactive
captures retain their configured selector. Two offline runner controls per
Node20/22, full Node22 detection206+Python2 and a genuine local seven-process
matrix pass after the correction. This local control is not a new Google run.

CI disables dev/test DWARF with `CARGO_PROFILE_DEV_DEBUG=0` and
`CARGO_PROFILE_TEST_DEBUG=0` to limit accumulated artifacts. These settings do not
disable assertions or overflow checks and do not alter the release profile.
Keep native and stock debug caches sequential; remove a consumed cache only
after all of its tests, addon consumers and artifact queries have closed. Retain
the measured executables, source/archive caches and before/after proof files.

After collector/helper changes, recapture this genuine oracle **before final gates/capture**:

```sh
mkdir -p "$PARITY_ROOT/.native-builds/recovery"
PARITY_ORACLE="$PARITY_ROOT/.native-builds/recovery/resource-order-$PARITY_STAMP.json"
parity_env "$PARITY_NODE" harness/detection/resource-scan-order-chrome.mjs "$PARITY_ORACLE"
```

Review actual results/errors/version/source hashes before intentionally replacing
`harness/detection/fixtures/resource-scan-order-chrome156.json`. Once accepted:

```sh
cp "$PARITY_ORACLE" harness/detection/fixtures/resource-scan-order-chrome156.json
parity_env "$PARITY_NODE" --test harness/detection/resource-scan-order-chrome.test.mjs
parity_env cargo test --manifest-path rust/Cargo.toml -p turbo-surf-render --test resource_scan_order
```

Never edit hash fields to impersonate a recapture. Other controls have their own collectors in the [detection
README](./README.md). Recompute summaries when needed:

```sh
parity_env "$PARITY_NODE" harness/detection/compare.mjs "$PARITY_OUT/repeat-0"
parity_env "$PARITY_NODE" harness/detection/summarize-run.mjs "$PARITY_OUT" "$PARITY_OUT/summary-candidate.json"
```

Raw traces, HTML, network bodies and profiles can contain credentials: preserve them privately. `manifest.json` freezes the
binary, buildInfo, config/source hashes, order and process outcomes. `comparison.json` separates baseline/interfaces, action
completion, observer scope and failures. Public summary schema6 requires typed, measured process outcomes, real-time mode
and a complete fixed observation for native acceptance. An abort, timeout, output failure or termination signal cannot
count as success even with exit0; legacy missing process fields remain explicitly unmeasured. Publish only reviewed allowlisted evidence, update
changelog/findings/parity records, and keep deferred work linked to issues.


---

## Appendix B — Re-measuring API-INVENTORY.json (consolidated from REMEASURE-156.md)

> Consolidated 2026-12-06 from the former `REMEASURE-156.md`. The commands generalize to any release; the Chrome-156 figures are the recorded provenance of that measurement.


The browser identity (UA, client hints, header orders, TLS/H2, JS identity) is
re-versioned separately by [CHROME-REVERSION.md](./CHROME-REVERSION.md); its step 1
uses the same `freeze-chrome.mjs` oracle convention as below.

This is how to regenerate [API-INVENTORY.json](./API-INVENTORY.json) once a batch of #28
parity work has merged. Run it from the repository root, on macOS arm64 with Node 22+.
It covers the same 75 interfaces as the tracked snapshot, plus an optional expanded scope.
Everything runs on localhost: no search engine, no imported cookies.

## Which configuration to use

The tracked snapshot (2026-10-21) pairs **Chrome 155.0.8059.85 / V8 15.5.35.25** with
the **native155** engine (`15.5.35.23-rusty`, `stableWindowProxy: true`). That engine
needs a source-built SDK (`.native-builds/sdk155-8059.79`, see
[engine-155](./engine-155/README.md)). No prepared SDK exists in any checkout or worktree
on this machine. The pinned sources are still reachable, so you can rebuild it with
`engine-155/prepare.py` on a new, empty destination and then `build.py`. That means a
full V8 compile and multi-GB toolchain downloads. Once the SDK exists, use step 3b.

**When no native155 SDK is available**, use the stock build with every feature: rusty V8
`15.0.245.2-rusty`, `stableWindowProxy: false`, `impersonate`, `trustAnchors`,
`gpuMetal` and `coretext`. The 2026-10-25 trial below shows that this collector measures
no engine-dependent difference on the batch-1 head:

- The full Chrome result is byte-identical between 155.0.8059.85 and 156.0.8078.47.
- The native155 and stock150 results differ only in the ten constructors that batch-1
  changed.

That evidence covers this collector only. It is not general engine equivalence.

**Labeling rules.** `api-inventory.mjs` copies `build.engine`, `chromeVersion` and
`chromeV8Version` from the capture. Never edit these fields. Never describe a Chrome 156
capture as Chrome 155, or a stock150 capture as native155. When you promote a snapshot,
the prose in [PARITY-GAPS.md](./PARITY-GAPS.md) must state:

- the oracle change (155.0.8059.85 / V8 15.5.35.25 → 156.0.8078.47 / V8 15.6.75.19)
- the engine (stock150 or native155)
- that comparisons to the earlier snapshot cross both changes

## Commands

```sh
set -e
ROOT="$PWD"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
SCRATCH="${SCRATCH:-$ROOT/harness/detection/artifacts/inventory-$STAMP}"   # ignored
clean() { env -u TURBO_SURF_ENGINE -u TURBO_SURF_ENGINE_VERSION -u TURBO_SURF_JS_TRACE \
  -u TURBO_SURF_JS_PROFILE -u TURBO_SURF_HTTP_TRACE -u TURBO_SURF_HTTP_TRACE_BODY \
  -u TURBO_SURF_TZ -u TURBO_SURF_NAPI_PATH -u NODE_OPTIONS -u RUSTFLAGS -u CARGO_TARGET_DIR \
  -u RUSTY_V8_ARCHIVE -u RUSTY_V8_SRC_BINDING_PATH -u V8_FROM_SOURCE RUSTUP_TOOLCHAIN=1.98.0 "$@"; }

# 1. Freeze the installed Chrome (here it is under "User Apps"), then check its identity.
SRC_APP="/Applications/User Apps/Google Chrome.app"
"$SRC_APP/Contents/MacOS/Google Chrome" --version          # Google Chrome 156.0.8078.47
APP="$ROOT/.native-builds/oracles/chrome156-8078.47-$STAMP/Google Chrome.app"
node harness/detection/freeze-chrome.mjs "$SRC_APP" "$APP"
ORACLE="$APP/Contents/MacOS/Google Chrome"

# 2. Release build with all four capability features. The capture freezes its own copy.
clean CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=8 cargo build --manifest-path rust/Cargo.toml \
  --release -p turbo-surf-mcp --example detection_trace \
  --features turbo-surf-mcp/impersonate,turbo-surf-mcp/trust-anchors,turbo-surf-mcp/gpu-metal,turbo-surf-mcp/coretext
BIN="$ROOT/rust/target/release/examples/detection_trace"
"$BIN" --build-info   # all four features true, debugAssertions false; note v8Version

# 3b. (native155 only) Build the same example through the SDK instead, then use that binary:
#   python3 harness/detection/engine-155/build.py "$SDK" --jobs 2 --surf build \
#     --manifest-path rust/Cargo.toml --release -p turbo-surf-mcp --example detection_trace \
#     --features turbo-surf-mcp/impersonate,turbo-surf-mcp/trust-anchors,turbo-surf-mcp/gpu-metal,turbo-surf-mcp/coretext
#   BIN="$SDK/target/release/examples/detection_trace"   # expect 15.5.35.23-rusty, stableWindowProxy true

# 4. Paired captures. The same scope uses the unchanged 75-interface collector
#    (sha256 21d5aafb…); the expanded scope is api-shape-interfaces.js.
clean TURBO_SURF_CHROME_PATH="$ORACLE" node harness/detection/api-shape.mjs --run \
  --binary "$BIN" --out "$SCRATCH/same-scope"
clean TURBO_SURF_CHROME_PATH="$ORACLE" node harness/detection/api-shape.mjs --run \
  --binary "$BIN" --probe harness/detection/api-shape-interfaces.js --out "$SCRATCH/expanded"

# 5. Candidate inventories (written to scratch) and a same-scope diff against the tracked snapshot.
node harness/detection/api-inventory.mjs "$SCRATCH/same-scope/comparison.json" "$SCRATCH/API-INVENTORY.json"
node harness/detection/api-inventory.mjs "$SCRATCH/expanded/comparison.json" "$SCRATCH/API-INVENTORY.expanded.json"
node harness/detection/api-inventory-diff.mjs harness/detection/API-INVENTORY.json \
  "$SCRATCH/API-INVENTORY.json" > "$SCRATCH/diff.json"

# 6. Confirm the frozen oracle did not change during the batch (runbook §1 check).
# 7. Promote after review only: copy $SCRATCH/API-INVENTORY.json over the tracked file and
#    update the PARITY-GAPS "Fresh own-member inventory" prose with the labels above.
```

The raw capture directories keep a copy of the executable, both traces, network logs
and `home.html`. Keep them under the ignored `artifacts/` directory or a private
scratch path, and never commit them. The candidate inventory contains no tokens, only
descriptors and member names.

`api-inventory-diff.mjs` compares only interfaces that both snapshots measured, so a
larger scope can never count as resolved members. It also compares global, method and
contract paths only when the two collector hashes match. Its `identityChanges` field
lists every changed oracle, engine, feature, collector or binary identity.

## Trial on the batch-1 head (4270a4c, 2026-10-25)

Configuration: stock150 (`15.0.245.2-rusty`, `stableWindowProxy: false`), all four
features, binary `d0b3ab6f…`, frozen oracle Chrome 156.0.8078.47 / V8 15.6.75.19
(bundle `465e3ecf…`, still unchanged after the run). Timing:

| Step | Time |
| --- | --- |
| Release build (cold worktree target) | 191 s |
| Freeze Chrome | 15 s |
| Each paired capture | 3.5 s |
| Inventory and diff | under 1 s |

Two consecutive runs gave identical totals.

Totals across the same 75 interfaces:

| | Tracked (native155 / Chrome 155) | Trial (stock150 / Chrome 156) |
| --- | --- | --- |
| Original-four missing | 64 (29 / 29 / 4 / 2) | 35 (Document 14 / Element 15 / HTMLElement 4 / Canvas 2) |
| Expanded missing | 142 | 52 (90 resolved, 0 introduced) |
| Difference paths | 374 | 264 (110 resolved, 0 introduced, 17 key-order paths changed value) |

Resolved missing members, per interface:

| Interface | Resolved | Still missing |
| --- | --- | --- |
| Document | 15 | 14 |
| Element | 14 | 15 |
| HTMLInputElement | 16 | 6 |
| ShadowRoot | 11 | 4 |
| HTMLSelectElement | 8 | 1 (`showPicker`) |
| HTMLTextAreaElement | 8 | 1 (`createValueRange`) |
| HTMLMeterElement | 6 | 0 |
| HTMLOutputElement | 5 | 0 |
| HTMLButtonElement | 4 | 1 (`interestForElement`) |
| HTMLProgressElement | 3 | 0 |

Document also resolves 17 descriptor paths on `exitFullscreen` and the
`fullscreenElement` setter. These interfaces now report native-only extra members:

- HTMLLabelElement: 13
- HTMLSelectElement: 7
- HTMLTextAreaElement: 6

The extras are input-style reflections such as `accept`, `min`, `max` and `pattern`,
and they predate batch-1. Treat them as an open gap.

The expanded scope measures 154 interfaces, with 367 members missing on measured
interfaces. Of the newly added interfaces, these have zero missing, extra or changed
members:

- HTMLDialogElement, HTMLAllCollection, HTMLSlotElement, HTMLAudioElement
- CommandEvent, ToggleEvent and the UI/Pointer/Keyboard/Input event family
- DOMTokenList, NamedNodeMap, StyleSheetList, Permissions

Sanitizer is present but has 12 missing members. Chrome exposes the following
interfaces and native does not:

- Animation, AnimationEffect, AnimationTimeline, DocumentTimeline, KeyframeEffect,
  ViewTransition
- DataTransfer, FileList, EditContext, Selection, VisualViewport, ScreenOrientation
- StylePropertyMap, StylePropertyMapReadOnly
- History, Location, HTMLOptionsCollection


---

## Appendix C — Oracle recapture / oracle-scan workflow (consolidated from docs/ORACLE-RECAPTURE.md)

> Consolidated 2026-12-06 from the former `docs/ORACLE-RECAPTURE.md`.


The Chrome-parity oracles under `harness/detection/` are recorded captures of a real
Chrome build that the engine's behaviour is compared against. The engine's Chrome
behaviour target advances when turbo-dom bumps its bundled V8/Chrome (Chrome 158 via
turbo-dom 0.8.9 at the time of writing). An oracle pinned to an older Chrome silently
goes stale and only surfaces as a mystery assertion failure — e.g.
`trusted-types-chrome155.json` needed re-grounding to 158 for
`TrustedTypePolicy.createParserOptions`.

`harness/detection/oracle-scan.mjs` scans for those stale oracles and flags them, so a
Chrome bump produces a clear "re-record these" list instead.

## Run the scan

```sh
node harness/detection/oracle-scan.mjs
```

It prints the engine Chrome target, a per-status summary, and every actionable row.
It exits non-zero when an un-allowlisted oracle is stale. `oracle-scan.test.mjs` runs
the same scan as a gate inside `npm run test:detection` (and so `npm run check`), so a
Chrome bump that leaves oracles behind fails CI instead of passing silently.

## How it decides

- **Engine Chrome target.** Read from the newest branded OS-control capture,
  `harness/detection/fixtures/chrome-identity-<major>-branded-os-control-<date>.capture`
  (`browser.product`). Each capture is the measured ground truth for what a live
  branded Chrome exposes (see `chrome158-inventory.test.mjs`), and a new one lands when
  turbo-dom bumps Chrome, so the max major across them tracks the behaviour target
  without a hardcoded number. This is deliberately *not* the emulated-identity axis in
  `rust/crates/turbo-surf-core/src/browser_releases.json` (`defaultMajor`), which moves
  separately and lags on purpose.
- **Recorded Chrome per oracle.** Pulled from whichever form the oracle uses: a
  top-level `browser` string (`Chrome/155.0.8059.80`, `HeadlessChrome/156.0.8078.47`),
  a `browser.product` object, `browserVersion`, `chromeVersion`, `version.product`, or
  a bare `155.0.8059.40`.
- **Status.** `CURRENT` (major == target), `STALE` (major < target, not allowlisted),
  `INTENTIONALLY-FROZEN` (matches an allowlist glob), `AHEAD` (major > target), or
  `MISSING-VERSION` (identity field present but no parseable version). Only `STALE`
  fails the gate.

## The allowlist

`harness/detection/oracle-scan.allowlist.json`:

- `ignore` — globs for files that are not oracles (e.g. transient `*-LAST-RUN.json`
  dumps, the `engine-154/profiles/**` build profiles). They are skipped entirely.
- `allowlist` — globs for oracles that are intentionally frozen on an older Chrome,
  each with a `reason`. More-specific entries come first so the precise reason wins.

Today the allowlist freezes the Chrome 155 and 156 corpus (the pre-158 baseline) with
per-family reasons — e.g. the trusted-types sinks/code/lifecycle oracles are
intentionally on the frozen Chrome 156 headless shell per #154 (see
`rust/crates/turbo-surf-render/tests/trusted_types.rs`), and Chrome 156 is also
turbo-surf's current emulated-identity stable. The two Chrome 158 captures are
`CURRENT`.

`trusted-types-chrome155.json` has a dedicated entry: it is being re-grounded from the
frozen Chrome 156 headless shell to Chrome 158 in a parallel change, so it is
allowlisted to keep this scan from failing on a file another change is fixing. Remove
that entry once it lands at 158.

## When turbo-dom bumps Chrome

1. Land the new branded OS-control capture
   (`fixtures/chrome-identity-<major>-branded-os-control-<date>.capture`) — see
   [Appendix A](#appendix-a--enginesdk-parity-setup-consolidated-from-chrome-parity-runbookmd)
   for how captures are produced (SDK, all-feature builds, opt-in flags, controls
   and evidence). The scan picks the new major up automatically.
2. Run `node harness/detection/oracle-scan.mjs`. Every oracle that should track the new
   target now shows as `STALE`.
3. For each flagged oracle, either:
   - **Re-record** it against the new real Chrome (per the runbook), or
   - **Allowlist** it as intentionally frozen, adding an entry to
     `oracle-scan.allowlist.json` with a `reason` (and reference the issue that froze
     it).
4. As a previously-frozen family is re-grounded to the current target, remove its
   allowlist entry so the gate resumes enforcing currency on it.
5. Re-run until the scan is green, then `npm run test:detection`.

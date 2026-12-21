# Quality gates

CI (`.github/workflows/ci.yml`) gates line coverage and cyclomatic complexity on top of the
`lint + test` job. Run the same commands locally before pushing.

The commands describe required checks, not a completed gate for the v0.8.8
release candidate. Historical coverage and complexity measurements below apply
only to their recorded revisions.

## Local release checks

`npm ci` installs the launcher/harness development tools. `npm run check` runs
JS lint/format and `npm test`: version/single-V8 checks, Python release-helper
checks, notice/audio-source checks, Rust workspace tests, clippy with
`-- -D warnings`, `cargo fmt --check`, the addon-backed Playwright shim/e2e suites
and offline detection tests. `test:playwright` builds the release NAPI addon first
and bounds each Node suite with `timeout --signal=KILL 600`; macOS needs a
compatible `timeout` command available. Node 22 supports the detection raw-CDP
collector's native WebSocket API. Chrome remains optional development tooling.

The build-and-test gate selects an immutable snapshot of the freshly built Cargo
addon through `TURBO_SURF_NAPI_PATH`, preserving an explicit harness override.
Snapshot names hash the final signed bytes. This prevents an installed optional
platform package from shadowing the local build; production package resolution
and the bare `test:shim` / `test:e2e` missing-addon skip behavior stay unchanged.

Use an isolated `CARGO_TARGET_DIR` for concurrent work and the matching addon
output when running shim tests; do not reuse a test candidate's build directory.
Default, feature-specific and native SDK builds are distinct configurations; see
[build features](./BUILD-FEATURES.md) and the
[Chrome parity runbook](../harness/detection/CHROME-REVERSION.md).

## JavaScript host coverage

Run `npm run coverage:js` with **Node 26.11.0** and the normal Rust build toolchain.
It builds the release addon, then runs the existing complete shim/E2E and detection
commands once with `NODE_V8_COVERAGE`. Existing test deadlines and addon selection
remain in `scripts/test-playwright.mjs`. CI runs this command in the Playwright job.
A nonzero test command always fails the coverage gate, even when percentages pass.
The supervisor records TAP logs with an explicit reporter argument on each outer
Node test command, verifies all
registered Node files loaded, and binds their bytes and package selectors to the
run. It requires all three Playwright/control summaries, the detection summary
and both nonempty offline Python helper runs. Failed/cancelled/todo/empty runs and
unregistered-file fallback results fail. Only the three existing intentional skips
are accepted by exact name/reason/count: `skipped test does not run` once and
`ordinary must not run` (`excluded by focused tests`) twice. Missing optional
inputs must therefore be supplied for this complete gate; they cannot silently
skip required detection controls. CI installs the already locked Chrome/Patchright
oracle dependencies and builds the native `detection_trace` example. Relevant
environment presence and value hashes are retained without logging their values.
`scripts/run-node-tests.mjs` consumes the coverage reporter opt-in before launching
the test process. Nested test probes inherit the caller's original `NODE_OPTIONS`
and reporter behavior; the coverage gate never changes that environment variable.

`scripts/js-coverage-scope.json` records 46 product files, including `cli.js`,
`index.js`, the NAPI loader, and Playwright shim runtime and runner utilities. Existing server and fixture utilities in that inventory
remain measured. Test cases, the popup application fixture, developer harnesses
and coverage tooling are outside this product scope. Error handling, unsupported
platforms and fallback paths inside product files remain included. New tracked
runtime files cause a scope-drift error until the inventory is reviewed and updated.

All three aggregate metrics must independently meet **92.5% lines, 90% branches and
90% functions**. Floors accept numbers from 0 to 100 with at most two decimal
places. The checker converts decimal thresholds to exact integer basis points and
compares integer counts without rounding: 92.49% fails the line floor, 92.5%
passes, and 89.999% still fails either 90% floor. Zero totals, incomplete inventories, missing/malformed raw reports, changed
source hashes and failed test commands cannot pass. Unloaded files remain in the
line denominator with zero hits and also fail inventory completeness: their nested
function/branch counts cannot be inferred from V8 runtime data. Execute those
entrypoints rather than excluding them. Loaded files use Node's native V8 coverage
semantics; this measures host Node JS, not Rust or guest JS in the separate isolate.

Each run requires a new output directory (default `coverage/js`; remove an old
local output deliberately or pass another path to `node scripts/run-js-coverage.mjs`).
It retains raw V8 files, source hashes, test command exits, detailed `coverage.json`,
`lcov.info` and the exact counts/status in `gate.json`, including command log pins and completeness results. To aggregate an existing run
without repeating tests, use `npm run coverage:js:report -- /absolute/run/directory`
with `NODE_V8_COVERAGE` unset. Source bytes must still match that run. The merger
uses Node's version-pinned internal coverage API and needs no extra dependency.
`npm run test:coverage:js` exercises exact thresholds, invalid inputs, failed tests,
unloaded-entry rejection and real V8 aggregation over all 43 fixture files.
These commands define the gate; they do not assert that a current product run is green.

## Coverage

Line coverage of the Rust workspace is measured by `cargo tarpaulin` with the LLVM engine
(`rust/tarpaulin.toml`: the member crates' `src/` minus the exclusions under "Not measured", the
whole workspace's tests):

```sh
cd rust && cargo tarpaulin        # one whole-workspace run; fails below `fail-under`
```

CI shards the same measurement (one instrumented link of every test binary exhausts the ubuntu
runner): the `coverage-shard` matrix runs `python3 ../scripts/coverage-shard.py <shard>
<crates>` from `rust/` for render, mcp and core+view+page+transform, with `tarpaulin.toml`'s
settings, and the `coverage` job merges the shard reports (`scripts/merge-coverage-reports.py`:
each crate keeps its own shard's coverable lines, a line is covered when any shard hits it)
and applies the workspace `fail-under` and the per-crate floors to the merge. The render
shard is split into `render-a` and `render-b`, each passing `--chunks 4` and
`--slice 0/2` or `--slice 1/2`; their reports are unioned before the crate merge.
Each runner's first chunk keeps Tarpaulin's default clean; later chunks use
`--skip-clean` to reuse that instrumented build, while deleting profraws between
chunks. Every test process writes a profraw of all instrumented code (one unsplit run filled the
145G runner disk). The resulting chunk reports are unioned.

Then every crate must meet its own floor (`rust/coverage-floors.json`, checked by
`python3 scripts/check-coverage-floors.py rust/target/cov/report/tarpaulin-report.json
rust/coverage-floors.json`; a crate without a floor fails too). The workspace `fail-under` is
**95.0**, re-measured on 2026-12-06 on the v0.8.9 release tree (`rust/tarpaulin.toml`); the
per-crate floors are in `rust/coverage-floors.json`. The `measured` column and per-crate
narrative below are from the 2026-10-28 run (consol/cov-c4 5895357) and predate the v0.8.9
re-measurement — refresh them with a `cargo tarpaulin` pass before relying on the figures:

| crate | measured | floor |
|---|---|---|
| turbo-surf-core | 99.44 * | 99.5 |
| turbo-surf-mcp | 99.67 | 99.7 |
| turbo-surf-page | 100.00 | 100 |
| turbo-surf-render | 95.38 † | 94.0 ‡ |
| turbo-surf-transform | 100.00 | 100 |
| turbo-surf-view | 99.91 | 99.9 |

mcp was re-measured on its own (`cargo tarpaulin -p turbo-surf-mcp`, 1829/1835 lines).
Its remaining lines need the live network or a real reCAPTCHA token: the
`browserless_google_serp` entry point (fixed to www.google.com; its core
`browserless_serp` is tested on localhost) and an in-isolate `/sorry` token.

\* core was re-measured on consol/cov-c4c with its own tests only (`cargo tarpaulin` over
`turbo-surf-core`: 99.44%, 3922/3944). The workspace run adds the other crates' tests, so this
is a lower bound; the lines still missed by both runs are platform-only (`x86` on Intel
macOS), a `sh` spawn/wait failure, a brotli dictionary-attach failure, a cancellation race,
and two lines of a generic async-trait adapter that tarpaulin never attributes.

† render was re-measured on consol/cov-c4b bb1896f (with consol/cov-c4c/c4d merged) with its
own tests only (`cargo tarpaulin` over `turbo-surf-render`, the exclusions below: 95.38%,
12914/13540); the workspace run adds the other crates' tests, so this is a lower bound. A few
timing-dependent render paths move ~3-5 lines between identical runs, inside the 0.08 margin.
The remaining render lines are mostly V8 allocation/termination/teardown guards, op-argument
guards that only the bootstrap JS can reach, and the network report/redirect corners of CSP
reporting; the release target for render is ~97.5%.

‡ The render floor was set to 95.0 (from 95.3) by user decision on 2026-10-28, when PR CI moved
to ubuntu runners (macOS runners unavailable) and the Linux measurement moved against the macOS one. On 2026-11-18 the user explicitly changed the Render target to 94.0%; this is the authorized exception to the general rule against lowering floors. The workspace floor remains 93.0%, and all other crate floors are unchanged. The latest measured Render result is 26028/27804 (93.61243%), still 108 covered lines short of 94.0%; the target change does not establish a passing result.

Target: >= 99.5 per measured crate. The coverage phase raises each floor to the measured
value as tests land; never lower one to pass a change.

### Not measured

- **`turbo-surf-napi`, `turbo-surf-py`** (excluded in `rust/tarpaulin.toml` and listed under
  `excluded` in `rust/coverage-floors.json`): the Node and Python bindings. Their code runs
  only inside `node` (the Playwright shim and detection suites) and `python` (the wheel
  tests) processes, which tarpaulin does not instrument, and they have no Rust tests.
- **`turbo-surf-render/src/frame_modules.rs`**
  (`exclude-files`; `stock_engine.rs` holds its stock-SDK stand-in): compiled only
  under `cfg(turbo_surf_native_proxy)`, which `turbo-surf-render/build.rs` sets for
  `TURBO_SURF_ENGINE=154|155`. Those source-built SDK profiles require their own
  frame-module gates before acceptance. Native code-generation admission is now
  compiled and measured in the default engine.

`window_proxy.rs`, `frame_location.rs` and `frame_ancestors.rs` are compiled by the
v0.8.4 default popup engine and are included in its line coverage. Their earlier
SDK-only exclusions no longer apply. Retain the measured source and feature graph
with each report; historical measurements below do not establish coverage for the
new shared paths.

### Native-engine render coverage (manual, not in CI)

The native configuration is measured on a machine with a built engine SDK
(`harness/detection/engine-155`, macOS arm64; on a macOS 27 host build the SDK with
`SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk`, the pinned lld cannot read
the 27 SDK's `libSystem.tbd`). `build.py --surf` passes its own cargo `--config`, which
`cargo tarpaulin` rejects, and tarpaulin's source walk skips the helper workspace's symlinked
`src` directories, so the run is: `cargo tarpaulin -p turbo-surf-render --features
native-sdk-frame-read --engine llvm` from `.native-builds/sdk155/surf-workspace/rust` (with
the helper's SDK alias config as `.cargo/config.toml` and its environment:
`TURBO_SURF_ENGINE=155`, `TURBO_SURF_ENGINE_VERSION`, `RUSTY_V8_ARCHIVE`,
`RUSTY_V8_ARCHIVE_SHA256`, `RUSTY_V8_SRC_BINDING_PATH`), then `llvm-profdata merge` of its
profraws and `llvm-cov export -format=lcov` over the test binaries. Measured 2026-10-28 on
consol/cov-c4b bb1896f (LLVM line records, a finer count than tarpaulin's):

| scope | covered/lines | % | floor |
|---|---|---|---|
| render, native engine | 18839/20576 | 91.56 | 91.5 |
| native-only files (window_proxy, frame_location, frame_ancestors, code_generation, frame_modules) | 1277/1736 | 73.56 | 73.5 |

That dated native-engine measurement recorded three render failures independently
of coverage (#71); it is not the current candidate status.

## Complexity

The hosted input driver (`rust/crates/turbo-surf-render/src/host_input.js`) is
checked by the same JS limit, including its input guard, pointer routing,
keyboard defaults and step loop.

Every function's cyclomatic complexity must be <= 15: one limit for the whole repo, no
allow-list, no baseline (turbo-html2pdf's own crates stay at cc < 6).

```sh
npm run complexity:rust   # CI job `complexity / rust (cc <= 15)`
npm run complexity:js     # CI job `complexity / js (cc <= 15)`
```

- Rust: turbo-html2pdf's `cc-check` over every tracked `.rs` file (`git ls-files`; a `match`
  counts once, `if`/loops/`?`/`&&`/`||` add 1, closures are scored on their own). It is
  installed from its home, not copied here:
  `cargo install --locked --git https://github.com/miaskiewicz/turbo-html2pdf --rev
  923c89f791f3a89cb089a59626a25cef0a9cbd5f cc-check` (the rev CI pins).
- JS: oxlint's ESLint-compatible `complexity` rule over `cli.js`, `index.js` and `harness/`
  (`.oxlintrc.complexity.json`, which enables only that rule). It runs `oxlint@1.87.0`
  through npx because the `lint` script's oxlint 0.11 has no `complexity` rule.

Both jobs are **blocking**: every tracked function stays at or below cyclomatic complexity 15,
no allow-list, no file skips, no raising the limit. Any PR that introduces a function over 15
must either decompose it or back out the change.

The limit was chosen from the distribution measured when the gate landed (functions above
each threshold):

| scope | functions | > 5 | > 10 | > 15 | > 20 | > 25 | > 30 | > 40 | max |
|---|---|---|---|---|---|---|---|---|---|
| Rust, all tracked `.rs` | 6245 | 365 | 118 | 54 | 28 | 15 | 11 | 9 | 107 |
| JS, `cli.js` + `index.js` + `harness/` | 5630 | 326 | 112 | 55 | 32 | 21 | 10 | 3 | 62 |

At 15 the backlog is 109 functions (0.9% of all functions); 10 would more than double it
(230) and reach into ordinary dispatch code, while 20 would leave a 16-20 band whose branch
sets are already too large to test exhaustively. Many `harness/detection` probes and
collectors are hash-pinned by a Chrome control (for example `chrome-cdp-trace.mjs` and
`input-state.js`, checked by `resource-scan-order-chrome.test.mjs`): refactoring one
re-captures its controls in the same change.

The refactor history records the original backlog as cleared (the last entry
closed #154). Run both complexity commands against the revision under review;
that historical result does not establish the current candidate gate.


On 2026-11-18 the user explicitly replaced the Render-only 94% target with **93.7%**. This specific authorization overrides the default against lowering floors; workspace 93% and all other crate floors stay unchanged. The independently sealed Render result 26189/27939 (93.73635%) clears 93.7% without changing any report, source exclusion, eligible-line denominator or count. The earlier 94% result remains historical.

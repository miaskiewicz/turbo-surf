# Retained driver invalid selector-state guard

This review waives only the unreachable invalid-state fallback in
`selectorState` in `rust/crates/turbo-surf-mcp/src/retained_driver.js`.
Keep the defensive `TypeError`. No production code, instrumentation counter,
coverage floor, or gate is changed by this document.

## Raw measurement and disposition

The measured source is the retained-pages/native-input candidate
`6a1b465c5acd826b5fa7c07ff319fa720627f101`, with public MCP tests committed as
`2870018a95a8d7c222431d8f17b900518b6d9a9b`.
Native V8 Inspector precise coverage matched the exact complete driver source
inside 154 compiled-script records. Guest source bytes were unchanged.
The union of the candidate's existing native traces and the passing expanded
stdio suite reports these raw totals:

| Metric | Covered | Raw total | Raw coverage |
| --- | ---: | ---: | ---: |
| V8 branch ranges | 126 | 127 | 99.2125984252% |
| Lines | 203 | 204 | 99.5098039216% |
| Functions | 15 | 15 | 100% |

Report **126 covered + 1 separately waived branch range**, with zero other
unwaived gaps in this source-bound receipt. This is **not raw 100% branch
coverage**. These are native V8's observed ranges, not a static count of every
possible Boolean combination or a claim about other files or configurations.

The sole uncovered range has UTF-16 offsets `[8182, 8240)` in the exact source
below. It contains only the fallback after all four valid-state returns:

```json
{
  "startOffset": 8182,
  "endOffset": 8240,
  "count": 0,
  "source": "\n      throw new TypeError(\"Unknown selector state\");\n    "
}
```

The throw is at source line 197. The range starts on the preceding newline, so
the coverage summary reports line 196. Offsets and source bytes, not that line
number alone, identify the waived outcome. `selectorState` itself ran 108 times
across the 154 source-matched records; its function and valid-state returns
remain covered and are not waived.

## Why public MCP cannot execute this outcome

`retained_tools::wait` is the sole production constructor of `Wait::Selector`.
For `wait_for_selector`, it obtains `state` through `optional_string`, which
accepts a string or the default string `visible`. It then rejects every string
outside `attached`, `detached`, `visible`, and `hidden` before constructing the
wait value (`retained_tools.rs:390-398`). A non-string is rejected by
`optional_string` before this check. Validation therefore leaves a primitive
Rust string in exactly that four-value set.

`retained::Owner::matches_wait` passes that string through `json!(state)` into
`__tsNs.mcp.selectorState` (`retained.rs:663-667`). It performs no later state
conversion or substitution. Each allowed string returns before the fallback.
An authored selector can fail in `querySelector`; that failure also precedes
the fallback and cannot change the separately supplied primitive state string.

Authored `evaluate` source is not an alternate host entry point.
`document_reads::execute` uses `run_engine_script` only for an engine read;
authored evaluation instead compiles with its authored script origin. The
pinned binding supplies `__tsNs` as a private function parameter for engine
scripts, not a guest global (`turbo-dom-browser-env` 0.8.8,
`src/crate_surface.rs`, `run_engine_script_with`). The public test also checks
that authored `typeof __tsNs` returns `"undefined"`.
No test calls `selectorState` privately, forges `Wait`, replaces the namespace,
or edits private engine state to manufacture the waived outcome.

## Real test evidence

The checked-in tests are in
[`stdio_retained.rs`](../../rust/crates/turbo-surf-mcp/tests/stdio_retained.rs).
`stdio_retained_driver_reads_follow_live_focus_visibility_and_disabled_state`
uses the real newline JSON-RPC binary. It successfully waits for all four
allowed states on a retained page. It then calls public `wait_for_selector`
with `state: "unknown"` and asserts the exact Rust boundary error:
`state must be attached, detached, visible, or hidden`.
This proves rejection at the public boundary; it does not claim to execute the
private fallback.

Three other public stdio tests cover roles, names, native and ARIA checked
state, form ownership, hidden-handle retirement, the 1025-control snapshot
bound, and the 4097-input paint limit followed by owner recovery. All 12 tests
in the expanded stdio suite passed with localhost fixtures in 27.46 seconds:

```text
test stdio_retained_driver_large_snapshots_keep_total_and_retire_hidden_handles ... ok
test stdio_retained_driver_paint_control_limit_rejects_then_owner_recovers ... ok
test stdio_retained_driver_reads_follow_live_focus_visibility_and_disabled_state ... ok
test stdio_retained_driver_snapshots_keep_live_roles_names_checks_and_form_owners ... ok
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 27.46s
```

The test source was linked with `rustc --test` against cached dependencies and
the existing native Inspector binary; no engine crate was rebuilt for these
additional tests. Native coverage used `Profiler.startPreciseCoverage` with
`detailed: true` and `callCount: true`, enabled by the measurement-only
`script_inventory.rs` patch. The production guest JavaScript was unchanged.
Rustfmt, `git diff --check`, and direct `clippy-driver -D warnings` on the test
source passed. The full workspace gate is separate from this focused receipt.

## Source and dependency pins

Every hash is SHA-256. A changed pin requires re-review; a matching line number
or function name is insufficient.

| Reviewed source | SHA-256 |
| --- | --- |
| `rust/crates/turbo-surf-mcp/src/retained_driver.js` | `d6106c94ce30442d54514737cd91914d0a23b8ad90884e008783b7675b8f7803` |
| `rust/crates/turbo-surf-mcp/src/retained_tools.rs` | `ab3dc4c0ae44d04d0fd2ce0292b2bdb182a77b7b4534564eee1534dde1b3c71a` |
| `rust/crates/turbo-surf-mcp/src/retained.rs` | `022241d2a292e15d2eb7ad7021ad6bc3e2d330640d23cb72ea53d41a3b8fb2ca` |
| `rust/crates/turbo-surf-render/src/document_reads.rs` | `f77e30850611ea52e87f7f5e535233d8cb169f52546714ea8d943b54be6f7eba` |
| `rust/crates/turbo-surf-render/src/private_infrastructure.rs` | `a4d330400de1c4a691b426f4be6940d635085b7ccd0065fda5633809caeb16ac` |
| `rust/crates/turbo-surf-mcp/tests/stdio_retained.rs` | `500f0cf7c2becd0d8da9e4e6c14954c719a4f7c813fc6d359ba6ced890ac0c98` |
| `rust/Cargo.lock` | `832c98a5ef72f8dbb89ac468aa3cc0f3d938d460161e15f48b0581bbe5b92261` |

The lockfile pins `turbo-dom-browser-env` 0.8.8 to package checksum
`2acb475a23dabe2406faaf690ff508314dd9460ca1c6f99e11bc871d596651ce`.
The measurement uses `turbo-dom-v8` 158.0.0, V8 15.8.62.31,
Chrome revision `b601a2347f005e8bfadd32f285df97ffba5cf1bd`, and native V8 archive
SHA-256 `c0fb08bd40b347ae58583c420193c9a1ef990221c58592d53b796fd2584d1665`.

## Measurement provenance and re-review rule

The following scratch artifacts identify the raw measurement used for this
persistent review. Their paths are provenance, not a runtime dependency of the
waiver. The counts, exact outcome bytes, source pins, invariant, and test-result
excerpt above remain in this repository if the scratch directory is removed.

| Artifact | SHA-256 |
| --- | --- |
| `/tmp/turbo-surf-retained523-js-public-final/coverage-approved/summary.json` | `4e48afa19ca4a24c15119431e21491ef262aa66b7ce9ef75e7b643ec138f92ae` |
| `/tmp/turbo-surf-retained523-js-public-final/coverage-approved/manifest.json` | `5fafe73dd484b71251b31a1ab48c3ef5e4a4ae3bd9c167c2312207d80344dba1` |
| `/tmp/turbo-surf-retained523-js-public-final/tests-approved.log` | `b9454501abc4bcf066afd96900986fc69bdf0ed011941db459f67a076ff69e64` |
| `/tmp/turbo-surf-v088-extract-combined-input-coverage.py` | `58295ad1e79c64a16d70db00ed096f9436b840bcee50249df442a3325550ae3e` |
| `/tmp/turbo-surf-v088-summarize-combined-input-coverage.cjs` | `e17d66a9ee2d82e2773a92e59a1f7a49a52243225c2e6c565e2731aa4dafdebb` |

The existing candidate traces are
`/tmp/turbo-surf-6a1b465-validation/js-traces`; the additional passing-suite
traces are `/tmp/turbo-surf-retained523-js-public-final/traces-approved`.
The measurement-only instrumentation patch is
`/tmp/turbo-surf-v088-input-precise-instrumentation-pid.patch`, SHA-256
`78b6d7e08178211e4c1689862e9538276d23adebd469311a8bb30be5bf889156`.
The measured MCP binary has SHA-256
`57b07e75eab5f29b2c8a8b322d66b9d500a168f66d968f41497a7eff49adb8f8`.

This is a reviewed audit disposition, not an active compiler exclusion or an
entry registered with `apply-branch-waivers.py`, whose current consumer handles
Rust comparison outcomes. It waives one fallback only. A future JS coverage
consumer must preserve the raw 126/127 receipt, validate the pins and exact
range bytes, and reject this disposition if the range becomes covered.
A new production caller, weaker state validation, coercion after validation,
namespace exposure, changed dependency, or changed source pin invalidates the
proof and requires a fresh review and measurement.

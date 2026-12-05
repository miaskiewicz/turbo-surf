# Local history: five private defensive JavaScript outcomes

This review covers only the five remaining changed `window_location.js`
branch outcomes at candidate `6a1b465c5acd826b5fa7c07ff319fa720627f101`,
after the reentry fix in `7c3b126` and lifecycle tests in `ae178571` and
`7c3b126`. This classification does not apply retroactively to the original
candidate source. The user accepted individually proven
unreachable defensive outcomes. The companion
[`local-history-js-guards.json`](../local-history-js-guards.json) records their
exact source hash, UTF-16 ranges, raw counts, dependency hashes, configuration
and measurement artifact hashes.

These are semantic reachability waivers for authenticated production calls.
The guards remain in production. No coverage report, count, denominator, floor,
CI setting or instrumentation exclusion changes. The existing Rust waiver
adapter is not changed or used to transform this JavaScript report.

## Raw measurement

The native runtime used V8 Inspector precise coverage with call counts and
block detail. Extraction matched the entire exact production guest source,
SHA-256 `38e23199859fc29afd8b9d6c4d4475133edf3c9861fb1b75ffd0f6d230241471`,
inside each compiled bootstrap. The measurement-only Rust Inspector patch
changed no guest JavaScript bytes.

The aggregate contains only fresh passing MCP retained/frame and render history
suites from the fixed source. It contains 267 matching compiled-source records.
All seven suites pass 56 tests. Their clean input directory is
`/tmp/turbo-surf-history-final-validation/js-traces`; the aggregate is
`/tmp/turbo-surf-history-final-validation/window_location`. These local
artifact locations are supplemental; the ledger preserves their hashes and
raw reviewed observations even after temporary files are removed.

| Outcome | Raw count | Explicit zero-range observations | Enclosing function calls |
| --- | ---: | ---: | ---: |
| `historyTraverseDelta` rejects native/invalid delta, line 307 | 0 | 21 | 31 |
| `historyExportLocal` rejects native history, line 324 | 0 | 80 | 80 |
| `historyImportLocal` rejects native history, line 344 | 0 | 22 | 22 |
| `historyImportLocal` rejects malformed snapshot, line 353 | 0 | 22 | 22 |
| `traverseEntry` rejects mismatched native selection, line 778 | 0 | 3 | 27 |

A zero-range observation is an explicit zero-count Inspector range, not an
inferred execution of its enclosing line. Node's line counts and same-line
branch records are preserved separately in the ledger. The original full-file
report remains **184/239 branches**, 885/1346 lines and 91/157 functions. This is
not a claim of raw or adjusted full-file 100% coverage; unrelated pre-existing
gaps remain outside this review.

## Public admission and private ownership

`runtime.rs::ENV_BOOTSTRAP` receives the engine namespace and native core as
private embedder arguments. `__G` is that namespace, not a guest global.
`op_set_host_capabilities` retains the bootstrap's functions in the owning
context's `HostCapabilities` slot; `host_capability` reads this native slot.
Guest code cannot replace these callbacks, the captured `__document`, or the
closure-owned `entries`, `index` and `nativeHistory` variables by changing public
properties or prototypes.

Child context creation installs `FrameParent` before bootstrapping its
environment. Native history initialization calls `native_history::actual`,
which returns no top-level native owner for a `FrameParent` context. Therefore
child local history keeps `nativeHistory == false`. Top-level native history
and child local history have separate authenticated admission paths.

## HISTORY-JS-307: native history or invalid driver delta

The sole production caller of `historyTraverseDelta` is
`PageSession::begin_document_local_history`. Its public parent,
`begin_document_history`, rejects deltas outside `-1..=1` and invokes the local
helper only when the delta is nonzero. Its admitted argument is therefore
exactly `-1` or `1`.

Before invoking the callback, the helper resolves the actual document and
requires its `FrameHost` slot. This slot is installed for child frames, whose
`FrameParent` excludes native history activation. A top-level document fails
this host requirement before JavaScript is called. Thus neither disjunct that
would execute the guarded `return null` is reachable through this path.

Both valid delta directions and the separate local-history boundary fallback
remain measured; this waiver does not cover the out-of-range target check.

## HISTORY-JS-324: export called with native history

The sole caller, `frame_history::capture_local`, first requires a nonempty
`HistorySlot`. `finish_commit` installs that slot while finishing a child frame
commit. The caller resolves the callback in that same child context, with its
native `FrameParent` marker. The private closure in this context cannot have
activated top-level native history. Public root history operations use the
native ledger, not the local export callback.

Removing or navigating the frame can reject ownership or retire the operation;
it cannot turn the old closure into a top-level native-history closure.

## HISTORY-JS-344: import called with native history

`frame_history::import_local` runs from the child installation path after its
environment has been bootstrapped and before its initialization script runs.
Its callback belongs to the new child context, where `FrameParent` already
precludes native history activation. Root history restoration does not use this
child installer. Back, forward and reload restoration do not change this
ownership fact.

## HISTORY-JS-353: malformed retained local snapshot

The original candidate had a real reentrancy counterexample to its local-index
invariant. A child can create four entries, traverse to the first, then call
`history.go(3)` while its `navigate` listener calls `history.pushState`. That
listener truncates the destination. The old traversal wrote its stale index,
and subsequent `currentEntry` access threw. A standalone public-API probe
linked against the frozen original candidate library reproduces this failure;
its source, original library hash, command, failing log and receipt are bound
in the ledger's artifact hashes.

The fix checks the private destination entry identity after guest `navigate`
dispatch and uses the existing `AbortError` path if it was replaced or removed.
It rejects before `traverseEntry` writes its index. The regression covers
`History.go`, `Navigation.traverseTo` and driver traversal, followed by a real
cross-document history round trip restoring the complete remaining state.
The following argument is conditional on this fix; the original source is not
covered by this waiver.

The outer import snapshot has one production producer:
`historyExportLocal`. Export builds a new null-prototype record and private
array from its closure-owned nonempty entries. It saves an integer index in
range. Forward truncation preserves the selected row, so the exported count
cannot become zero or place the index beyond the exported array.

`capture_local` serializes this complete record into a host-owned
`CloneSnapshot`. `prepare_commit`, the retained `FrameDocument` and
`import_local` carry that exact snapshot; import deserializes it before calling
the private callback. Guest state supplied to `pushState` or `replaceState` is
nested serialized entry data, never this outer record. Guest getters, cycles
and thrown clone errors either remain nested data or reject capture before an
invalid snapshot is retained. The captured `Array.isArray` and
`Number.isInteger` functions are also immune to later guest replacement.

An absent snapshot returns in Rust before invoking import. There is no public
API for supplying a malformed outer snapshot. This waiver covers only the
combined validation failure, not deserialization errors or interrupted frame
installation.

## HISTORY-JS-778: native selection returns a different local identity

This comparison follows a successful `nativeCall(op_history_select, ...)` for
an already activated top-level native-history closure. `native_history_ops::select`
authenticates its captured document and binding. `selection` requires the actual
owned group and the requested nonzero local identity. `mutation_response`
constructs a fresh null-prototype record with an own data property `local`
containing that exact requested `u32`. Selection commits the prepared row only
after rechecking its revision and identity.

No guest callback runs between building this native success record and its
private JavaScript comparison. Guest code cannot obtain the record or replace
its `local` property. Failed selection, changed ownership, retirement and target
closure return native errors; `nativeCall` throws before this comparison.
The native operation's generic no-owner success is unavailable to this
already-activated top-level closure: child contexts never activate it, and
retirement/closure fail authentication rather than silently demote its owner.
Thus a successful return cannot contain a different identity.

## Executable corroboration and limits

The tests in `frame_history_cancellation.rs` use real native documents and
public actions. They check repeated queued traversal, deletion of a queued
forward entry, cancellation before task execution, and cancellation while a
real `navigate` listener is paused in a published dialog. They also replace a
public `AbortController.prototype.signal` getter with one that throws, verify
the rejected driver receipt, restore it, and retry successfully. Each new case
checks unchanged or correctly selected state, document generation and the live
parent. The reentry regression also verifies an aborted signal, rejected
Navigation promises or driver receipt, and valid retained snapshot restoration. Existing native history suites cover owned selection, trusted events,
canceled traversal, reload and healthy retry.

These tests support the reachable siblings; they are not the reason the five
outcomes are unreachable. Their argument follows the production admission and
ownership invariants above. Arbitrary invocation of private host callbacks,
forged native context slots, engine memory corruption, allocation failure and
unknown SDK/proxy configurations are outside this review. No test fabricates
private state or replaces a native op.

Apply the classification only while the source/range hashes, dependency hashes
and stock SDK configuration in the ledger match. A changed bound file, changed
admission path, newly guest-reachable callback or nonzero execution count
requires fresh review. Keep raw zero counts visible beside the separately
reviewed classification; do not relabel them as executed.

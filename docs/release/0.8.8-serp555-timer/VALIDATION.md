# Native peer-message timer fix, issue #555

The ready-message predicate previously inspected the whole isolate queue. A
message awaiting another Page could suppress this Page's timers, though the
selected collector could not deliver that message. The input driver then failed
with its execution-budget error. The predicate now checks the timer Document's
physical creation context.

## Red and green

On release source `6830d982`, the new
`peer_window_message_does_not_starve_root_completion_timer` test failed with
`Target expression exceeded session execution budget`. The same test passes
with this change. Its peer message stays queued until the peer is selected;
then the real message arrives. Controls prove that a self-posted message still
obeys timer order and an inbound native message still holds its own Document's
timer until delivery. A fourth test checks a real-time document evaluation.
No assertion was removed.

The native MCP stdio test also awaits a real timer while a peer message is
queued, then types `search` through `human_interact` and reads the actual value.
Its commands have a bounded 20 second budget; the isolated fixed test takes
about 5 seconds. A separate self-replenishing layout-message test passes as a
control; it is not a red-to-green result for this change.

## Measurement

The adjacent JSON preserves the native function's original LLVM regions,
source hash and raw export hash. LLVM emits **zero branch records** for this
iterator predicate and its Boolean comparison closure. Raw branch totals are
0 covered / 0 emitted; no raw 100% branch claim is made and no waiver is used.
All emitted regions in both changed functions are covered: 30 predicate calls
and 5 comparison calls. Real integration assertions cover empty, peer-only,
and matching inbound queues. The JS change passes its captured Document into
the existing native predicate; it adds no JS decision.

Measured command: `cargo llvm-cov test --branch --no-report -p turbo-surf-render
--test window_message_timer_ownership`. The test executable was then rerun into
a fresh profile directory, merged by LLVM profdata, and exported by LLVM cov.
The reviewed V8 158 simdutf SDK and the release lockfile were used unchanged.

## Production predicate machine edges

A separate PGO run instruments the unchanged production renderer and all four
real ownership tests. The compiler-generated `Iterator::any::check` calls the
exact native comparison closure, then branches on its returned Boolean. The
checked-in IR excerpt shows `br i1 %_4, label %bb2, label %bb3`: counter 1 in
`bb2` records true; counter 0 in `bb3` records false. The raw PGO counters are
**false 8 / true 1: 2/2 predicate machine outcomes, 100%**. The report retains
all related raw counters, including zero exception/FFI guard counts. It makes
no claim that every machine edge in those unrelated guards is covered.

This is source-bound machine-edge evidence. The source hash, complete emitted
IR hash, exact closure/check symbols, raw profile hash and two counter indexes
bind it to this production predicate. The real tests assert behavior for
empty, peer-only and matching queues. No release source was rewritten to
create a branch. LLVM's separate source branch report remains **0/0**.

## Checks

All 32 tests passed across `realtime_timers`, `window_message_order`,
`window_message_task_clock`, `window_message_timer_ownership` (then 3 tests),
`window_timer_clock`, and `window_timer_order`. All four final ownership tests
pass under the instrumented build. All 14 native MCP stdio tests pass together.
Localhost fixture servers need an unsandboxed test run. Both changed crates
pass clippy with all targets and `-D warnings`; the final predicate retains
the idiomatic iterator used by the earlier tested implementation. Rust
formatting and complexity checks pass.

The reported live Google process fatal is not proven by this receipt. Live
Google diagnostics, debug default-mode startup and default-mode native
interaction work are separate evidence.

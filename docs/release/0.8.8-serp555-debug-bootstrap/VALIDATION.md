# Debug MCP V8 bootstrap stack finding, issue #555

A real unoptimized MCP process can panic during ordinary JS-mode `goto` even
for a tiny localhost HTML document. The external request remains unanswered:
the main thread panics while Tokio's blocking stdin reader keeps the process
alive. This is a separate confirmed finding. It is not a capture of the exact
reported live Google fatal message; the earlier optimized Google run did not
show this panic.

## Root cause and controls

The production panic only says `Failed to parse ext:core/00_primordials.js`.
A scratch copy of the exact Deno dependency added a TryCatch diagnostic around
that compile. Its native message is `Uncaught RangeError: Maximum call stack
size exceeded`; the isolate is not terminating and can continue. The embedded
JavaScript and SDK identity were unchanged. A diagnostic V8 stack-size of
2048 KiB makes the same tiny MCP navigation succeed. Raising only the host
shell's stack limit does not fix the V8 limit.

No dependency edit or V8 flag ships. Two private synchronous factories move
navigation and render futures into boxes before their callers poll them. The
separate construction frames have returned before V8 bootstrap runs. The
original asynchronous navigation body is preserved as `fetch_into_inner`.
Navigation, cookies, response policy, snapshot and error handling stay in that
same body. The render factory awaits the same original completion routine.

## Red and green

The checked-in Rust test starts the actual MCP binary and a localhost HTTP
fixture. It selects JS mode, sends ordinary `goto` with a bounded 10 second
response deadline, and requires status 200 plus the script-mutated title
`Booted`. It then checks a live `tools/list` reply and clean stdin EOF.

The original source produces the exact native main-thread primordials panic
and fails this test in 12.74 seconds. With the two factories, unchanged
published dependencies and the reviewed V8 158 simdutf SDK, the test passes in
3.43 seconds. Original red/green logs and source/dependency hashes are adjacent.
A separate tiny `goto` then `human_interact` focus/type control also replies
successfully with the fixed debug binary.

The two new factory bodies introduce no new source decision. Their actual
navigation/render behavior is checked through the native process. The older
peer-message predicate's source and machine-edge measurements remain in its
own receipt; they are not reused as coverage for this finding.

## Checks

All 15 native stdio tests pass together with a single test thread (29.15s).
Both existing render response-metadata/policy/storage contracts pass (1.61s).
MCP clippy passes with all targets and `-D warnings`. Rust formatting and the
changed-file complexity limit of 15 pass. Localhost test execution used the
normal fixture-server permission; no external service was called.

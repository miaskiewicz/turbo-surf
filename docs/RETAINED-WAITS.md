# Retained predicate waits and initial hydration

These tools use a retained native Page (`create_page`). They accept the same
`session_name`, `target`, `frame`, `document_generation`, and `timeout_ms`
addressing as other live tools. The timeout is 1–30,000 milliseconds, defaults to
5,000, and includes time spent in the owner queue.

## Predicate wait

```json
{"tool":"wait_for_function","args":{"expr":"() => document.querySelector('#done')?.textContent === 'Ready'","timeout_ms":3000}}
```

`expr` is a JavaScript expression. A function result is invoked without arguments.
Its return value, or a non-function expression result, is awaited and converted
to a boolean. A false result schedules another poll after five milliseconds of
host time. A Promise is awaited; the Promise object is never treated as proof
that the predicate passed. The tool returns the live document snapshot once the
predicate becomes truthy.

Predicates can run more than once. Callers should use read-only expressions.
Thrown exceptions, rejected Promises, invalid JavaScript, retired frames, stale
explicit document generations, and expired budgets return an error. Dropping
the caller cancels polling. An unresolved Promise remains bounded by the same
command budget. The expression is limited to 1 MiB.

A frame argument evaluates in that physical child document. Without an explicit
frame or generation, the existing retained wait policy follows the selected
Page's current main document across navigation. An explicit frame or generation
keeps the normal native retirement/staleness checks.

## Initial hydration

`initial_hydration_status` returns the original actor-root bootstrap capture:
`timedOut`, `initialProgress` (`phase`, `completed_pumps`), and `initialError`.
These are native host diagnostics. They describe the initial capture; they do
not claim that current asynchronous app work has finished.

`continue_initial_hydration` invokes the existing authenticated native initial
continuation. It returns `{ "outcome": "reached" }`, `"host-reply"`, or
`"superseded"` as the native continuation reports. An unavailable or already
consumed continuation is an error. Continuing does not restart navigation or
replay page scripts. These two tools address only the actor root's main frame;
child frames and popup targets are rejected. A successful `set_content` on the
root retires its prior initial-content epoch, so continuing that original load
returns `superseded` even though the Window and native Document are retained.
Replacing a popup does not retire the root continuation.


### Bounded initial-load handoff

`create_page` accepts `initial_hydration_budget_ms` separately from `timeout_ms`.
The optional value is 1–`timeout_ms` milliseconds. It limits the native initial
load work; it does not shorten later commands' execution budget. Omission keeps
the existing initial allowance.

For a document with genuine unfinished load work, such as a held image response,
the native engine can return its partial document after this initial allowance.
`initial_hydration_status` then records `timedOut:true` and the reached native
phase. `continue_initial_hydration` resumes that same authenticated initial load
with the new command's budget. A `reached` outcome means the native load goal was
reached; it does not claim that every later SPA task is finished. Use a predicate
wait for an application-specific ready state.

This is a budgeted load handoff, not a debugger pause or a promise to stop at a
chosen JavaScript statement. Other live commands can advance pending work. A
load that finishes inside its allowance returns normally. The initial diagnostics
remain the original capture after continuation; the continuation outcome reports
the new result. Native continuation errors do not promise a retryable pause.

The localhost regression `bounded_initial_load_handoff_reports_pending_then_continues_the_same_mcp_page`
holds one real image response, checks the native `load-resources` phase, releases
the response, and verifies one script boot and one load event on the same target.
The targeted localhost suite validates this path; see the
[batch receipt](evidence/mcp-first3-0811.json).

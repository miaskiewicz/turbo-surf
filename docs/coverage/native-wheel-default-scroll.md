# WHEEL-SCROLL-VIEW-NONE: the wheel default-scroll layout guard

Only the `None` outcome of

```rust
let Some(current) = scroll_view(scope, receiver)? else {
    return wheel_result(scope, receiver, &[], false);
};
```

in `live_layout_backend.rs::wheel_scroll` is unreachable through
`op_live_wheel_scroll` on the pinned candidate. The `Some` outcome is reachable
and remains measured (every `native_wheel` scroll assertion exercises it). Keep
the guard. This proof does not waive the complete statement, the function, or the
file, and it does not touch the `?` error outcome (which forwards a genuine
capture error).

## The op is only reached for a laid-out, connected hit element

`op_live_wheel_scroll` has exactly one caller: the embedder wheel driver in
`host_input.js`. A wheel command routes through `pagePointer("wheel", …)` →
`wheelPointer` → `wheelAction`. `wheelAction`:

1. resolves `hit` from `localHit(point)`, i.e. `ops.op_live_elements_at_point`,
   which returns an element only when the native layout placed it at the cursor;
2. dispatches the trusted `WheelEvent`;
3. before calling the op, returns early unless the dispatch was not canceled
   **and** `apply(connected, hit, [])` is still true.

So the receiver handed to `op_live_wheel_scroll` is always an element that the
native layout hit-tested this frame and that is still connected to its active,
browsing document. A frame under the cursor is handled by `wheelPointer`
descending into that frame's own driver (`op_host_child_pointer`), so the op is
invoked in the realm that owns the element, never cross-realm.

## Every `scroll_view(...) == None` condition is excluded here

`scroll_view` → `scroll_view_with_query` returns `None` only in these states, each
impossible for the element above:

- **No captured viewport slot** (`get_slot::<Viewport>().is_none()`): a realm
  that is still running trusted bootstrap. The wheel driver installs and runs only
  after the full window environment and geometry capability are installed, and the
  op runs in the hit element's own realm, which therefore has its viewport slot.
- **`!input.connected`**: `wheelAction` re-checks `connected(hit)` after listeners
  and returns before the op when it is false. A handler that detaches the target
  ends the default action in the driver (covered by
  `a_handler_that_detaches_the_target_commits_no_scroll`).
- **`!input.browsing_context`**: the element is in the active document that just
  dispatched a trusted wheel; a non-browsing document never reaches trusted input
  dispatch.
- **`VIEWPORT_PENDING`** from `viewport(...)`: again a mid-bootstrap realm, excluded
  as above.
- **`view.omitted.contains(&id)`**: an element with no layout box. A hit-tested
  element returned by `op_live_elements_at_point` has a placed box and is not
  omitted.

Fabricating a `None` by calling `op_live_wheel_scroll` directly on a
non-laid-out or detached receiver would bypass the only real producer (the driver)
and would not establish public wheel behavior.

## The guard is honest, not a no-op

`wheel_result(scope, receiver, &[], false)` is kept so that, should a future caller
ever reach the op with an unlayable document, the wheel commits no offsets rather
than guessing from a stale plan — the same defensive handling the canonical
programmatic `scroll` uses for its own `scroll_view(...) == None` case. It is not a
silent success: nothing is scrolled and no scroll event is scheduled.

## Source-bound evidence

`native-wheel-default-scroll-waivers.json` pins the exact source SHA-256 of
`live_layout_backend.rs`, the function, the statement span, the stripped
condition, the `None` outcome, the measured build configuration, and the surf
source files that establish unreachability (`host_input.js`, `live_layout_dom.rs`,
`Cargo.lock`). Line-level non-execution of the `None` branch body was measured with
`cargo tarpaulin --engine llvm --test native_wheel` (report pinned by SHA-256 in
the receipt): the `native_wheel` suite reaches `wheel_scroll` 107/108 lines, the
single gap being this `None` return body. The formal LLVM branch-outcome counts
and the merge into the strict combined ledger
(`defensive-branch-waivers.json`) are produced by the coverage phase against the
final combined candidate (`finalCombinedMeasurementRequired`); this receipt is the
reviewed source proof pinned for that step. Re-review on any change to the driver
call site, the `scroll_view` capture gates, or the pinned configuration.

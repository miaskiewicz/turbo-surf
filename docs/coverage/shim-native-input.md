# Shim native-input binding coverage (#538)

This records how the NAPI native-input binding
(`rust/crates/turbo-surf-napi/src/session.rs`) and the Playwright-shim adapter
(`rust/playwright-shim/index.mjs`) added for #538 are covered, and the one Rust
region whose execution is measured by the shim integration suite rather than by
`cargo tarpaulin`.

## JS shim adapter — covered by the shim test suite

Every new/changed branch in `rust/playwright-shim/index.mjs` is exercised by the
offline shim tests (run through the real built addon):

- `makeMouse` move/down/up/click/dblclick/wheel, `nativeButton` (left/middle/right),
  the `steps`/`clickCount`/`delay` option defaults, and the not-live no-op guard —
  `native-trusted-input.test.mjs` and `input-hardware.test.mjs` (#440/#441 chords,
  counts, wheel).
- `Page._mouseInput` / `_nativeDrag` / `_reconcileHover` session-null guards and
  live paths, and `_nativeDragByIndex` stamp/clean-up (its `NO_MATCH` guard reached
  by a direct out-of-range index call) — `native-trusted-input.test.mjs`.
- `Locator.hover` live/not-live, frame fallback, hidden-target throw, and the
  `position` option — `native-trusted-input.test.mjs` and `eval-input.test.mjs`.
- `Locator.dragTo` live/not-live, the same-document/frame rejection, the
  no-match throw, and the native HTML5 drag payload path —
  `native-trusted-input.test.mjs` and `input-hardware.test.mjs`.

## Rust binding — tarpaulin vs. the real addon

`cargo tarpaulin` measures only code run by `cargo test`. The Playwright shim loads
the **built addon** in Node, and (per the v0.8.8 native-mouse plan) "Node profiles
do not measure Rust", so tarpaulin cannot observe the addon-backed execution of the
actor-thread arms of `TargetWorker::native_input`.

Covered by `cargo test` (module `native_input_tests` in `session.rs`):

- `mouse_request` / `drag_request` — valid and malformed-JSON outcomes, and the
  `live_mouse_input` / `live_drag` entry points (Ok and Err).
- `LiveNativeInputTask::compute` — the unknown-session dispatch error and the
  already-dispatched (`request == None`) guard.
- `TargetWorker::native_input` — the `LiveTarget::LegacyRoot` rejection arm (the
  `with_auxiliary` error path) for all three `NativeInput` variants.

Measured only through the shim integration suite (the real addon, an auxiliary
`PageSession` live session that `cargo test` in this crate does not set up):

- The `with_auxiliary` **Ok** closure in `native_input`: the `documents(..)` lookup
  and the `NativeInput::Mouse` / `Drag` / `ReconcileHover` match arms.
  - `Mouse` arm: every `page.mouse.*` test (e.g. `input-hardware.test.mjs`
    #440/#441, `native-trusted-input.test.mjs` steps/wheel/hover-move).
  - `Drag` arm: `input-hardware.test.mjs` (#471, native lifecycle) and
    `native-trusted-input.test.mjs` (`page.dragAndDrop`).
  - `ReconcileHover` arm: `native-trusted-input.test.mjs` reconcile receipt.

This is not a lowered floor or a compiler exclusion: the `turbo-surf-napi` binding
crate is already excluded from the workspace per-crate coverage floors
(`rust/coverage-floors.json`), and these arms are genuinely executed — just by the
addon-backed shim suite, which is the binding's integration gate
(`npm run test:playwright`), not by `cargo tarpaulin`. No guard was removed and no
arm is unreachable.

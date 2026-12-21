# Trusted single-tap decision (#573)

Surf uses the native single-contact touch device shipped in the published
Turbo-DOM 0.8.11 browser environment. `page.touchscreen.tap(x, y)` calls the
NAPI `liveTouchTap` actor operation, then refreshes the page. It does not build
an untrusted guest `TouchEvent` sequence. A separately constructed or dispatched
page `TouchEvent` remains untrusted.

Coordinates are top-level viewport CSS pixels, including fractional points.
The native owner resolves child-frame client coordinates and current page scroll.
A normal enabled tap emits trusted `pointerdown`, `touchstart`, `pointerup`,
`touchend`, then compatibility `mousedown`, `mouseup`, `click`; compatibility
mouse detail is 1. Native focus and user activation apply. Preventing the default
of `touchstart` suppresses compatibility mouse events, and a later valid tap can
proceed. Disabled controls receive touch/pointer contacts without mouse activation.
Inert content, modal and popover policy stay with the native device.

This resolves the old ticket's native-device decision for **single taps**.
It does not add multi-contact, pan, pinch or device-emulation APIs. Initial
shadow-tree hit targets reject explicitly. Detached/stale document handles and
missing hits reject through the native owner. The closed-page shim retains its
existing no-op behavior; a retired NAPI session address rejects.

## Acceptance to run on the exact release source

The implementation predates this closeout. Existing earlier receipts keep their
original producer hashes; they are not re-labeled as published-source proof.
The following targeted gates must pass on the final published-crate build before
closing #573. This guide alone is not a fresh pass receipt.

| Gate | Actual behavior checked |
| --- | --- |
| `rust/crates/turbo-surf-render/tests/trusted_touch.rs` (13 tests) | Trusted sequence/focus/activation; synthetic control; cancelled compatibility; disabled controls; child coordinates and retired document; hostile focus/hit/constructor overrides; current scroll; inert/rehit; handler disabling; modal/popover rules; four bootstrap cases. |
| `rust/playwright-shim/trusted-touch-closeout.test.mjs` (4 tests) | Real shim and NAPI sequence/detail/touch lists; fractional points; focus/activation; hostile overrides; invalid-point rejection; cancelled then healthy tap; disabled/inert handling; frame/client/page coordinates; retired session rejection and page cleanup. |
| `touchscreen-routing.test.mjs` and `host-touch-routing.test.mjs` | Small source-fragment unit controls for host routing and validation. These mock controls do not replace the native gates. |

The addon gate requires a fresh absolute `.node` path and SHA256. Missing,
mis-hashed, unloadable or wrong-version addons fail; these tests never skip.
The parent build receipt must also bind the addon to the exact source/lockfile;
Surf's version string alone does not establish its provenance.

```sh
cargo test --manifest-path rust/Cargo.toml --locked --offline --jobs 2 \
  -p turbo-surf-render --test trusted_touch -- --test-threads=1
TURBO_SURF_NAPI_PATH=/absolute/path/fresh.node \
TURBO_SURF_NAPI_SHA256=<signed-addon-sha256> \
  node --test rust/playwright-shim/trusted-touch-closeout.test.mjs
node --test rust/playwright-shim/touchscreen-routing.test.mjs \
  rust/playwright-shim/host-touch-routing.test.mjs
```

No new producer API or V8 fork is needed. This is acceptance and decision closeout,
not new implementation credit or complete Touch Events/browser parity.

Current published-source results are recorded in [the scoped release receipt](evidence/mcp-init-touch-dialog-0811.json).

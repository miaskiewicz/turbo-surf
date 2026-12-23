# Published layout integration

Surf 0.8.11 consumes the published Turbo-DOM 0.8.11 layout and raster crates.
The scoped native-addon and Playwright-shim controls verify live geometry for
supported transformed fixed containing blocks (#635) and logical CSS dimensions,
insets and cascade winners (#636). No Surf or producer layout implementation was
changed for these controls.

## Supported controls

The fixed-owner controls check the original translated-parent reduction, a pinned
font control, scale, nearest nested transformed owner, warm style mutation,
scrolling, clipping and point-specific hit ownership. Unrelated nodes remain
readable. Unsupported perspective owners retain the explicit containing-block
error. The original unpinned text has height18.5 in Surf versus18 in Chrome; the
16px/18px Arial control matches exactly. No general font or transform parity is
claimed.

Logical CSS controls check the original four rectangles, actual52px image and22px
SVG pixel boundaries, declaration order, importance, specificity, inline versus
stylesheet declarations, min/max sizes, RTL, supported vertical writing and warm
style/direction/writing-mode mutation. Both static addon screenshot entry points
and shim screenshots are tested. These repeatable controls establish the logical
CSS fix tracked by #636. The original small Google doodle capture is unavailable;
the red-image control proves CSS sizing, not a replay of that historical asset.

The independent local Chrome control uses the same fixture HTML, viewport400×220,
DPR1 and pinned browser156.0.8078.4 through `scripts/agent/oracle.sh`. Historical
upstream Chrome158 controls are source references, not the browser executed here.
All23 checked Chrome states pass; all46 scoped Node tests pass without skips.

## Deferred fixed-owner paint

Static raster currently misplaces a fixed child under a translated positioned
ancestor even though its live rectangle is correct. Expected red bounds are
x55..74/y57..66; both addon static screenshot entry points paint x15..34/y27..36.
Original and live-captured HTML reproduce the same error. The initial10 failed
paint tests and their sources are retained in local evidence.

Producer ownership is tracked by [Turbo-DOM #693](https://github.com/miaskiewicz/turbo-dom/issues/693).
Downstream acceptance is deferred to [Surf #639](https://github.com/miaskiewicz/turbo-surf/issues/639)
in v0.9.0 at the user's request. Surf does not rewrite HTML, guess offsets or
claim those pixels are fixed. Broader unsupported producer profiles remain
separate from #635's bounded geometry integration.

## Google retest and limits

A fresh anonymous Google homepage response was captured on2026-12-22. The exact
239086-byte HTML payload was replayed offline in native Surf and Chrome with the
same viewport, DPR, dark media setting and response CSP. Scripts and remote
resources were disabled equally. All23 body/SVG/image geometry reads completed
without the former fixed-containing-block error in both engines; screenshots were
saved. This is a bounded server-HTML retest, not a claim about every hydrated or
personalized Google variant or screenshot parity. The old December11 capture was
not found. The fresh variant contains no `.Y2pIgc` doodle or `svg.Df6e2` gear nodes;
it cannot supply historical doodle pixels. At the user's direction, the lost
historical replay is recorded as an evidence limit rather than a functional
blocker for the reproducible logical CSS fix.

## Reproduce

Build the locked addon in the checkout's owned target. Copy and sign the resulting
library as a `.node` addon. Set `TURBO_SURF_NAPI_PATH` to its absolute path and
`TURBO_SURF_NAPI_SHA256` to its actual SHA256; the helper rejects wrong identities.

```sh
node --test --test-concurrency=1 \
  harness/detection/layout-0811-fixtures.test.mjs \
  harness/detection/fixed-containing-0811.test.mjs \
  harness/detection/logical-layout-0811.test.mjs \
  rust/playwright-shim/fixed-containing-0811.test.mjs \
  rust/playwright-shim/logical-layout-0811.test.mjs
```

For the independent offline control, set `PLAYWRIGHT_CORE` to the installed
absolute package path and `TURBO_CHROME_HEADLESS` to the recorded browser binary,
then run `node harness/detection/layout-0811-chrome-control.mjs`.
Authored fixture helpers have100% scoped unit line/branch/function coverage.
This is not a full-repository coverage or performance result. Floors and
exclusions are unchanged. Source/artifact hashes and limits are recorded in
[evidence](evidence/layout-0811-integration.json).

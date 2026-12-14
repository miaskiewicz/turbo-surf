# Flux homepage layout investigation — 2026-11-18

The fresh turbo-surf screenshot reproduces the supplied 1440×11582 attachment's
layout. Real Chromium 159.0.8154.6, at the same 1440×1000 viewport and device scale
1, produces a 1440×10870 full-page screenshot. These live captures have different
animation/hydration states; their top-aligned, white-padded pixel difference is
40.96%, a symptom rather than a reliable isolated regression metric.

The useful regression evidence is the **24 offline comparisons** in
`observed-2026-11-18.json`: eight component snapshots/reductions at three widths.
`chromium-reference.json` preserves the independent browser geometry. The exact
loaded 0.8.4 addon and Cargo.lock are hashed in the evidence. The lockfile resolves
turbo-dom-layout 0.8.4 from the registry; a neighboring checkout is a source pointer,
not proof of the loaded binary's source commit.

## Priority 1: MUI calculated widths

The deployed feature/product cards use this author width, with a different item
column count at each breakpoint:

```css
width: calc(100% * 4 / var(--Grid-parent-columns)
  - (var(--Grid-parent-columns) - 4)
  * (var(--Grid-parent-columnSpacing) / var(--Grid-parent-columns)));
```

The isolated `mui-width-expression` fixture expects three 362.65625px-wide items
in a 1152px container with 32px column gaps. Native live layout instead gives the
empty-content reductions 104px item widths. Real text changes the fallback's
content sizes, explaining why reproductions need both the reduction and the
actual component markup.

**Owner: turbo-dom-layout.** In `src/layout/value.rs`, `eval_calc_length` tokenizes
an additive sequence of raw length terms; multiplication, division and nested
parenthesized terms are unsupported. Its existing tests explicitly reject
`calc(100% * 2)`. This is a source-confirmed limitation, not a flex-wrap hypothesis.

## Priority 2: mixed percentage/pixel flex dimensions

Replacing the expression with the equivalent
`calc(33.3333333333% - 21.3333333333px)` does not restore parity. Native layout uses
383.9996px rather than Chromium's 362.65625px and wraps the third item to another
row. The missing amount is the pixel offset.

**Owner: turbo-dom-layout, `src/layout/flex.rs::dim` (and `edge`).** The source
explicitly converts `LengthPct::Calc { pct, .. }` to a percentage, discarding its
pixel term. Supporting richer calc parsing alone will therefore leave this bug.

## Priority 3: definite border-box height in nested column flex

`nested-flex-padding` removes all width arithmetic. At 1440px, the outer items and
cards agree with Chromium within the 1px tolerance. Each nested `.body`, however,
is **120px high instead of 56px**; it extends below the 180px card. The difference
is exactly the parent's 64px vertical padding.

**Owner: turbo-dom-layout.** The likely conversion point is
`src/layout/flex.rs::container_style`: it passes the resolved `bs.height` to the
padding-free taffy container size, while `block.rs::definite_content_height`
explicitly subtracts padding/border for border-box heights. `place_one` is the
other boundary to inspect when carrying solved heights into nested layout. This
pinpoints a conversion path for follow-up; no implementation change has been
made or validated here.

The literal-width fixture remains red deliberately. A width-only fix must not
mistake matching card outlines for matching descendant layout.

## Priority 4: nested grid track sizing

The resource section is a CSS grid inside centered column-flex ancestors. Its
isolated `nested-grid-tracks` fixture keeps `width:100%`, `repeat(3,1fr)`, 40px gaps,
and nested full-width column-flex cards capped at 374px. It removes all text,
images, remote fonts and JS.

At desktop width Chromium starts the three cards at **0, 397.328, 794.656px** with
widths about **357.33px**. Native layout starts them at **0, 1192, 2384px**, capped
at **374px**. The native column stride is the entire 1152px container plus its
40px gap. This directly reproduces resource cards escaping off the page.

**Owner: turbo-dom-layout.** Inspect `layout_grid`, `build_grid_leaves`,
`measure_item`/`measure_width`, and the intrinsic constraints fed into taffy's
track solve in `src/layout/flex.rs`. The reduction proves a track-sizing failure;
the exact internal mistake is not yet established. It does not prove a z-index
or stacking-context defect.

## Other component evidence

The frozen partner section reproduces different logo wrapping/intrinsic sizing.
The direct `native.screenshotCapture` path also disagrees with Chromium for the
layout cases, bypassing the shim's screenshot resource planning. This places the
core layout problems below the turbo-surf wrapper. Some logo/resource painting
differences may still involve asset handling and need independent follow-up.

The full page also contains sticky/scroll-driven content and different static vs
hydrated states. Do not attribute all full-page differences to the four isolated
bugs, and do not file a separate stacking bug without a stacking-specific repro.

## Secondary: Lottie capability failure

`lottie.mjs` runs dotlottie-web 0.70.0 and its actual WASM against the homepage's
actual `.lottie` file on localhost. Chromium reaches frame 30, reports load, and
paints 544214 nontransparent canvas pixels. Native loading fails with:

```text
TypeError: ImageData is not a constructor
```

**Owner: turbo-dom-browser-env.** The binding has context `createImageData` /
`getImageData` behavior but does not provide the usable global constructor this
player needs. The failure occurs after the real player starts loading the
animation. It is evidence of the first blocker, not a claim that adding the
constructor alone completes Lottie support. The hero's static picture fallback
explains why a screenshot can still show artwork when playback fails.

## Validation and scope

The harness helper tests pass; JS lint and formatting pass. Full Chromium/native
matrix recording completed; assertion mode exits 1 on the reproduced failures.
No Rust implementation, website source, version, release configuration, branch,
commit, or tag was changed. The full engine gate was not rerun for these standalone
investigation fixtures during the ongoing release.

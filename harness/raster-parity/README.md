# Component raster parity

Investigation fixtures for the rendering differences on **fluxpayroll.ai**, captured
2026-11-18. These are opt-in diagnostic/regression harnesses, outside the release
gate. No engine fixes or release settings are included.

Layout is the priority. The cases cover the homepage's feature cards, product
cards, partner logos, and resource cards, plus small reductions of their CSS:

| Fixture | What it isolates |
| --- | --- |
| `feature-cards` | MUI responsive Grid wrapping, calculated widths, nested column flex cards |
| `product-cards` | Two equal Grid items with nested product content |
| `partner-logos` | Nested Stack wrapping and intrinsic logo sizes |
| `resources` | A full-width responsive CSS grid inside centered column flex containers |
| `mui-width-expression` | The actual MUI width expression, custom properties, multiply/divide, parentheses |
| `mui-width-additive` | Algebraically equivalent `% - px` width; separates parsing from flex dimension conversion |
| `nested-flex-padding` | Literal width removes width arithmetic; nested `flex:1` still receives too much height |
| `nested-grid-tracks` | Resource-card grid/column-flex nesting with text, images, fonts and JS removed |

Run from the repository root, using an existing built NAPI addon and an installed
Chromium executable:

```sh
export TURBO_SURF_CHROME_PATH=/absolute/path/to/chrome-headless-shell
node harness/raster-parity/run.mjs
node harness/raster-parity/run.mjs --assert
node --test harness/raster-parity/parity.test.mjs
```

The default matrix is 1440, 768 and 390 pixels wide, 1000 pixels high, device scale
1. `PARITY_CASE` selects one fixture; `PARITY_WIDTHS=1440` narrows the matrix.
`PARITY_OUTPUT` changes the default `/tmp/turbo-surf-raster-parity` destination.
`TURBO_SURF_NAPI_PATH` can select a particular built addon. Missing engines and
unknown cases fail explicitly.

Each case loads the **same frozen HTML and CSS** in real Chromium and turbo-surf
over a localhost server. The harness saves both PNGs, a pink/white pixel difference
map, the direct native raster PNG, bounding rectangles from both live engines,
fixture hashes, the loaded native binary hash, and Cargo.lock hash. The direct
raster capture bypasses the Playwright shim and its resource pipeline. Geometry
reads happen after the static turbo-surf screenshot and are separately identified;
they are not extracted from the static painter's fragments.

`--assert` fails on geometry errors over 1 CSS pixel, Chromium page errors, or
pixel differences. Pixel comparison ignores channel deltas up to 16. Its default
changed-pixel budget is zero; set `PARITY_MAX_CHANGED_FRACTION` explicitly when
investigating font antialiasing tolerance. Pixel and geometry results are separate:
matching outer boxes must not hide incorrectly sized or painted descendants.
The current regressions intentionally make assertion mode fail. Recording mode
returns success after writing evidence, even when the engines disagree.

## Fixture provenance

The four component snapshots retain the deployed markup and matching author
stylesheet rules, including responsive rules, custom properties and MUI class
names. Unrelated rules, scripts and inline style nodes were removed. Container
ancestors were retained. Public external images were frozen under `fixtures/assets`
with content-derived names; inline SVG images remain inline. Remote font loading
was removed and text uses Arial to isolate component geometry. These are component
snapshots, not full React application or animation lifecycle reproductions.

Sources in the adjacent repositories are
`website-global/apps/web/src/components/Blocks/FeatureVariantBlock.tsx`,
`ui-design-components/src/marketing-website/components/FeatureBlock/FeatureCard.tsx`,
and the deployed homepage's partner/resource sections. Frozen snapshot hashes in
the reference file identify the exact inputs; source repositories may evolve.

The reductions preserve the relevant declarations and nesting with neutral solid
colors. The literal-width case is a width-parser control, **not** a claim that
nested flex sizing is already correct. Its fixed widths are intentional at all
viewport sizes; Chromium is the oracle for their wrapping.

`chromium-reference.json` records independent Chromium geometry for the fixtures.
`observed-2026-11-18.json` records the failing native comparison and executable
identity. Neither is silently updated by running the harness. Fresh PNGs remain
in the output directory instead of adding large generated screenshots to source.

## Secondary: actual Lottie playback

```sh
node harness/raster-parity/lottie.mjs
node harness/raster-parity/lottie.mjs --assert
```

This separate harness uses the actual homepage `home-hero.lottie` and fallback
image, the hero's relative aspect-ratio wrapper and absolute overlays, and the
real dotLottie JS/WASM player. It freezes frame 30 instead of comparing two moving
animations. It avoids React, IntersectionObserver and network timing so failures
belong to player/platform capabilities. It verifies `ImageData` construction and
nontransparent canvas output; a fallback screenshot alone cannot pass playback.

The third-party player is **not vendored**. By default it is served locally from
`../website-global/node_modules/@lottiefiles/dotlottie-web/dist`; `DOTLOTTIE_DIST`
can point to another installed distribution containing `index.js` and
`dotlottie-player.wasm`. The recorded run used dotlottie-web 0.70.0; output records
JS/WASM hashes. All fixture and player requests stay local. Missing player files
prevent Chromium reaching ready and make assertion mode fail.

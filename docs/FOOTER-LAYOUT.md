# Viewport-height footer layout (#638)

Acceptance checks for the published Turbo-DOM 0.8.11 root-height fix. Native
addon, Playwright shim and Chrome controls share six offline fixtures. The commands below require an exact
reviewed build; a version string alone is not an acceptance receipt.

The original 400×220 fixture must report footer geometry `[0,180,400,40]` and
paint white at `(5,20)` and red at `(5,200)`. Geometry alone cannot pass. Other
controls cover definite pixel roots, standards and quirks mode, source-recording
box shadows, full-page capture, 300px overflow after the viewport-height page,
and a 500px flex-main minimum that pushes the footer beyond the fold. Full-page
heights must be 520px for sibling overflow and 540px for flex growth, preserving
the blue overflow tail or red footer pixels instead of clipping the document.

## Fresh native addon and shim

Build using the release lockfile's actual published crates, the reviewed SDK,
and the checkout's own target. The coordinator owns the jobs2 build slot.
Copy/sign the resulting cdylib as a `.node` file. Set its absolute path and
SHA256 explicitly; both tests fail if either is absent, mismatched or unloadable.
The addon reports Surf 0.8.11. Its source/lockfile and build receipt must match
this checkout; the version string alone does not prove provenance.

```sh
export TURBO_SURF_NAPI_PATH=/absolute/path/to/fresh-turbo-surf.node
export TURBO_SURF_NAPI_SHA256=<sha256-of-that-node-file>
node --test harness/detection/footer-layout.test.mjs
node --test rust/playwright-shim/footer-layout.test.mjs
```

The direct addon gate reads live geometry and captures the same native HTML.
It checks both `screenshotWithAssets` and `screenshotCapture`, viewport and
full-page paths. The shim gate uses `setContent`, live `evaluate` and actual
`screenshot`. Every live session/page closes in `finally`.

## Chrome control

Use the frozen Chrome control binary and the installed Playwright package. The
harness launches through `scripts/agent/oracle.sh`, which keeps localhost-only
resolution and mock-keychain flags. No live page or resource is fetched.

```sh
export TURBO_CHROME_HEADLESS=/absolute/path/to/frozen/chrome
export PLAYWRIGHT_CORE=/absolute/path/to/playwright-core
node harness/detection/footer-layout-chrome-control.mjs > footer-chrome-control.json
```

The receipt records the actual browser version, geometry and sampled pixels.
Keep the input/source hashes, exact signed addon hash, lockfile identity and
command results together. This reduction does not claim every Google footer
placement issue or full browser/layout conformance is fixed.

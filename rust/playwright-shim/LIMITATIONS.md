# Playwright shim — coverage & limitations

`rust/playwright-shim/` is a **drop-in `@playwright/test` replacement** backed by
the turbo-surf native engine (turbo-dom + the napi addon + the V8 render tier) —
**no browser, no Chromium**. A suite that imports `@playwright/test` runs on it
unchanged via the [`register.mjs`](./register.mjs) module-resolution redirect:

```sh
node --import ./rust/playwright-shim/register.mjs --test 'e2e/**/*.spec.mjs'
```

It implements the **Page**, **Locator**, **expect** (all five assertion classes),
**BrowserContext**, **APIRequestContext**, and **test/fixtures** surfaces. This file
is the authoritative map of what is **supported**, what is a **no-op**, and what
**throws** (a no-browser engine physically can't do it). Anything that can't be
faithfully emulated is described below; some compatibility surfaces are stored values
or no-ops rather than complete browser implementations.

This describes the v0.8.9 release candidate. Release verification is documented in
[PUBLISHING.md](../../PUBLISHING.md). The default renderer is Rust/V8;
Chrome/Playwright are development oracles. An explicitly selected browser solver is
a separate optional path. See [build features](../../docs/BUILD-FEATURES.md).

Native auxiliary targets use actual native `domcontentloaded` and `load` milestones.
For these targets, `networkidle` navigation and `waitForLoadState('networkidle')`
require the load milestone followed by 500 ms without target-owned navigation,
request-body work, or native network activity. Activity in another Page does not
reset this target's quiet interval. Closed targets and unavailable native evidence
reject rather than report idle. Ordinary legacy-root hydration retains its
existing `networkidle` behavior.

## Response-size budget

The default response-body limit remains 8 MiB. For development applications with
larger JavaScript bundles, pass `maxResponseBytes: 16 * 1024 * 1024` to
`browser.newContext()` (or `newPage()`) and to standalone `request.newContext()`.
The byte cap applies to navigation responses, page resource fetches and module
graphs; it stays finite and also accepts a smaller positive limit. Native resource
size failures retain their `BodyTooLarge`/`maxBytes` diagnostic on stderr.

## Why some things can't work

The engine has a real DOM (rtdom), V8, native layout/paint and an optional Metal
WebGL bridge, but **no browser compositor or input hardware**. Some browser
surfaces remain unavailable or approximate:

- **Pixels / layout / rendering** — PDF, video,
  `toHaveScreenshot`/`toMatchSnapshot`, browser compositor capture. There is no
  browser raster output to capture or compare. **Exception:** `page.screenshot()`
  is supported via a *synthetic* native layout+paint (see below) — a
  representative render, not a browser-faithful capture. It fetches the page's
  external `<link>` stylesheets and cascades them (`{externalCss:false}` opts
  out), fetches + paints `<img>`/`background-image` bytes (PNG/JPEG/GIF/WebP/BMP/ICO/
  AVIF + SVG; `{images:false}` opts out, unknown formats fall back to a placeholder),
  reuses successful native image bodies while resident in the current document
  (up to 60 resources / 64 MiB), and fetches unavailable assets through the ordinary
  screenshot request path. Residency never overrides HTTP `no-store` across documents.
  It models `position:absolute/fixed/relative` + `z-index` for block flow (painted
  back-to-front per CSS stacking order), propagates the root/body background, and
  supports `{fullPage:true}`. Live Canvas2D drawing is captured without draining
  its history and replayed through native raster, including sRGB RGBA8 ImageData
  uploads. Unsupported gradient/pattern paints remain absent; this is not a
  browser-faithful GPU render. Element cropping (`locator.screenshot()`) still throws.
- **Input devices** — `page.mouse` (move/down/up/click/dblclick/wheel),
  `Locator.hover`, `Locator.dragTo` and `page.dragAndDrop` route through the
  **trusted native** mouse/wheel/drag/hover stack (#538): the host dispatches
  `isTrusted` pointer/mouse/wheel/HTML5-drag events, owns the cross-call pointer
  cursor, button chord and shared CSS `:hover` state, and commits real scroll
  defaults — not a guest-script `dispatchEvent` recreation and not a second
  browser process. `page.mouse` has no Playwright modifiers option, so its
  commands inherit the native held-keyboard modifier state (#542) rather than an
  invented option. A native HTML5 drag requires a draggable source
  (`true`/`img`/`a[href]`/`draggable="true"`), exactly as a real browser does; a
  non-draggable source surfaces a clear error instead of a silent pointer-only
  fallback. There is still no compositor (no OS drag image); scrolling and
  hit-testing use native layout and its admission limits. Frame-owned
  `Locator.hover` and `Locator.dragTo` now route natively too (#570): the point
  is composed to top-level-viewport coordinates and the input is addressed to the
  owning child-frame document, which converts it back to the frame's local
  coordinates (exact for untransformed frames; a CSS transform on an ancestor
  iframe is the one approximation). `Locator.dispatchEvent` remains deliberately
  synthetic/untrusted by design.
  `touchscreen.tap` uses trusted native single-touch taps, with native hit testing
  and frame routing. Disabled controls retain touch events while native policy
  suppresses compatibility clicks; inert hits pass through. Initial shadow-tree
  hits reject explicitly; workers and multi-contact gestures are unsupported.
  Without a live session every input call is a clean no-op. On the **main page**,
  `page.keyboard` (down/up/press/type) and `Locator.press` route through the
  **trusted native** keyboard stack (#568 over #542): the host dispatches
  `isTrusted` key events, owns held-key/modifier/selection state shared with the
  native mouse, and applies the canonical editing/caret/submit defaults — not a
  guest-script `KeyboardEvent` recreation. A whole `keyboard.type(text)` string is
  **one** native call (its per-key cadence is `interval_ms`, its press hold is
  `hold_ms`), not one isolate round-trip per character. Only the admitted US-QWERTY
  layout is mapped; a key or glyph outside it is rejected with a clear error rather
  than silently dropped. `keyboard.insertText` has no native key-event equivalent
  (it inserts text without key events), so it stays on the faithful guest edit path.
  **Known gap (not yet Chrome-faithful):** a native type/insert does not adjust the
  offsets of an existing `createValueRange` across the edit (insert or line break),
  so a value range anchored past the caret is left stale. The turbo-dom-browser-env
  binding fix is pending; until it lands the turbo-surf render test
  `host_input.rs::typing_keeps_value_ranges_and_fires_no_select_events` stays red.
  No `select` event is (correctly) fired on type, so only the value-range offset
  tracking is affected.
  A **frame-owned** `page.keyboard` keeps the legacy synthetic guest dispatch (native
  input is main-page only, as with `Locator.hover`): Enter and printable keypress
  events expose the legacy character codes React `onKeyPress` reads, canceling
  keydown suppresses keypress, canceling keypress suppresses the editing default
  while preserving keyup, and Control/Meta command chords omit keypress and preserve
  the select-all editing default.
- **Network interception** — page-scoped fetch/XHR routes run host callbacks,
  including fulfill, continue/fallback overrides, abort and `route.fetch()`.
  Registration updates current and future sessions. General document/resource
  interception and context routes remain unsupported; HAR is playback-only.
  See the method rows below for the narrower replay semantics.

### Migration note (v0.8.9): trusted native mouse / wheel / drag / hover

`page.mouse.*` (move/down/up/click/dblclick/wheel), `Locator.hover`,
`Locator.dragTo` and `page.dragAndDrop` moved from the earlier **synthetic
guest-event** dispatch to the **trusted native** input stack (#538). The
deliberate behavioural change is that the events these entry points deliver now
report **`isTrusted === true`** and carry the host pointer device's real cross-call
cursor, button-chord, `:hover` and scroll state — matching a real browser and the
MCP/Rust input path. Consequences a suite may observe:

- A listener that gated on `event.isTrusted` (e.g. to ignore programmatic events)
  now runs for these inputs.
- A native HTML5 drag requires a **draggable** source (`draggable="true"`, `img`,
  or `a[href]`); dragging a plain non-draggable element now throws instead of
  firing a synthetic drag lifecycle. Use `Locator.dispatchEvent` if you need to
  simulate drag events on a non-draggable element.
- `Locator.dispatchEvent` is unchanged: it stays **synthetic/untrusted** by design
  (`isTrusted === false`), so a test that needs an untrusted event keeps using it.
  `page.touchscreen.tap` uses native touch; explicit guest event dispatch remains
  untrusted.
- `page.mouse` has no Playwright modifiers option; modifier state for a
  modifier+click comes from the held native keyboard (#542) via `Locator.click`,
  not from `page.mouse`.
- `page.mouse.*` is **non-waiting** (#576): a navigation-causing click dispatches
  its trusted events and returns without awaiting the navigation to commit, matching
  Playwright. The background actor loop drains the admitted navigation;
  wait-for-navigation (`waitForURL`/`waitForNavigation`) stays the caller's explicit
  step. `Locator.click`/`Locator.press` keep following their admitted navigation to
  commit.

### Migration note (v0.8.9): trusted native keyboard

`page.keyboard.{down,up,press,type}` and `Locator.press` on the **main page** moved
from the earlier **synthetic guest-event** dispatch to the **trusted native**
keyboard stack (#568, over the #542 native keyboard). The deliberate behavioural
change is that the key events these entry points deliver now report **`isTrusted ===
true`** and share held-key/modifier/selection state with `page.mouse` — matching a
real browser and the MCP/Rust input path. Consequences a suite may observe:

- A listener that gated on `event.isTrusted` now runs for keyboard input too.
- `keyboard.type(longString)` is a single native call (large speedup) rather than
  one isolate round-trip per character; its `delay` becomes the native `interval_ms`.
- A key or glyph outside the admitted US-QWERTY layout now throws a clear error
  instead of dispatching a best-effort guest event.
- `keyboard.insertText` is unchanged: it still inserts text without key events on the
  guest edit path (the native key protocol has no text-insert equivalent).
- A **frame-owned** `page.keyboard` is unchanged — still the synthetic guest dispatch,
  since native input is main-page only (as with `Locator.hover`).
- **Honesty caveat — not yet fully Chrome-faithful:** the native type/insert path does
  **not** adjust the offsets of an existing `createValueRange` when the edit inserts
  text or a line break, so a value range anchored past the caret goes stale. The fix
  belongs in the turbo-dom-browser-env binding and is pending; until it lands the
  turbo-surf render test
  `host_input.rs::typing_keeps_value_ranges_and_fires_no_select_events` is red. The
  no-`select`-event behaviour that the same test checks is already correct, so only
  value-range offset tracking is affected.

Live `PageSession` calls retain the app's V8 isolate and drain timers, microtasks and
network work when driven. Shim sessions use wall-clock timer deadlines, so driving
an action does not fast-forward future debounce or editor-expiry callbacks. The
native addon retains virtual timers when callers omit its opt-in. A `networkidle` navigation opens a session immediately;
actions, evaluation, readiness waits and web-first assertions can hydrate on demand.
`waitUntil:"commit"` returns the raw destination response without opening a live
session, even with passive observers; it does not disable later JavaScript. Raw
content inspection stays static until an operation requests execution. Static
snapshot paths have no background app event loop. Live assertions can re-drain the
session, but timing and waiting are not the same as a continuously running browser.

The binding surface is maintained in the pinned
[turbo-dom-browser-env documentation](https://github.com/miaskiewicz/turbo-dom/blob/ce3d0d0b0f9a2c7a08e8a9fcf899085682186fd6/crates/turbo-dom-browser-env/README.md),
with Chrome controls in that crate. It includes native DOM interfaces, namespace
and Attr operations, shadow DOM, events, forms, XML `DOMParser`/CDATA/
`XMLSerializer`, and bounded internal-DTD attribute/entity processing. Supported
interfaces are not promises of complete browser behavior. Surf-specific examples:

- [Binding controls](../crates/turbo-surf-render/tests/binding_dom_controls.rs)
  cover shadow-tree event paths, adoption reactions and realm DOMException
  identity; [DOMException](../crates/turbo-surf-render/tests/dom_exception_identity.rs)
  and [custom-element state](../crates/turbo-surf-render/tests/custom_elements_defined.rs)
  controls cover the former #42/#41 regressions.
- [XML response controls](../crates/turbo-surf-render/tests/xhr_document.rs)
  cover `responseXML`/document responses and malformed/encoded XML;
  [live geometry contracts](../crates/turbo-surf-render/tests/live_geometry_contracts.rs)
  cover native XML factories and empty geometry for inert documents.
- [Form methods](../crates/turbo-surf-render/tests/form_methods.rs) and
  [host input](../crates/turbo-surf-render/tests/host_input.rs) cover validation,
  requestSubmit, live values and cancellation. Live property state should be
  read in the owning realm; an HTML snapshot cannot represent every DOM property.
- [Frame controls](./surface.test.mjs) cover srcdoc and fetched/nested frame
  identity, detach events, scoped locators and frame mutations. Frames share the
  page session while using their own realm/document; live frame actions and
  evaluation refresh the session state. Snapshot reads reflect the last drain.
- [CSP metadata](../crates/turbo-surf-render/tests/csp_navigation_metadata.rs)
  and [referrer policy](../crates/turbo-surf-render/tests/referrer_policy.rs)
  controls cover trusted initialization and request policy forwarding.
- [Font loading](../crates/turbo-surf-render/tests/font_face.rs) covers
  `@font-face`, WOFF/WOFF2, CSP/CORS, native font registration and `document.fonts`
  timing. Live font/layout behavior is distinct from snapshot screenshot capture.

Classic page/frame scripts run through the Rust host pump with source locations.
Live hydration loads linked/imported stylesheets, enforces inline style CSP and
protects opaque stylesheet rules from script access. Image resources include
PNG/JPEG/GIF/WebP/BMP/ICO/AVIF/JPEG XL and SVG, with picture/srcset/sizes selection.
CSSOM `insertRule` changes do not alter serialized HTML and therefore are not
automatically painted by snapshot screenshots. Engine-specific frame and policy
bounds belong in the [parity gaps](../../harness/detection/PARITY-GAPS.md) and
[hydration guide](../HEADLESS-HYDRATION.md), rather than an obsolete missing-API list.

A `BrowserContext` owns request state shared by page navigations, live hydration,
module/fetch/XHR requests and screenshot assets. This preserves per-origin `Accept-CH`
negotiation and HTTP-client state when a live runtime is replaced. Navigation/resource
headers, referrer/Origin and credentials use explicit request contexts. Policy behavior is scoped to the native request services and the documented
[parity gaps](../../harness/detection/PARITY-GAPS.md).
Captured requests retain authored/context headers and buffered POST bytes. Native
navigation tracing emits each redirect-hop request; `isNavigationRequest()` distinguishes
document navigations from subresources, and `frame()` uses captured native frame identity
and document paths rather than URL matching. Delivery still follows the native log drain.
Redirect response events preserve native per-hop status and headers; intermediate bodies
are unavailable and reject body reads. Captured fetch responses publish admitted headers
independently of body completion, including while the isolate awaits the body. Response
body/text/JSON and finished promises wait for real transport completion; body failures
reject and emit requestfailed, while requestfinished follows successful completion.
Closing the session cancels owned transport and rejects pending body promises. The host
event queue is bounded and reports overflow instead of leaving body promises unresolved.
Streamed upload bodies are not retained by the request snapshot.
`page.request()` and `BrowserContext.request()` share the parent context's cookie jar
(reads + `Set-Cookie` writeback, #230) and native transport identity, while browser
`setOffline` does not affect API request contexts. Concurrent live resource requests
merge cookie writes/deletions rather than replacing
the whole jar. A bare `request.newContext()` (unbound) keeps its empty-jar behavior.
HttpOnly cookies remain available to HTTP and storage state,
while page JS cannot read, create or overwrite them through `document.cookie`.

## Native geometry limits

Geometry admission is scoped to the source and purpose of a read. Unaffected
boxes and leaf scroll extents can be read despite unrelated animations. An
animated query or ancestor, animated descendants contributing to an extent,
nonzero scrolling and uncertain scrollbar gutters retain strict checks. Actual
point hit-testing also stays strict. Fresh canonical per-element lifecycle proof
can admit underlying geometry after matching finite CSS animations complete
without fill; it does not advance the timeline or sample active transforms.
Playback changes revoke the proof even without DOM mutation. Missing or
mismatched lifecycle data, including scoped shadow stylesheet effects tracked in
[turbo-dom #509](https://github.com/miaskiewicz/turbo-dom/issues/509), stays strict.
The explicit context option `animations: "disabled"` uses underlying presentation
through the canonical engine policy. Animation clocks, events, promises and ordinary
JavaScript callbacks keep running. See [animation policy](../../docs/ANIMATION-POLICY.md)
for lifetime, inheritance and surface contracts; the enabled-mode limits above remain.

## Page

| Method | Status | Notes |
|---|---|---|
| `goto`, `reload`, `goBack`, `goForward` | ✅ | Real fetch (Rust+wreq/reqwest); shared context request state; history stack; relative URLs resolve against context `baseURL`. |
| `url`, `content`, `title`, `innerText`, `innerHTML`, `textContent` | ✅ | Over the cached DOM. |
| `getAttribute`, `inputValue`, `isVisible/Hidden/Checked/Enabled/Disabled/Editable` | ✅ | Selector shortcuts → Locator. |
| `locator`, `getByRole`, `getByText`, `getByLabel`, `getByTestId`, `getByPlaceholder`, `getByAltText`, `getByTitle` | ✅ | `getByTestId` honors the context `testIdAttribute`. |
| `click`, `dblclick`, `tap`, `fill`, `type`, `press`, `check`, `uncheck`, `setChecked`, `selectOption` | ✅ | DOM-level intent dispatch in live sessions; static paths resolve navigation/form intents. `press` is the exception — on the main page it routes through the **trusted native** keyboard (`isTrusted` key events, #568) via `Locator.press`, then follows its admitted navigation to commit. The others stay DOM-level (not the trusted pointer stack); for trusted-native hardware input use `page.mouse`/`page.keyboard`/`hover`/`dragAndDrop` (see their rows). |
| `evaluate`, `evaluateHandle` | ✅ | Typed values and nested handle arguments run in the owning V8 realm. `evaluateHandle` returns a retained JSHandle/ElementHandle with live identity, property handles, evaluation and explicit disposal. Navigation/close/retired frames invalidate their handles. |
| `render` | ✅ | Runs page JS over the snapshot and re-renders the DOM. |
| `addStyleTag`, `addScriptTag` | ⚠️ | Inserts content, URL, or path sources into the live document and awaits external loads. Returns an ElementHandle for the inserted tag. Module script injection rejects because its load-completion lifecycle is unsupported. |
| `addInitScript` | ✅ | Stored on the context and installed before authored scripts in every frame of the live session — the top page plus every child frame (static `<iframe src>`, srcdoc, nested, dynamically created, blob URL). Page-level calls also render over the current HTML. |
| `setExtraHTTPHeaders` | ✅ | **Real** — extra headers are sent on page navigation and linked-CSS fetches; not a global override of every live fetch/XHR request. |
| `setContent` | ⚠️ | Native host replacement preserves the Window, document, prototypes, bindings, and document listeners; parser scripts retain CSP admission and resource/load scheduling. Supports `load`, `domcontentloaded`, and `networkidle` waits with deadlines. Compatibility mode is retained; guest `document.open/write/close` remains unsupported. |
| `storageState`, `addCookies`, `context`, `request` | ✅ | |
| `waitForLoadState`, `waitForTimeout`, `waitForURL`, `waitForSelector`, `waitForFunction`, `waitForResponse`, `waitForRequest`, `waitForNavigation`, `waitForEvent` | ⚠️ | `waitForLoadState('load'\|'domcontentloaded'\|'networkidle')` all hydrate the SPA (one "settled" tier). `waitForResponse` / `waitForRequest` short-circuit on the native-log drain (#218/#222); their timeout precedence is explicit option, page default, context default / configured `actionTimeout`, then 30s (`0` disables the timeout). `waitForNavigation` polls for a URL change. `waitForEvent` handles `'response'/'request'/'requestfinished'/'download'`. `waitForSelector` checks the current snapshot. `waitForURL` and `waitForFunction` drain/poll a live session. No browser event loop. |
| `on`, `once`, `off`, `addListener`, `removeListener` | ⚠️ | Registry; lifecycle events fire, and captured live fetch/XHR request/response events are emitted when drained. Console events expose type, text, source location and live argument handles. `alert`, `confirm`, and `prompt` emit a Dialog with actual Page ownership; accept/dismiss resumes the paused native handler. No-listener dialogs auto-dismiss. Page/context listeners apply before initial scripts; close cancels pending dialogs. Native beforeunload dialogs remain unsupported. |
| `mainFrame`, `frame`, `frames`, `frameLocator` | ✅ | `mainFrame` returns the host page (the page implements the Frame surface). `frames()` retains nested native frame identity and detach state; `frame(name)` / `frame({name,url})` find a child; `frameLocator('iframe[...]')` scopes the locator chain to the child document. Live hydration loads src/srcdoc frames; snapshot reads reflect the last drain. |
| `viewportSize`, `setViewportSize` | ✅ | Stored, and the viewport now drives `page.screenshot()` layout width/height. |
| `setDefaultTimeout`, `setDefaultNavigationTimeout` | ⚠️ | The general default applies to request/response waits; navigation defaults configure navigation deadlines. Other action deadlines remain partial. |
| `emulateMedia` | ⚠️ | Forwards color scheme and reduced motion into native request/session configuration and re-drains a live session. Full media-type emulation is not implemented. |
| `bringToFront` | ⚠️ | No-op; no browser window. |
| `isClosed`, `close`, `video` (→ null), `workers` (→ []) | ✅ | |
| `screenshot` | ⚠️ | Synthetic native render (PNG/JPEG, or SVG via `{type:"svg"}`) — representative, not browser-faithful. JPEG quality and path inference work; `clip` crops PNG/JPEG output to rendered-image bounds without changing layout. SVG clipping throws. Snapshot-scoped locator masks use native clipped element geometry and CSS mask colors; cross-page/frame masks throw. PNG/SVG omitBackground preserves authored backgrounds; JPEG retains its opaque canvas. Device scale uses native capture with scale css/device and physical-pixel clip rounding; full-page capture includes positioned overflow and retains the viewport height minimum. |
| `pdf` | ❌ | Throws — no PDF implementation in the shim. |
| `hover` | ✅ | Live app only: resolves an actionable point, then drives the **trusted native** pointer move, which commits the shared CSS `:hover` chain and fires real pointer/mouse boundary events (#538). Static snapshot: no-op. |
| `dragAndDrop`, `mouse.*` | ✅ | Live app only, **trusted native** input (#538): `page.mouse` move/down/up/click/dblclick/wheel dispatch `isTrusted` pointer/mouse/wheel events through the host device (cross-call cursor, button chords and `:hover` owned natively; real scroll defaults); `dragAndDrop` runs the native HTML5 drag lifecycle with one operation-owned DataTransfer and requires a draggable source. `page.mouse` is non-waiting (#576): a navigation-causing click returns after dispatch and the actor loop drains the navigation (wait-for-navigation is the caller's step). `page.mouse` inherits native held-keyboard modifiers (#542); it has no Playwright modifiers option. Static snapshot: no-op. |
| `touchscreen.*` | Partial | Live app only: dispatches pointer / touch events into the isolate at `(x, y)`. Touch taps require genuine constructible native `Touch` and populated `TouchEvent` lists; unsupported bindings reject before dispatch instead of losing payloads ([turbo-dom#499](https://github.com/miaskiewicz/turbo-dom/issues/499)). Supported taps honor cancellation before compatibility mouse activation. Static snapshot: no-op. Unlike `page.mouse`/`page.keyboard`, `touchscreen` is **not** migrated to the trusted native stack: it stays synthetic/untrusted (`isTrusted=false`), the one remaining synthetic pointer path alongside `Locator.dispatchEvent`. |
| `keyboard.*` | ✅ | Live app only. Main page: **trusted native** keyboard (#568) — `down`/`up`/`press`/`type` dispatch `isTrusted` key events through the host executor with shared modifier/hold/selection state and the canonical editing/caret/submit defaults; `type(text)` is one native call (cadence `interval_ms`, hold `hold_ms`). Admitted US-QWERTY layout only; off-layout keys throw. `insertText` stays on the guest edit path (no native key-event equivalent). Frame-owned `keyboard` keeps the synthetic guest dispatch (native input is main-page only). Static snapshot: no-op. **Known gap:** typing does not yet re-anchor an existing `createValueRange` across the edit (binding fix pending; render test `typing_keeps_value_ranges_and_fires_no_select_events` is red) — see the keyboard migration note. |
| `route`, `unroute` | ⚠️ | Page fetch/XHR interception supports glob, RegExp and host URL predicates (including function-identity unroute), and runs actual Node callbacks with closure state, async host work, fulfillment (including response/raw bytes), continue/fallback overrides, abort and `route.fetch()`. Uses the originating realm's native fetch/cookie/policy services; unsupported `route.fetch` options reject explicitly. Registration updates current and future sessions. Fulfilled and rewritten fetch/XHR responses feed native response/body events; internal `route.fetch()` traffic is private, and continued requests retain native observations. General document/resource interception remains unsupported. |
| `routeFromHAR` | ⚠️ | Playback-only. Each `log.entries[].request.url` is registered as a shim-side route returning that entry's response body / status / content-type via the init-script `fetch`/XHR wrapper; registration updates current and future sessions. `options.url` filters entries (RegExp or substring). Record mode and strict `notFound: 'abort'` are not implemented. |
| `exposeBinding`, `exposeFunction` | ⚠️ | Bindings persist across navigations and settle guest promises with serialized host results or errors. Circular/non-JSON host results reject. |
| `pause`, `addLocatorHandler`, `pickLocator` | ❌ | Throws / n/a — no inspector UI. |
| `clock`, `coverage`, `tracing`, `requestGC` | ❌ | n/a — no devtools protocol. |

## Locator

| Method | Status | Notes |
|---|---|---|
| `first`, `last`, `nth`, `filter`, `and`, `or`, `all`, `count` | ✅ | Pure JS over the resolved match set. |
| `page` | ✅ | Returns the owning Page synchronously, including for derived and frame locators; does not resolve the DOM. |
| `locator` (nesting) | ✅ | CSS parents, indexed/filtered ancestors, `:scope`, and role/text/label parents retain their descendant scope for reads and live actions. |
| `getByRole/Text/Label/TestId/Placeholder/AltText/Title` | ⚠️ | Role/text/label/placeholder/alt/title children preserve parent scope, including indexed ancestors. Regex test IDs support matching and live actions. Live CSS and getBy locators pierce actual open shadow roots, including nested roots and live action targets. Closed roots stay opaque; XPath retains physical-tree semantics (#476). |
| `textContent`, `innerText`, `innerHTML`, `allTextContents`, `allInnerTexts` | ✅ | |
| `getAttribute`, `inputValue`, `selectedValues`, `cssValue`, `ariaRole`, `accessibleName`, `accessibleDescription` | ✅ | |
| `is*` (`Visible/Hidden/Checked/Enabled/Disabled/Editable/Empty`) | ✅ | |
| `fill`, `clear`, `type`, `pressSequentially`, `check`, `uncheck`, `setChecked`, `selectOption`, `click`, `dblclick`, `tap`, `press` | ✅ | DOM-level (same intent model as Page). A live click retries a missing target before the first dispatch within its action deadline. |
| `evaluate`, `evaluateAll` | ✅ | Resolve the indexed live match or full matched collection in the owning page realm; page effects persist. |
| `ariaSnapshot` | ✅ | |
| `dispatchEvent` | ✅ | Live app only: fires the named DOM event into the isolate (e.g. a row's `click`). Deliberately synthetic/untrusted (`isTrusted=false`) — unlike `hover`/`mouse`/`dragTo`, it is not routed through the native trusted stack. Static snapshot: no-op. |
| `hover` | ✅ | Live app only: resolves an actionable point, then drives the **trusted native** pointer move (shared CSS `:hover` chain, real boundary events) (#538). Frame-owned locators route natively too (#570): the point is composed to top-level-viewport coordinates and addressed to the owning child-frame document. Static snapshot: no-op. |
| `focus`, `blur` | ✅ | Live app only: calls `el.focus()` / `el.blur()` in the isolate so `document.activeElement` updates (and the app's focus/blur handlers fire). Static snapshot: no-op. `setContent(...)` opens or retains a live session, so focus and blur operate on its current native document. |
| `scrollIntoViewIfNeeded` | ⚠️ | Calls native `scrollIntoView` with nearest/instant behavior; subject to native geometry admission. |
| `highlight` | ⚠️ | No-op; no inspector overlay. |
| `waitFor` | ⚠️ | Opens a live session and polls attached/detached/visible/hidden state with a deadline, re-draining between attempts. |
| `boundingBox` | ⚠️ | Reads live native layout geometry; hidden or boxless elements return null. Unsupported geometry rejects rather than fabricating browser values. |
| `screenshot` | ❌ | Throws — pixels. |
| `dragTo` | ✅ | Live app only: runs the **trusted native** HTML5 drag-and-drop lifecycle (dragstart → drag/dragenter/dragover/dragleave → drop/dragend) with one operation-owned DataTransfer (#538/#536). Requires a draggable source (real-browser rule); both locators must be in the same document — a frame-owned drag addresses the child document natively (#570). Static snapshot: no-op. |
| `selectText` | ✅ | Live app only: selects the element's text through the **native DOM selection seam** (#569) — `<input>`/`<textarea>` use the native `select()`, any other element gets a `Range` over its node contents committed to the document `Selection` (not a synthetic `selectionchange`/event recreation). Honors strict mode. A frame-owned locator rejects (the top-level native binding cannot address the frame realm). Static snapshot: no-op. |

## expect (5 assertion classes)

| Class | Status | Notes |
|---|---|---|
| **LocatorAssertions** | ✅ | `toBeVisible/Hidden/Attached/Checked/Enabled/Disabled/Editable/Empty/InViewport`, `toHaveText/ContainText/Count/Value/Values/Attribute/Class/ContainClass/Id/Role/AccessibleName/AccessibleDescription/JSProperty/CSS`, `toMatchAriaSnapshot`. RegExp + `.not` supported. The common chain (`toBeVisible` + `toHaveText` + …) is batched into **one** napi crossing via `node_snapshot`. |
| **PageAssertions** | ✅ | `toHaveURL`, `toHaveTitle` (string / RegExp / `.not`). |
| **GenericAssertions** | ✅ | jest-shaped: `toBe/toEqual/toStrictEqual/toContain/toContainEqual/toMatch/toMatchObject/toBeNull/Undefined/Defined/Truthy/Falsy/NaN/toBeGreaterThan(OrEqual)/toBeLessThan(OrEqual)/toBeCloseTo/toBeInstanceOf/toHaveLength/toHaveProperty/toThrow(Error)`, the `toHaveBeenCalled*` mock matchers, and `.resolves`/`.rejects`. |
| **APIResponseAssertions** | ✅ | `toBeOK` (via the response's `ok()`). |
| `toBeFocused` | ⚠️ | Live app only: probes `document.activeElement` in the isolate. Static snapshot: treated as not-focused. |
| `toHaveScreenshot`, `toMatchSnapshot` (**SnapshotAssertions**) | ❌ | Throws — pixels. |

## BrowserContext

| Method | Status | Notes |
|---|---|---|
| `newPage`, `pages`, `cookies`, `addCookies`, `clearCookies`, `storageState`, `addInitScript`, `setExtraHTTPHeaders`, `browser`, `request`, `close` | ✅ | |
| `setDefaultTimeout` | ⚠️ | Inherited by request/response waits; page and explicit settings take precedence. `0` disables their timeout. Other action deadlines remain partial. |
| `grantPermissions`, `clearPermissions`, `setGeolocation` | ✅ | Host-owned global/origin permission grants and configured coordinates. Geolocation delivers asynchronous position/error callbacks and watch updates; clearing a watch stops delivery. Context updates reach surviving popups after the opener closes, including pending position/permission callbacks. Native secure-context and Permissions Policy checks apply to each actual document. No physical location sensor or permission prompt UI. |
| `on/off/once`, `waitForEvent` | ⚠️ | Actual owned `page`/`close` events and subscribed page network events, with predicates and deadlines. Native `window.open` creates independent owned Pages and page `popup` events; named reuse does not invent another Page, and children remain usable after the opener closes. Context scripts/bindings apply to future popups while page-only bootstrap remains local. Commit-only navigation response events are not collected. |
| `setOffline` | ✅ | Native per-context conditions, also supported by `newContext({ offline: true })`. New transport sends fail after HTTP cache lookup; already-started HTTP responses continue. Owned tabs/frames receive trusted online/offline events and live `navigator.onLine`. API request contexts remain online independently; no native POST replay. Established WebSocket frames wait for reconnect on the same socket. |
| `tracing`, `recordVideo`, `use.trace`, `use.video` | ❌ | Tracing methods and enabled recording options reject with a clear no-browser engine error. Explicit trace/video `off` modes are accepted; `page.video()` returns null without recording. |
| `route`, `unroute`, `routeFromHAR`, `newCDPSession`, `tracing` | ❌ | Throws / n/a. Page-scoped `page.route(fulfill)` works — see the Page table. |
| `exposeBinding`, `exposeFunction` | ⚠️ | Bindings apply to current and future pages across navigations; guest promises receive serialized host results or errors. |

## test runner & fixtures

Runs on `node:test`. `test`, `test.describe(.skip/.only)`, `test.skip/only/fixme`,
`test.step`, `test.beforeAll/afterAll/beforeEach/afterEach`, `test.extend`
(custom fixtures), the built-in `{ page, context, browser, request, baseURL }`
fixtures, and a `testInfo` (`outputPath`, `project`, `attach`, …) are supported.
Test callbacks run in a persistent subprocess per test file. Successful tests
share module state and worker fixtures. Failed attempts restart that process;
`testInfo.retry` identifies the fresh attempt. Config/project `timeout` and
`retries`, `test.describe.configure`, and runtime `test.setTimeout` /
`testInfo.setTimeout` are honored (zero disables the test deadline). Each `beforeAll`
hook and the test start a separate budget; `beforeEach` and the body share the
test budget, including runtime updates.
A deadline terminates the subprocess, including synchronous runaway code, before
any retry starts. A terminated process cannot run remaining JavaScript cleanup;
ordinary failures await fixture and hook cleanup before restarting.
`defineConfig` is identity and `devices[...]` returns an empty descriptor.

### `playwright.config` + CLI entry

`bin/turbo-surf-test.mjs` (also installed as the `turbo-surf-test` bin by the
npm launcher) reads a `playwright.config.{ts,mts,js,mjs,cjs}` and runs each
project as its own `node --import register.mjs --test` sweep:

```sh
npx --yes --package turbo-surf turbo-surf-test
npx --yes --package turbo-surf turbo-surf-test --config pw.config.mjs --project chrome --reporter list
# In a source checkout, use the exact local runner instead:
node rust/playwright-shim/bin/turbo-surf-test.mjs --config pw.config.mjs
```

- **`projects`** — each one runs serially; `project.use` is merged over the
  top-level `use` and forwarded via `TURBO_PW_USE` + the existing
  `TURBO_SHIM_*` env (so `baseURL`/`locale`/`userAgent`/`testIdAttribute`
  land in `BrowserContext` and the `baseURL` fixture). `testInfo.project`
  reports the project name + merged `use`.
- **`workers`** — positive integers or integer percentages control file
  concurrency. The default is 50% of logical CPUs, rounded down with a minimum
  of one; a project limit cannot exceed the global cap. The runner forwards the
  resolved value to Node's `--test-concurrency`. This is a config option, not a
  supported `--workers` CLI argument.
- **`reporter`** — `list`/`spec`/`tap`/`dot` map to node:test's built-ins;
  `html` captures TAP and writes a minimal `playwright-report.html` (override
  path with `[['html', { outputFile: … }]]`).
- **`webServer`** — spawn, poll `url` (or `http://127.0.0.1:${port}`) until it
  responds, tear down at the end. Arrays are supported;
  `reuseExistingServer: true` skips the spawn if a server is already answering.
- **`testDir` / `testMatch` / `testIgnore`** — resolved per project; the default
  match is `**/*.@(spec|test).@(ts|mts|js|mjs|cjs)` and the default ignore is
  `**/node_modules/**`.

`.ts` configs/specs need a Node that strips types inline (Node 23+, or Node 22
with `--experimental-strip-types`); the shim doesn't ship its own TS loader.
Browser-only reporters (`junit`/the real Playwright HTML trace viewer),
sharding and `testConfig.webServer.stdout` capture are not
implemented.

## Optional future perf lever (documented, not built)

The napi seam is string-in/string-out and the addon caches the last parse per
thread, so a crossing on an unchanged page is a marshal + op, not a re-parse.
`node_snapshot(html, node)` already batches the boolean/text/role accessor reads
into **one** crossing so an `expect(locator)` chain doesn't cross 3×. A further
lever — **not built**, because e2e is network-bound — would be a
`node_snapshot`-style batch for the attribute/class/CSS matchers (which still
cross per-name, as there's no attribute-map iterator on the seam).


### CLI runtime capabilities

The `turbo-surf-test` CLI requires Node.js 20.14+ or 22+ for completed-test
worker shutdown (`--test-force-exit`). Configured `grepInvert` requires Node.js
22.1+ (`--test-skip-pattern`). Earlier runtimes receive a clear error before
web servers start; the package's launcher remains available on Node.js 20+.

### Retained handles

`evaluateHandle`, `waitForFunction`, `waitForSelector` and locator `elementHandle` return genuine realm-owned handles. Handle access can open a retained realm after `waitUntil: "commit"`; values are not copied into JSON wrappers. `jsonValue()` serializes the current value, while `getProperty`, `getProperties` and `evaluateHandle` retain new references. Dispose handles when no longer needed. Passing a handle to a different page or frame rejects. Element reads preserve the exact node even after detachment; actions reject detached nodes.

Console argument handles belong to the emitting frame. The native queue retains up to 1000 undelivered messages; eviction releases their argument references. Delivered argument handles remain live until disposed or their execution context is destroyed. Messages drained without a console listener release their references automatically.

### Configured geolocation

`newContext({ permissions: ["geolocation"], geolocation: { latitude: 40, longitude: -74 } })`
applies the grant and coordinates before page scripts. Accuracy defaults to zero.
`grantPermissions(names, { origin })` accumulates grants for that origin;
`clearPermissions()` removes all configured grants. `setGeolocation(null)` makes
the configured sensor unavailable. Coordinates and grants remain private to the
context and update existing live tabs and frames.

Without a grant, `permissions.query({ name: "geolocation" })` reports `prompt`
(or `denied` when a secure-context or Permissions Policy check blocks it).
This engine has no prompt UI: position requests without a grant asynchronously
report `PERMISSION_DENIED`; granted requests without coordinates report
`POSITION_UNAVAILABLE`. A zero acquisition timeout reports `TIMEOUT`. Watches
observe configured position changes, not a physical device, and stop on
permission denial, explicit cancellation or document retirement.

Native document-group history stores structured-clone state and supports driver traversal and guest `history.back()`, `history.forward()`, and `history.go()` across documents. The Navigation API supports entry inspection and traversal within the current document group. Cross-document `navigation.back()` and `navigation.forward()` reject both result promises with `NotSupportedError`; use History or driver traversal for that boundary. This does not provide full Navigation API parity.

Native auxiliary resource policy separates `maxNavigationUrlBytes` (guest network
navigation admission) from `maxHistoryUrlBytes` (retained history URL metadata,
16 KiB by default). Initial host documents, same-document state mutations and
cross-document history commits remain subject to the history metadata bound.

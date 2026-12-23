# Forced-colors media in 0.8.11

The native engine can select authored CSS using a host-owned forced-colors
preference. This covers media queries, live CSS/layout and synthetic capture.
It does not add an operating-system high-contrast palette or automatic color
replacement.

## Set the preference

`forcedColors` accepts `"active"`, `"none"` or `null`. Other strings,
booleans and numbers reject before the setting is committed.

| Value | Meaning |
| --- | --- |
| `"active"` | Match the active forced-colors branch. |
| `"none"` | Match the inactive branch. |
| `null` | Clear explicit emulation and read host capability. Unknown stays unknown. |

Rust callers set these values through `BrowserStorage::configure_emulation`.
The NAPI capture options JSON accepts the same `forcedColors` field alongside
`colorScheme`. Legacy raw, CSS and asset PNG/SVG screenshot functions read host
preferences; use the capture-options API for an explicit override.

The Playwright facade accepts the setting on a context and on
`page.emulateMedia`:

```js
const context = await browser.newContext({
  forcedColors: "none",
  colorScheme: "light",
});
const page = await context.newPage();
await page.emulateMedia({ forcedColors: "active" });
await page.screenshot({ path: "active.png" });
await page.emulateMedia({ forcedColors: "none" });
```

A page setting overrides its context. A page `null` resets to host capability;
`undefined` inherits the context value. Omitting a key from a later
`emulateMedia` call leaves the existing page override intact. Contexts keep
separate preferences. A rejected native configuration restores the prior page
setting.

## Shared query and capture behavior

The native media provider uses typed context state and captured capabilities,
rather than a page replacement of `matchMedia`. Replacing that public function
does not choose the host preference. Supported media-query syntax, live
computed styles and geometry use the owning document's effective environment.

PNG/SVG capture, mask geometry, prepared scenes and resource planning use the
same effective media selection. The MCP capture path uses its native browsing
storage; the facade passes the same options JSON to resource planning and
scene preparation. Explicit none → active → none changes therefore select the
corresponding CSS and capture branch. A native prepared scene is immutable;
construct a new scene for a different preference.

A simple supported control is a white 100×36 button with no border, plus:

```css
@media (forced-colors: active) {
  button { border: 1px solid black; }
}
```

Active emulation selects that authored black border. It does not replace the
button's colors with a system palette. Palette mapping, system-color fidelity
and complete operating-system high-contrast presentation are outside this
contract.

## Unavailable host capability

A host may have no forced-colors reader. Without an explicit override, the
source-aware capture guard parses actual stylesheet and media conditions. It
rejects when active versus inactive could select a different branch. Negation,
including `not (forced-colors: active)`, cannot turn unknown into a false
inactive answer.

A source with no relevant forced-colors condition can still render. A condition
that cannot affect the current screen/viewport branch does not require this
capability merely because its text mentions forced-colors. An unavailable
capability is reported as an error; it is not silently treated as `"none"`.
Query parsing for this guard does not imply complete static painting support
for every escaped HTML media-attribute form.

## Deferred CSSOM/export robustness

General resilience of CSSOM export and geometry to a hostile page-global
`String` replacement remains deferred in
[Surf #640](https://github.com/miaskiewicz/turbo-surf/issues/640), blocked by
[Turbo-DOM #694](https://github.com/miaskiewicz/turbo-dom/issues/694).
The supported media-query provider does not establish that broader cross-product.

The separate public `CSSMediaRule.conditionText` control reproduces on a verified
pre-#637 addon using the published Turbo-DOM 0.8.11 source
`e3b04b9aa37568f809c7b235343d30e0ee8a509c`. After replacing global `String`
with a counter that throws, the old addon reports `guest String called` and one
guest call. Chrome 156.0.8078.4 returns the unchanged condition text with zero
guest calls. Both controls restore `String` before result serialization.

The original failed combined control, old-addon result and independent Chrome
result remain saved under
`.evidence/media-crawl-637-625-20261223/`, including
`forced-colors-r10-failed.rs`, `rust-r10/native/native-media.log`,
`css-string-producer-control.json` and `css-string-chrome-control.json`.
The producer issue records the exact repro and source identity. Do not suppress
the exception or temporarily repair page globals during capture. The combined
geometry/export control needs a verified producer fix and fresh downstream
validation.

See the [release evidence](evidence/media-crawl-0811.json) for exact source,
test results, authored coverage and remaining limits. This is not a
full-repository coverage claim.

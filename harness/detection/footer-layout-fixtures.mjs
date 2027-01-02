import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { isAbsolute } from "node:path";
import { pngPixels } from "../hotpath/png-pixels.mjs";

export const FOOTER_VIEWPORT = { width: 400, height: 220 };
const WHITE = [255, 255, 255];
const RED = [255, 0, 0];
const BLUE = [0, 0, 255];
const inputs = [
  {
    name: "original-percent-quirks",
    doctype: "",
    root: "100%",
    shadow: "",
    overflow: false,
    grow: false,
  },
  {
    name: "percent-standards",
    doctype: "<!doctype html>",
    root: "100%",
    shadow: "",
    overflow: false,
    grow: false,
  },
  {
    name: "percent-source-recording",
    doctype: "<!doctype html>",
    root: "100%",
    shadow: "box-shadow:0 0 1px red;",
    overflow: false,
    grow: false,
  },
  {
    name: "definite-pixel-roots",
    doctype: "<!doctype html>",
    root: "220px",
    shadow: "",
    overflow: false,
    grow: false,
  },
  {
    name: "full-page-content-overflow",
    doctype: "<!doctype html>",
    root: "100%",
    shadow: "",
    overflow: true,
    grow: false,
  },
  {
    name: "flex-main-minimum-overflows-container",
    doctype: "<!doctype html>",
    root: "100%",
    shadow: "",
    overflow: false,
    grow: true,
  },
];

export const FOOTER_CASES = inputs.map((input) => ({
  name: input.name,
  html: `${input.doctype}<style>html,body{height:${input.root};margin:0;background:white}.page{height:100%;display:flex;flex-direction:column}main{flex:1;${input.grow ? "min-height:500px;" : ""}}footer{height:40px;flex-shrink:0;background:red;${input.shadow}}.overflow{height:300px;background:blue}</style><div class=page><main>hello</main><footer id=footer></footer></div>${input.overflow ? "<div class=overflow></div>" : ""}`,
  rect: [0, input.grow ? 500 : 180, 400, 40],
  fullHeight: input.grow ? 540 : input.overflow ? 520 : 220,
  viewportPixels: [
    [5, 20, WHITE],
    [5, 200, input.grow ? WHITE : RED],
  ],
  fullPixels: input.grow
    ? [
        [5, 20, WHITE],
        [5, 480, WHITE],
        [5, 520, RED],
      ]
    : input.overflow
      ? [
          [5, 20, WHITE],
          [5, 200, RED],
          [5, 500, BLUE],
        ]
      : [
          [5, 20, WHITE],
          [5, 200, RED],
        ],
}));

// Explicit path and hash prevent a stale packaged/dev addon from passing this gate.
export function requireFooterAddon() {
  const path = process.env.TURBO_SURF_NAPI_PATH;
  const expected = process.env.TURBO_SURF_NAPI_SHA256;
  assert.ok(path && isAbsolute(path), "Set TURBO_SURF_NAPI_PATH to the fresh absolute .node path");
  assert.match(
    expected ?? "",
    /^[a-f0-9]{64}$/,
    "Set TURBO_SURF_NAPI_SHA256 from that built artifact",
  );
  assert.equal(createHash("sha256").update(readFileSync(path)).digest("hex"), expected);
  const native = createRequire(import.meta.url)(path);
  assert.equal(native.version(), "0.8.11");
  return native;
}

export function footerRect() {
  const rect = document.querySelector("#footer").getBoundingClientRect();
  return [rect.x, rect.y, rect.width, rect.height];
}

export function assertFooterPixels(png, fixture, fullPage) {
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  const image = pngPixels(png);
  assert.equal(image.width, FOOTER_VIEWPORT.width, fixture.name);
  assert.equal(image.height, fullPage ? fixture.fullHeight : FOOTER_VIEWPORT.height, fixture.name);
  const observations = [];
  for (const [x, y, expected] of fullPage ? fixture.fullPixels : fixture.viewportPixels) {
    assert.ok(x < image.width && y < image.height, `${fixture.name}: sample must be in image`);
    const actual = image.pixel(x, y).slice(0, 3);
    assert.deepEqual(actual, expected, `${fixture.name} fullPage=${fullPage} pixel(${x},${y})`);
    observations.push({ x, y, rgb: actual });
  }
  return { width: image.width, height: image.height, pixels: observations };
}

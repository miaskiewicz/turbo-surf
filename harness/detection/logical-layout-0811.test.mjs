import assert from "node:assert/strict";
import test from "node:test";
import { pngPixels } from "../hotpath/png-pixels.mjs";
import {
  LAYOUT_VIEWPORT,
  assertPixels,
  layoutRects,
  requireLayoutAddon,
} from "./layout-0811-fixtures.mjs";
import {
  LOGICAL_CASES,
  LOGICAL_MUTATION,
  LOGICAL_MUTATION_STAGES,
  LOGICAL_ORACLE,
  LOGICAL_RED_PNG,
  LOGICAL_RED_URL,
} from "./logical-layout-0811-fixtures.mjs";

// This pure cohort can run without loading the native addon.
test("logical layout fixtures keep independent geometry and valid pixel resources", () => {
  assert.equal(LOGICAL_ORACLE.browser, "158.0.8127.88");
  assert.equal(new Set(LOGICAL_CASES.map((fixture) => fixture.name)).size, 13);
  assert.deepEqual(LOGICAL_CASES[0].rects, [
    ["logical-size", 0, 0, 52, 52],
    ["physical-size", 0, 52, 52, 52],
    ["logical-inset", 90, 110, 20, 20],
    ["physical-inset", 90, 150, 20, 20],
  ]);
  const image = pngPixels(LOGICAL_RED_PNG);
  assert.equal(image.width, 8);
  assert.equal(image.height, 8);
  assert.deepEqual(image.pixel(7, 7).slice(0, 3), [255, 0, 0]);
  for (const fixture of [...LOGICAL_CASES, LOGICAL_MUTATION, ...LOGICAL_MUTATION_STAGES]) {
    assert.ok(fixture.rects.length > 0, fixture.name);
    assert.ok(fixture.pixels.length >= 4, fixture.name);
    for (const [x, y, rgb] of fixture.pixels) {
      assert.ok(x >= 0 && x < 400 && y >= 0 && y < 220, fixture.name);
      assert.equal(rgb.length, 3);
    }
  }
});

function staticPixels(native, html, fixture) {
  const assets = { [LOGICAL_RED_URL]: LOGICAL_RED_PNG };
  assertPixels(
    native.screenshotWithAssets(
      html,
      "",
      assets,
      LAYOUT_VIEWPORT.width,
      LAYOUT_VIEWPORT.height,
      false,
    ),
    fixture,
  );
  assertPixels(
    native.screenshotCapture(
      html,
      "",
      assets,
      LAYOUT_VIEWPORT.width,
      LAYOUT_VIEWPORT.height,
      JSON.stringify({ fullPage: false }),
    ),
    fixture,
  );
}
async function withLogicalPage(fixture, run) {
  const native = requireLayoutAddon();
  const id = await native.liveOpen(
    fixture.html,
    "https://logical.test/",
    undefined,
    undefined,
    undefined,
    JSON.stringify({ viewport: [LAYOUT_VIEWPORT.width, LAYOUT_VIEWPORT.height] }),
  );
  try {
    await run(native, id);
  } finally {
    native.liveClose(id);
  }
}
function read(native, id) {
  return JSON.parse(native.liveReadSnapshot(id, `return (${layoutRects.toString()})();`));
}
for (const fixture of LOGICAL_CASES) {
  test(`native logical geometry and both static raster entry paths: ${fixture.name}`, async () => {
    await withLogicalPage(fixture, async (native, id) => {
      assert.deepEqual(read(native, id).value, fixture.rects, fixture.name);
      // Original static HTML remains independent from live snapshot serialization.
      staticPixels(native, fixture.html, fixture);
    });
  });
}
test("native logical live mutation invalidates warm geometry and recaptured static pixels", async () => {
  await withLogicalPage(LOGICAL_MUTATION, async (native, id) => {
    const first = read(native, id);
    assert.deepEqual(first.value, LOGICAL_MUTATION.rects);
    staticPixels(native, first.html, LOGICAL_MUTATION);
    for (const stage of LOGICAL_MUTATION_STAGES) {
      await native.liveEval(
        id,
        `document.querySelector('#c').style.cssText=${JSON.stringify(stage.style)};`,
      );
      const changed = read(native, id);
      assert.deepEqual(changed.value, stage.rects, stage.name);
      staticPixels(native, changed.html, stage);
    }
  });
});

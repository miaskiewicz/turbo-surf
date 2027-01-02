import assert from "node:assert/strict";
import test from "node:test";
import {
  LAYOUT_VIEWPORT,
  assertPixels,
  layoutRects,
  requireLayoutAddon,
} from "../../harness/detection/layout-0811-fixtures.mjs";
import {
  LOGICAL_CASES,
  LOGICAL_MUTATION,
  LOGICAL_MUTATION_STAGES,
} from "../../harness/detection/logical-layout-0811-fixtures.mjs";

requireLayoutAddon();
const { newPage } = await import("./index.mjs");
async function check(page, fixture) {
  assert.deepEqual(await page.evaluate(layoutRects), fixture.rects, fixture.name);
  assertPixels(await page.screenshot({ fullPage: false, scale: "css" }), fixture);
}
for (const fixture of LOGICAL_CASES) {
  test(`shim logical geometry and actual screenshot boundaries: ${fixture.name}`, async () => {
    const page = newPage({ viewport: LAYOUT_VIEWPORT, deviceScaleFactor: 1 });
    try {
      await page.setContent(fixture.html);
      await check(page, fixture);
    } finally {
      await page.close();
    }
  });
}
test("shim logical style direction and writing mode mutate after warm screenshot", async () => {
  const page = newPage({ viewport: LAYOUT_VIEWPORT, deviceScaleFactor: 1 });
  try {
    await page.setContent(LOGICAL_MUTATION.html);
    await check(page, LOGICAL_MUTATION);
    for (const stage of LOGICAL_MUTATION_STAGES) {
      await page.evaluate((style) => {
        document.querySelector("#c").style.cssText = style;
      }, stage.style);
      await check(page, stage);
    }
  } finally {
    await page.close();
  }
});

import assert from "node:assert/strict";
import test from "node:test";
import {
  FOOTER_CASES,
  FOOTER_VIEWPORT,
  assertFooterPixels,
  footerRect,
  requireFooterAddon,
} from "../../harness/detection/footer-layout-fixtures.mjs";

requireFooterAddon();
const { newPage } = await import("./index.mjs");
for (const fixture of FOOTER_CASES) {
  test(`shim footer geometry and actual screenshot pixels: ${fixture.name}`, async () => {
    const page = newPage({ viewport: FOOTER_VIEWPORT, deviceScaleFactor: 1 });
    try {
      await page.setContent(fixture.html);
      assert.deepEqual(await page.evaluate(footerRect), fixture.rect, fixture.name);
      for (const fullPage of [false, true]) {
        assertFooterPixels(await page.screenshot({ fullPage, scale: "css" }), fixture, fullPage);
      }
    } finally {
      await page.close();
    }
  });
}

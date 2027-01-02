import assert from "node:assert/strict";
import test from "node:test";
import {
  FOOTER_CASES,
  FOOTER_VIEWPORT,
  assertFooterPixels,
  footerRect,
  requireFooterAddon,
} from "./footer-layout-fixtures.mjs";

const native = requireFooterAddon();
for (const fixture of FOOTER_CASES) {
  test(`native addon footer geometry and actual raster pixels: ${fixture.name}`, async () => {
    const session = await native.liveOpen(
      fixture.html,
      "https://footer.test/",
      undefined,
      undefined,
      undefined,
      JSON.stringify({ viewport: [FOOTER_VIEWPORT.width, FOOTER_VIEWPORT.height] }),
    );
    try {
      const captured = JSON.parse(
        native.liveReadSnapshot(session, `return (${footerRect.toString()})();`),
      );
      assert.deepEqual(captured.value, fixture.rect, fixture.name);
      for (const fullPage of [false, true]) {
        const legacy = native.screenshotWithAssets(
          captured.html,
          "",
          {},
          FOOTER_VIEWPORT.width,
          FOOTER_VIEWPORT.height,
          fullPage,
        );
        assertFooterPixels(legacy, fixture, fullPage);
        const prepared = native.screenshotCapture(
          captured.html,
          "",
          {},
          FOOTER_VIEWPORT.width,
          FOOTER_VIEWPORT.height,
          JSON.stringify({ fullPage }),
        );
        assertFooterPixels(prepared, fixture, fullPage);
      }
    } finally {
      native.liveClose(session);
    }
  });
}

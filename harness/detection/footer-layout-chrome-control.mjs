// Offline Chrome control uses the repository oracle wrapper and the same fixtures.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import {
  FOOTER_CASES,
  FOOTER_VIEWPORT,
  assertFooterPixels,
  footerRect,
} from "./footer-layout-fixtures.mjs";

assert.ok(
  process.env.PLAYWRIGHT_CORE,
  "Set PLAYWRIGHT_CORE to the installed absolute package path",
);
assert.ok(
  process.env.TURBO_CHROME_HEADLESS,
  "Set TURBO_CHROME_HEADLESS to the frozen Chrome control binary",
);
const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT_CORE);
const browser = await chromium.launch({
  executablePath: fileURLToPath(new URL("../../scripts/agent/oracle.sh", import.meta.url)),
  headless: true,
});
const results = [];
try {
  for (const fixture of FOOTER_CASES) {
    const page = await browser.newPage({ viewport: FOOTER_VIEWPORT, deviceScaleFactor: 1 });
    try {
      await page.setContent(fixture.html);
      const geometry = await page.evaluate(footerRect);
      assert.deepEqual(geometry, fixture.rect, fixture.name);
      const captures = [];
      for (const fullPage of [false, true]) {
        captures.push({
          fullPage,
          ...assertFooterPixels(await page.screenshot({ fullPage }), fixture, fullPage),
        });
      }
      results.push({ name: fixture.name, geometry, captures });
    } finally {
      await page.close();
    }
  }
  console.log(
    JSON.stringify(
      { browser: await browser.version(), viewport: FOOTER_VIEWPORT, cases: results },
      null,
      2,
    ),
  );
} finally {
  await browser.close();
}

// Independent offline controls for the exact forced-colors button reduction.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import {
  FORCED_BUTTON,
  MEDIA_VIEWPORT,
  assertForcedButton,
} from "./forced-colors-0811-fixtures.mjs";
const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT_CORE);
const oracle = fileURLToPath(new URL("../../scripts/agent/oracle.sh", import.meta.url));
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const browser = await chromium.launch({ executablePath: oracle, headless: true });
const results = [];
try {
  const page = await browser.newPage({
    viewport: MEDIA_VIEWPORT,
    deviceScaleFactor: 1,
    colorScheme: "light",
  });
  for (const forcedColors of ["none", "active", "none"]) {
    await page.emulateMedia({ forcedColors });
    await page.setContent(FORCED_BUTTON);
    const observed = await page.evaluate(() => ({
      queries: Object.fromEntries(
        [
          "(forced-colors:active)",
          "(forced-colors:none)",
          "(forced-colors)",
          "(made-up:yes)",
          "not (made-up:yes)",
          "(forced-colors:invalid)",
          "not (forced-colors:invalid)",
          "(display-mode:invalid)",
          "not (display-mode:invalid)",
          "(forced\\2d colors:active)",
          "(forced-colors:active) and (display-mode:browser)",
        ].map((query) => [query, matchMedia(query).matches]),
      ),
      border: getComputedStyle(document.querySelector("button")).borderLeftWidth,
    }));
    const png = await page.screenshot({ fullPage: false });
    assertForcedButton(png, forcedColors === "active");
    assert.equal(observed.border, forcedColors === "active" ? "1px" : "0px");
    assert.equal(observed.queries["(forced-colors:active)"], forcedColors === "active");
    assert.equal(observed.queries["not (made-up:yes)"], false);
    results.push({ forcedColors, ...observed, pngSha256: sha(png) });
  }
  await page.close();
  console.log(
    JSON.stringify(
      {
        browser: await browser.version(),
        viewport: MEDIA_VIEWPORT,
        dpr: 1,
        colorScheme: "light",
        oracleSha256: sha(readFileSync(oracle)),
        executableSha256: sha(readFileSync(process.env.TURBO_CHROME_HEADLESS)),
        fixtureSha256: sha(FORCED_BUTTON),
        cases: results,
      },
      null,
      2,
    ),
  );
} finally {
  await browser.close();
}

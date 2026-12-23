// Offline controls for #635 geometry and #636 logical geometry/paint.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import {
  FIXED_CONTAINING_CASES,
  FIXED_SCROLL_HTML,
  LAYOUT_VIEWPORT,
  assertPixels,
  layoutRects,
} from "./layout-0811-fixtures.mjs";
import {
  LOGICAL_CASES,
  LOGICAL_MUTATION,
  LOGICAL_MUTATION_STAGES,
} from "./logical-layout-0811-fixtures.mjs";

const chromePath = process.env.TURBO_CHROME_HEADLESS;
assert.ok(
  chromePath && isAbsolute(chromePath),
  "Set TURBO_CHROME_HEADLESS to the frozen absolute browser path",
);
assert.ok(
  process.env.PLAYWRIGHT_CORE && isAbsolute(process.env.PLAYWRIGHT_CORE),
  "Set PLAYWRIGHT_CORE to the installed absolute package path",
);
const oracle = fileURLToPath(new URL("../../scripts/agent/oracle.sh", import.meta.url));
const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT_CORE);
const digest = (data) => createHash("sha256").update(data).digest("hex");
const browser = await chromium.launch({ executablePath: oracle, headless: true });
const results = [];
async function withPage(html, run) {
  const page = await browser.newPage({
    viewport: LAYOUT_VIEWPORT,
    deviceScaleFactor: 1,
    colorScheme: "light",
  });
  try {
    await page.setContent(html);
    await run(page);
  } finally {
    await page.close();
  }
}
async function check(page, fixture, expected = fixture.rects) {
  const geometry = await page.evaluate(layoutRects);
  assert.deepEqual(geometry, expected, fixture.name);
  const png = await page.screenshot({ fullPage: false, scale: "css" });
  const pixels = assertPixels(png, fixture);
  results.push({
    name: fixture.name,
    geometry,
    ...pixels,
    screenshotSha256: digest(png),
    actualDomSha256: digest(await page.content()),
  });
}
async function fixedMutation() {
  await withPage(FIXED_CONTAINING_CASES[1].html, async (page) => {
    await check(page, FIXED_CONTAINING_CASES[1]);
    await page.evaluate(() => {
      document.getElementById("parent").style.transform = "translate(20px,30px)";
      document.getElementById("child").style.left = "25px";
      document.getElementById("child").style.top = "17px";
    });
    await check(page, {
      name: "fixed-live-mutation",
      rects: [
        ["parent", 60, 60, 100, 80],
        ["child", 85, 77, 20, 10],
        ["unrelated", 0, 0, 400, 18],
      ],
      pixels: [
        [90, 80, [255, 0, 0]],
        [60, 60, [255, 255, 255]],
      ],
    });
  });
}
async function fixedScroll() {
  await withPage(FIXED_SCROLL_HTML, async (page) => {
    assert.deepEqual(await page.evaluate(layoutRects), [
      ["parent", 50, 50, 100, 80],
      ["child", 140, 97, 20, 10],
    ]);
    await page.evaluate(() => {
      document.getElementById("parent").scrollTop = 20;
    });
    await check(page, {
      name: "fixed-owner-scroll-clipping",
      rects: [
        ["parent", 50, 50, 100, 80],
        ["child", 140, 77, 20, 10],
      ],
      pixels: [
        [145, 80, [255, 0, 0]],
        [155, 80, [255, 255, 255]],
      ],
    });
    const hits = await page.evaluate(() => [
      document.elementFromPoint(145, 80)?.id,
      document.elementFromPoint(155, 80)?.id,
    ]);
    assert.equal(hits[0], "child");
    assert.notEqual(hits[1], "child");
    results.at(-1).hits = hits;
  });
}
async function logicalMutation() {
  await withPage(LOGICAL_MUTATION.html, async (page) => {
    await check(page, LOGICAL_MUTATION);
    for (const stage of LOGICAL_MUTATION_STAGES) {
      await page.evaluate((style) => {
        document.querySelector("#c").style.cssText = style;
      }, stage.style);
      await check(page, stage);
    }
  });
}
try {
  for (const fixture of FIXED_CONTAINING_CASES) {
    await withPage(fixture.html, (page) => check(page, fixture, fixture.chromeRects));
  }
  for (const fixture of LOGICAL_CASES) {
    await withPage(fixture.html, (page) => check(page, fixture));
  }
  await fixedMutation();
  await fixedScroll();
  await logicalMutation();
  console.log(
    JSON.stringify(
      {
        browser: await browser.version(),
        executable: realpathSync(chromePath),
        executableSha256: digest(readFileSync(chromePath)),
        oracle,
        oracleSha256: digest(readFileSync(oracle)),
        platform: process.platform,
        architecture: process.arch,
        viewport: LAYOUT_VIEWPORT,
        deviceScaleFactor: 1,
        colorScheme: "light",
        sourceSha256: Object.fromEntries(
          [
            "layout-0811-fixtures.mjs",
            "logical-layout-0811-fixtures.mjs",
            "layout-0811-chrome-control.mjs",
          ].map((name) => [
            name,
            digest(readFileSync(fileURLToPath(new URL(name, import.meta.url)))),
          ]),
        ),
        originalFontDifference:
          "Unspecified normal text: Chrome18px; native18.5px. Owner/child geometry is exact. Pinned16px/18px Arial control is exact.",
        fixedPaintScope:
          "Chrome fixed pixels are controls; current native static fixed-owner paint is a separate known limitation, not #635 geometry acceptance.",
        cases: results,
      },
      null,
      2,
    ),
  );
} finally {
  await browser.close();
}

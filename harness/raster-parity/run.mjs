import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { chromium } from "playwright";
import { newPage } from "../../rust/playwright-shim/index.mjs";
import { cases, measure, geometryDiff } from "./cases.mjs";
import { pixelDiff } from "./pixels.mjs";
import { fixtures, startServer } from "./server.mjs";

const native = createRequire(import.meta.url)("../../rust/crates/turbo-surf-napi/index.js");
const output = resolve(process.env.PARITY_OUTPUT ?? "/tmp/turbo-surf-raster-parity");
const widths = (process.env.PARITY_WIDTHS ?? "1440,768,390").split(",").map(Number);
const pixelBudget = Number(process.env.PARITY_MAX_CHANGED_FRACTION ?? 0);
const selected = cases.filter(
  (entry) => !process.env.PARITY_CASE || entry.name === process.env.PARITY_CASE,
);
if (!selected.length) throw new Error("PARITY_CASE did not select a fixture");
if (!Number.isFinite(pixelBudget) || pixelBudget < 0 || pixelBudget > 1)
  throw new Error("PARITY_MAX_CHANGED_FRACTION must be between 0 and 1");
if (
  !widths.length ||
  widths.some((width) => !Number.isInteger(width) || width < 1 || width > 16384)
)
  throw new Error("PARITY_WIDTHS must contain integer widths from 1 to 16384");
async function nativeAssets(html) {
  const entries = await Promise.all(
    native.imageUrls(html).map(async (url) => [url, await readFile(resolve(fixtures, `.${url}`))]),
  );
  return Object.fromEntries(entries);
}

async function capture(browser, url, width, selectors) {
  const page = await browser.newPage({ viewport: { width, height: 1000 }, deviceScaleFactor: 1 });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.route("**/*", (route) =>
    new URL(route.request().url()).origin === new URL(url).origin
      ? route.continue()
      : route.abort(),
  );
  try {
    await page.goto(url, { waitUntil: "networkidle" });
    await page.evaluate(() => document.fonts.ready);
    return { png: await page.screenshot(), boxes: await page.evaluate(measure, selectors), errors };
  } finally {
    await page.close();
  }
}

async function compare(browser, origin, entry, width) {
  const html = await readFile(resolve(fixtures, `${entry.name}.html`), "utf8");
  const chrome = await capture(browser, `${origin}/${entry.name}.html`, width, entry.selectors);
  const surf = newPage({ viewport: { width, height: 1000 } });
  let boxes;
  let png;
  try {
    await surf.goto(`${origin}/${entry.name}.html`, { waitUntil: "load" });
    // Capture the static path before the geometry read opens a JS isolate.
    png = await surf.screenshot();
    boxes = await surf.evaluate(measure, entry.selectors);
  } finally {
    await surf.close();
  }
  const direct = native.screenshotCapture(
    html,
    "",
    await nativeAssets(html),
    width,
    1000,
    JSON.stringify({ systemFonts: true }),
    "{}",
  );
  const pixels = pixelDiff(chrome.png, png);
  const directPixels = pixelDiff(chrome.png, direct);
  const stem = `${entry.name}-${width}`;
  await Promise.all([
    writeFile(resolve(output, `${stem}-chromium.png`), chrome.png),
    writeFile(resolve(output, `${stem}-turbo-surf.png`), png),
    writeFile(resolve(output, `${stem}-direct-raster.png`), direct),
    writeFile(resolve(output, `${stem}-diff.png`), pixels.png),
  ]);
  const differences = geometryDiff(chrome.boxes, boxes);
  console.log(
    `${stem}: ${differences.length} geometry differences; ${(pixels.changedFraction * 100).toFixed(2)}% pixels`,
  );
  return {
    name: entry.name,
    width,
    source: entry.source,
    fixtureSha256: createHash("sha256").update(html).digest("hex"),
    geometryDifferences: differences,
    chromium: chrome.boxes,
    turboSurf: boxes,
    changedFraction: pixels.changedFraction,
    meanChannelError: pixels.meanChannelError,
    directRasterChangedFraction: directPixels.changedFraction,
    chromiumErrors: chrome.errors,
  };
}

await mkdir(output, { recursive: true });
const server = await startServer();
let browser;
try {
  browser = await chromium.launch({
    executablePath: process.env.TURBO_SURF_CHROME_PATH,
    headless: true,
  });
  const results = [];
  for (const entry of selected) {
    for (const width of widths) {
      results.push(await compare(browser, server.origin, entry, width));
    }
  }
  await writeFile(
    resolve(output, "results.json"),
    `${JSON.stringify(
      {
        browser: browser.version(),
        nativeVersion: native.version(),
        nativeArtifactSha256: createHash("sha256")
          .update(
            await readFile(
              Object.keys(createRequire(import.meta.url).cache).find(
                (path) => path.endsWith(".node") && path.includes("turbo-surf"),
              ),
            ),
          )
          .digest("hex"),
        cargoLockSha256: createHash("sha256")
          .update(await readFile(new URL("../../rust/Cargo.lock", import.meta.url)))
          .digest("hex"),
        viewportHeight: 1000,
        deviceScale: 1,
        results,
      },
      null,
      2,
    )}\n`,
  );
  console.log(`Evidence: ${output}`);
  if (
    process.argv.includes("--assert") &&
    results.some(
      (result) =>
        result.geometryDifferences.length ||
        result.chromiumErrors.length ||
        result.changedFraction > pixelBudget,
    )
  )
    process.exitCode = 1;
} finally {
  await browser?.close();
  await server.close();
}

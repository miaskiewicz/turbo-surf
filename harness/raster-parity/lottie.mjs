import { mkdir, writeFile, readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { createHash } from "node:crypto";
import { chromium } from "playwright";
import { newPage } from "../../rust/playwright-shim/index.mjs";
import { startServer } from "./server.mjs";
import { pixelDiff } from "./pixels.mjs";

const output = resolve(process.env.PARITY_OUTPUT ?? "/tmp/turbo-surf-raster-parity");
const server = await startServer();
let browser;
await mkdir(output, { recursive: true });

async function inspect(page, name) {
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  let state;
  let capabilities;
  try {
    await page.goto(`${server.origin}/lottie-player.html`, { waitUntil: "load", timeout: 20000 });
    capabilities = await page.evaluate(() => {
      const result = { imageDataType: typeof ImageData };
      try {
        const image = new ImageData(new Uint8ClampedArray([1, 2, 3, 255]), 1, 1);
        result.constructed = [image.width, image.height, ...image.data];
      } catch (error) {
        result.error = String(error);
      }
      return result;
    });
    // Both engines pump their actual event loop through page.evaluate.
    const deadline = Date.now() + 10000;
    do {
      state = await page.evaluate(() => window.__lottieProbe);
      if (state?.status === "ready" || state?.error) break;
      await new Promise((done) => setTimeout(done, 50));
    } while (Date.now() < deadline);
    const png = await page.screenshot();
    await writeFile(resolve(output, `lottie-${name}.png`), png);
    return { state, capabilities, errors, png };
  } catch (error) {
    return { state, capabilities, errors: [...errors, String(error)] };
  } finally {
    await page.close();
  }
}

try {
  browser = await chromium.launch({
    executablePath: process.env.TURBO_SURF_CHROME_PATH,
    headless: true,
  });
  const chrome = await inspect(
    await browser.newPage({ viewport: { width: 900, height: 900 }, deviceScaleFactor: 1 }),
    "chromium",
  );
  const surf = await inspect(newPage({ viewport: { width: 900, height: 900 } }), "turbo-surf");
  const result = {
    browser: browser.version(),
    chromium: { state: chrome.state, capabilities: chrome.capabilities, errors: chrome.errors },
    turboSurf: { state: surf.state, capabilities: surf.capabilities, errors: surf.errors },
  };
  if (chrome.png && surf.png) {
    const diff = pixelDiff(chrome.png, surf.png);
    await writeFile(resolve(output, "lottie-diff.png"), diff.png);
    result.changedFraction = diff.changedFraction;
  }
  const vendor = resolve(
    process.env.DOTLOTTIE_DIST ?? "../website-global/node_modules/@lottiefiles/dotlottie-web/dist",
  );
  result.vendorSha256 = {};
  for (const file of ["index.js", "dotlottie-player.wasm"]) {
    result.vendorSha256[file] = createHash("sha256")
      .update(await readFile(resolve(vendor, file)))
      .digest("hex");
  }
  await writeFile(resolve(output, "lottie.json"), `${JSON.stringify(result, null, 2)}\n`);
  console.log(JSON.stringify(result, null, 2));
  if (
    process.argv.includes("--assert") &&
    (chrome.state?.status !== "ready" ||
      surf.state?.status !== "ready" ||
      !surf.state?.nonzeroAlpha)
  )
    process.exitCode = 1;
} finally {
  await browser?.close();
  await server.close();
}

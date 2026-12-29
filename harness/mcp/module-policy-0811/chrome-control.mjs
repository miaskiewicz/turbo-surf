#!/usr/bin/env node
// Independent real Chrome admission/execution control. No probe code is injected.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { readFile } from "node:fs/promises";
import { isAbsolute } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";

let stopping = false;
let activeBrowser;
const stop = () => {
  stopping = true;
  activeBrowser?.close().catch(() => {});
};
process.on("SIGTERM", stop);
process.on("SIGINT", stop);

function check(value, message) {
  if (!value) throw new Error(message);
}
function ownedUrl(value) {
  const url = new URL(value);
  check(
    url.protocol === "http:" && url.hostname === "127.0.0.1" && !url.username && !url.password,
    "Control URL must be owned IPv4 loopback HTTP",
  );
  return url.href;
}
async function fileHash(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}
async function input() {
  const parts = [];
  let length = 0;
  for await (const part of process.stdin) {
    length += part.length;
    check(length <= 1024 * 1024, "Control input bound");
    parts.push(part);
  }
  return JSON.parse(Buffer.concat(parts).toString("utf8"));
}
async function state(url) {
  const response = await fetch(ownedUrl(url), { signal: AbortSignal.timeout(2000) });
  check(response.status === 200, "Owned state endpoint failed");
  const text = await response.text();
  check(Buffer.byteLength(text) <= 4 * 1024 * 1024, "Control state bound");
  return JSON.parse(text);
}
async function boundedClose(owner) {
  if (!owner) return;
  let timer;
  try {
    await Promise.race([
      owner.close(),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("Chrome cleanup deadline")), 5000);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}
async function one(browser, item) {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    acceptDownloads: false,
  });
  let page;
  const errors = [],
    requests = [],
    consoleMessages = [],
    failedRequests = [];
  let navigationError = null,
    loadError = null;
  try {
    page = await context.newPage();
    page.on("pageerror", (error) => {
      if (errors.length < 32) errors.push(String(error.message).slice(0, 2048));
    });
    page.on("console", (message) => {
      if (consoleMessages.length < 32)
        consoleMessages.push({ type: message.type(), text: message.text().slice(0, 2048) });
    });
    page.on("requestfailed", (request) => {
      if (failedRequests.length < 64)
        failedRequests.push({ url: request.url(), error: request.failure()?.errorText ?? null });
    });
    page.on("request", (request) => {
      if (requests.length < 256)
        requests.push({
          url: request.url(),
          type: request.resourceType(),
          method: request.method(),
        });
    });
    try {
      await page.goto(ownedUrl(item.url), { waitUntil: "commit", timeout: 5000 });
    } catch (error) {
      navigationError = String(error.message).slice(0, 2048);
    }
    if (!item.cancel) {
      try {
        await page.waitForLoadState("load", { timeout: item.name === "tla-pending" ? 1000 : 3000 });
      } catch (error) {
        loadError = String(error.message).slice(0, 2048);
      }
    }
    const deadline = Date.now() + (item.cancel ? 2500 : 2000);
    let observed;
    do {
      observed = await state(item.stateUrl);
      const counts = new Map();
      for (const row of observed.beacons) counts.set(row.marker, (counts.get(row.marker) ?? 0) + 1);
      const expected = new Map();
      for (const marker of item.run) expected.set(marker, (expected.get(marker) ?? 0) + 1);
      if (
        item.cancel
          ? observed.entered
          : [...expected].every(([key, count]) => counts.get(key) >= count)
      )
        break;
      await sleep(20);
    } while (Date.now() < deadline);
    const beforeClose = observed;
    const document = await page.evaluate(() => ({
      url: location.href,
      baseURI: document.baseURI,
      title: document.title,
      readyState: document.readyState,
      scripts: Array.from(document.scripts)
        .slice(0, 64)
        .map((script) => ({
          rawSrc: script.getAttribute("src"),
          src: script.src,
          type: script.type,
          integrity: script.integrity,
        })),
    }));
    await boundedClose(context);
    const afterClose = await state(item.stateUrl);
    return {
      id: item.id,
      name: item.name,
      navigationError,
      loadError,
      errors,
      consoleMessages,
      failedRequests,
      requests,
      document,
      beforeClose,
      afterClose,
    };
  } catch (error) {
    await boundedClose(context);
    throw error;
  }
}
async function main() {
  const argv = process.argv.slice(2);
  check(
    argv.length === 6 &&
      argv[0] === "--browser" &&
      argv[2] === "--oracle" &&
      argv[4] === "--playwright-module",
    "Expected owned --browser, --oracle and --playwright-module paths",
  );
  const browserPayload = argv[1],
    oracle = argv[3],
    modulePath = argv[5];
  check(
    isAbsolute(browserPayload) && isAbsolute(oracle) && isAbsolute(modulePath),
    "Owned executable/module paths must be absolute",
  );
  await readFile(modulePath);
  await readFile(oracle);
  const payloadSha256 = await fileHash(browserPayload);
  const oracleSha256 = await fileHash(oracle);
  const library = await import(pathToFileURL(modulePath).href);
  const chromium = library.chromium ?? library.default?.chromium;
  check(typeof chromium?.launch === "function", "Actual Playwright Chromium API missing");
  const data = await input();
  check(Array.isArray(data.cases) && data.cases.length <= 64, "Control case bound");
  let browser;
  try {
    browser = await chromium.launch({
      executablePath: oracle,
      env: { ...process.env, TURBO_CHROME_HEADLESS: browserPayload },
      headless: true,
      chromiumSandbox: true,
      timeout: 10000,
    });
    activeBrowser = browser;
    const results = [];
    for (const item of data.cases) {
      check(!stopping, "Control canceled");
      results.push(await one(browser, item));
    }
    check(!stopping, "Control canceled");
    const result = {
      browserVersion: browser.version(),
      browserPayload: { path: browserPayload, sha256: payloadSha256 },
      oracle: { path: oracle, sha256: oracleSha256, environmentKey: "TURBO_CHROME_HEADLESS" },
      nativeComparison: {
        expectedMajor: 158,
        source: "Separate native build receipts; never inferred from this Chrome payload",
      },
      manualProbeInjection: false,
      results,
    };
    const encoded = JSON.stringify(result);
    check(Buffer.byteLength(encoded) <= 8 * 1024 * 1024, "Control output bound");
    process.stdout.write(encoded + "\n");
  } finally {
    await boundedClose(browser);
    activeBrowser = undefined;
  }
}
try {
  await main();
} catch (error) {
  process.stderr.write("module Chrome control: " + String(error.message).slice(0, 2048) + "\n");
  process.exitCode = 1;
}

// Offline reductions of CSS observed while comparing Google with Chrome.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { pngPixels } from "../hotpath/png-pixels.mjs";
import { chromium as surf } from "../../rust/playwright-shim/index.mjs";

const require = createRequire(import.meta.url);
const chromePath = process.env.TURBO_SURF_CHROME_PATH;
const playwright = process.env.PLAYWRIGHT_CORE;
if (!chromePath || !playwright) {
  throw new Error("Set TURBO_SURF_CHROME_PATH and PLAYWRIGHT_CORE to absolute paths");
}
const chrome = require(playwright).chromium;
const viewport = { width: 400, height: 220 };
const rectangles = () =>
  Array.from(document.querySelectorAll("[data-probe]"), (element) => {
    const r = element.getBoundingClientRect();
    return [element.getAttribute("data-probe"), r.x, r.y, r.width, r.height];
  });

async function geometry(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>body{margin:0}.test{inline-size:52px;block-size:52px;background:red}.physical{width:52px;height:52px;background:blue}.logical-inset{position:absolute;inset-inline-start:90px;top:110px;width:20px;height:20px}.physical-inset{position:absolute;left:90px;top:150px;width:20px;height:20px}</style><div class=test data-probe=logical-size></div><div class=physical data-probe=physical-size></div><div class=logical-inset data-probe=logical-inset></div><div class=physical-inset data-probe=physical-inset></div>`,
    );
    return await page.evaluate(rectangles);
  } finally {
    await page.close();
  }
}

async function logo(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>body{margin:0}.Y2pIgc{block-size:52px;inline-size:52px}</style><img data-probe=logo class=Y2pIgc src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP8z4AdMOEQH6QSAM1BAQ/oQeJvAAAAAElFTkSuQmCC">`,
    );
    const rect = await page.evaluate(rectangles);
    const pixel = pngPixels(await page.screenshot())
      .pixel(40, 40)
      .slice(0, 3);
    return { rect, pixel };
  } finally {
    await page.close();
  }
}

async function sidebarIcon(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>body{margin:0}.Df6e2{block-size:22px;inline-size:22px}</style><svg class=Df6e2 data-probe=icon viewBox="0 0 24 24"><rect width="24" height="24" fill="red"/></svg>`,
    );
    const rect = await page.evaluate(rectangles);
    const pixel = pngPixels(await page.screenshot())
      .pixel(40, 40)
      .slice(0, 3);
    return { rect, pixel };
  } finally {
    await page.close();
  }
}

async function fixed(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>body{margin:0}#parent{position:absolute;left:40px;top:30px;width:100px;height:80px;transform:translate(10px,20px)}#child{position:fixed;left:5px;top:7px;width:20px;height:10px}</style><div id=parent data-probe=parent><div id=child data-probe=child></div></div><div data-probe=unrelated>text</div>`,
    );
    return await page.evaluate(rectangles);
  } finally {
    await page.close();
  }
}

async function footer(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>html,body{height:100%;margin:0}.page{height:100%;display:flex;flex-direction:column}main{flex:1}footer{height:40px;flex-shrink:0;background:red}</style><div class=page><main>hello</main><footer data-probe=footer></footer></div>`,
    );
    const rect = await page.evaluate(rectangles);
    const pixels = pngPixels(await page.screenshot());
    return { rect, bottom: pixels.pixel(5, 200).slice(0, 3), top: pixels.pixel(5, 20).slice(0, 3) };
  } finally {
    await page.close();
  }
}

async function forcedColors(browser) {
  const page = await browser.newPage({ viewport });
  try {
    await page.setContent(
      `<style>body{margin:0}button{border:0;background:white;width:100px;height:36px}@media (forced-colors:active){button{border:1px solid black}}</style><button></button>`,
    );
    return pngPixels(await page.screenshot())
      .pixel(0, 18)
      .slice(0, 3);
  } finally {
    await page.close();
  }
}

async function theme(browser, colorScheme) {
  const context = await browser.newContext({ viewport, colorScheme });
  try {
    const page = await context.newPage();
    await page.setContent(
      `<style>body{background:white}@media(prefers-color-scheme:dark){body{background:black}}</style><body>test</body>`,
    );
    const style = await page.evaluate(() => ({
      dark: matchMedia("(prefers-color-scheme: dark)").matches,
      background: getComputedStyle(document.body).backgroundColor,
    }));
    const pixel = pngPixels(await page.screenshot()).pixel(390, 210);
    return { ...style, pixel: pixel.slice(0, 3) };
  } finally {
    await context.close();
  }
}

async function observe(run) {
  try {
    return { value: await run() };
  } catch (error) {
    return { error: error.message };
  }
}

const browser = await chrome.launch({ executablePath: chromePath, headless: true });
const native = await surf.launch();
let failures = 0;
try {
  const cases = [
    ["logical-size-and-inset", geometry],
    ["google-logo-image", logo],
    ["google-sidebar-svg", sidebarIcon],
    ["fixed-descendant", fixed],
    ["viewport-flex-footer", footer],
    ["forced-colors-button", forcedColors],
    ["light-theme", (b) => theme(b, "light")],
    ["dark-theme", (b) => theme(b, "dark")],
  ];
  for (const [name, run] of cases) {
    const expected = await observe(() => run(browser));
    assert.ok(!expected.error, `Chrome control failed for ${name}: ${expected.error}`);
    const actual = await observe(() => run(native));
    const pass = JSON.stringify(expected) === JSON.stringify(actual);
    if (!pass) failures++;
    console.log(JSON.stringify({ case: name, pass, chrome: expected, surf: actual }));
  }
} finally {
  await browser.close();
  await native.close();
}
if (failures) process.exitCode = 1;

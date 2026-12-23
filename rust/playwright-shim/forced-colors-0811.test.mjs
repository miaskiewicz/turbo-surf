import assert from "node:assert/strict";
import test from "node:test";
import {
  FORCED_BUTTON,
  MEDIA_VIEWPORT,
  assertForcedButton,
  requireMediaAddon,
} from "../../harness/detection/forced-colors-0811-fixtures.mjs";
requireMediaAddon();
const { BrowserContext } = await import("./index.mjs");

test("shim context media and warm none-active-none screenshots share actual CSS", async () => {
  const context = new BrowserContext({
    viewport: MEDIA_VIEWPORT,
    forcedColors: "none",
    colorScheme: "light",
  });
  try {
    const page = await context.newPage();
    await page.emulateMedia({ forcedColors: "none" });
    await page.setContent(FORCED_BUTTON);
    for (const state of ["none", "active", "none"]) {
      await page.emulateMedia({ forcedColors: state });
      assert.equal(
        await page.evaluate(
          () => getComputedStyle(document.querySelector("button")).borderLeftWidth,
        ),
        state === "active" ? "1px" : "0px",
      );
      assertForcedButton(
        await page.screenshot({ images: false, externalCss: false, scale: "css" }),
        state === "active",
      );
    }
    assert.equal(page._screenshotSceneStats.preparations, 3);
    await assert.rejects(page.emulateMedia({ forcedColors: "invalid" }), /Invalid forcedColors/);
    assertForcedButton(
      await page.screenshot({ images: false, externalCss: false, scale: "css" }),
      false,
    );
  } finally {
    await context.close();
  }
});

test("independent contexts and guest matchMedia cannot override host snapshot media", async () => {
  const active = new BrowserContext({
    viewport: MEDIA_VIEWPORT,
    forcedColors: "active",
    colorScheme: "light",
  });
  const inactive = new BrowserContext({
    viewport: MEDIA_VIEWPORT,
    forcedColors: "none",
    colorScheme: "light",
  });
  try {
    const page = await active.newPage();
    const other = await inactive.newPage();
    await page.setContent(FORCED_BUTTON);
    await other.setContent(FORCED_BUTTON);
    await page.evaluate(() => {
      window.matchMedia = () => ({ matches: false });
    });
    assert.equal(await page.evaluate(() => matchMedia("(forced-colors:active)").matches), false);
    assert.equal(
      await page.evaluate(() => getComputedStyle(document.querySelector("button")).borderLeftWidth),
      "1px",
    );
    assertForcedButton(
      await page.screenshot({ images: false, externalCss: false, scale: "css" }),
      true,
    );
    assertForcedButton(
      await other.screenshot({ images: false, externalCss: false, scale: "css" }),
      false,
    );
  } finally {
    await active.close();
    await inactive.close();
  }
});

test("invalid context media is rejected before allocating a Page owner", () => {
  for (const options of [
    { forcedColors: "invalid" },
    { forcedColors: false },
    { colorScheme: "invalid" },
  ])
    assert.throws(() => new BrowserContext(options), /Invalid forcedColors|Invalid colorScheme/);
});

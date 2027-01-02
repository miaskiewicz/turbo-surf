import assert from "node:assert/strict";
import test from "node:test";
import {
  FIXED_CONTAINING_CASES,
  FIXED_SCROLL_HTML,
  FIXED_UNSUPPORTED_ERROR,
  FIXED_UNSUPPORTED_HTML,
  LAYOUT_VIEWPORT,
  layoutRects,
  requireLayoutAddon,
} from "../../harness/detection/layout-0811-fixtures.mjs";

requireLayoutAddon();
const { newPage } = await import("./index.mjs");
async function withPage(html, run) {
  const page = newPage({ viewport: LAYOUT_VIEWPORT, deviceScaleFactor: 1 });
  try {
    await page.setContent(html);
    await run(page);
  } finally {
    await page.close();
  }
}
for (const fixture of FIXED_CONTAINING_CASES) {
  test(`shim fixed containing geometry: ${fixture.name}`, async () => {
    await withPage(fixture.html, async (page) => {
      assert.deepEqual(await page.evaluate(layoutRects), fixture.rects, fixture.name);
    });
  });
}

test("shim fixed geometry invalidates after owner and descendant style mutation", async () => {
  await withPage(FIXED_CONTAINING_CASES[1].html, async (page) => {
    assert.deepEqual(await page.evaluate(layoutRects), FIXED_CONTAINING_CASES[1].rects);
    await page.evaluate(() => {
      document.getElementById("parent").style.transform = "translate(20px,30px)";
      document.getElementById("child").style.left = "25px";
      document.getElementById("child").style.top = "17px";
    });
    assert.deepEqual(await page.evaluate(layoutRects), [
      ["parent", 60, 60, 100, 80],
      ["child", 85, 77, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ]);
  });
});

test("shim transformed fixed descendant follows owner scroll and clip hit ownership", async () => {
  await withPage(FIXED_SCROLL_HTML, async (page) => {
    assert.deepEqual(await page.evaluate(layoutRects), [
      ["parent", 50, 50, 100, 80],
      ["child", 140, 97, 20, 10],
    ]);
    await page.evaluate(() => {
      document.getElementById("parent").scrollTop = 20;
    });
    assert.deepEqual(await page.evaluate(layoutRects), [
      ["parent", 50, 50, 100, 80],
      ["child", 140, 77, 20, 10],
    ]);
    const hit = await page.evaluate(() => [
      document.elementFromPoint(145, 80)?.id,
      document.elementFromPoint(155, 80)?.id,
    ]);
    assert.equal(hit[0], "child");
    assert.notEqual(hit[1], "child");
  });
});

test("shim unsupported fixed owner retains explicit geometry errors", async () => {
  await withPage(FIXED_UNSUPPORTED_HTML, async (page) => {
    for (const selector of ["#parent", "#child", "[data-probe=unrelated]"]) {
      await assert.rejects(
        page.evaluate((selected) => {
          const r = document.querySelector(selected).getBoundingClientRect();
          return [r.x, r.y, r.width, r.height];
        }, selector),
        FIXED_UNSUPPORTED_ERROR,
      );
    }
  });
});

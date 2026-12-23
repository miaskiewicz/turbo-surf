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
} from "./layout-0811-fixtures.mjs";

const native = requireLayoutAddon();
async function withPage(html, run) {
  const id = await native.liveOpen(
    html,
    "https://layout.test/",
    undefined,
    undefined,
    undefined,
    JSON.stringify({ viewport: [LAYOUT_VIEWPORT.width, LAYOUT_VIEWPORT.height] }),
  );
  try {
    await run(id);
  } finally {
    native.liveClose(id);
  }
}
const read = (id, source = "") =>
  JSON.parse(native.liveReadSnapshot(id, `${source};return (${layoutRects.toString()})();`));

for (const fixture of FIXED_CONTAINING_CASES) {
  test(`native fixed containing geometry: ${fixture.name}`, async () => {
    await withPage(fixture.html, (id) => {
      const captured = read(id);
      assert.deepEqual(captured.value, fixture.rects, fixture.name);
    });
  });
}

test("native fixed geometry invalidates after owner and descendant style mutation", async () => {
  await withPage(FIXED_CONTAINING_CASES[1].html, (id) => {
    assert.deepEqual(read(id).value, FIXED_CONTAINING_CASES[1].rects);
    const result = read(
      id,
      "document.getElementById('parent').style.transform='translate(20px,30px)';document.getElementById('child').style.left='25px';document.getElementById('child').style.top='17px'",
    );
    assert.deepEqual(result.value, [
      ["parent", 60, 60, 100, 80],
      ["child", 85, 77, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ]);
  });
});

test("native transformed fixed descendant follows owner scroll and clip hit ownership", async () => {
  await withPage(FIXED_SCROLL_HTML, (id) => {
    assert.deepEqual(read(id).value, [
      ["parent", 50, 50, 100, 80],
      ["child", 140, 97, 20, 10],
    ]);
    const changed = read(id, "document.getElementById('parent').scrollTop=20");
    assert.deepEqual(changed.value, [
      ["parent", 50, 50, 100, 80],
      ["child", 140, 77, 20, 10],
    ]);
    const hit = JSON.parse(
      native.liveReadSnapshot(
        id,
        "return [document.elementFromPoint(145,80)?.id,document.elementFromPoint(155,80)?.id]",
      ),
    ).value;
    assert.equal(hit[0], "child");
    assert.notEqual(hit[1], "child");
  });
});

test("native unsupported fixed owner retains explicit geometry errors", async () => {
  await withPage(FIXED_UNSUPPORTED_HTML, (id) => {
    for (const selector of ["#parent", "#child", "[data-probe=unrelated]"]) {
      assert.throws(
        () =>
          native.liveReadSnapshot(
            id,
            `const r=document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();return [r.x,r.y,r.width,r.height]`,
          ),
        FIXED_UNSUPPORTED_ERROR,
      );
    }
  });
});

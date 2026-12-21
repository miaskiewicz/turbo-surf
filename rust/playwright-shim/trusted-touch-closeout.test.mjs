// Actual addon/shim acceptance. An absent or stale addon must fail this gate.
import assert from "node:assert/strict";
import test from "node:test";
import { requireFooterAddon as requireFreshAddon } from "../../harness/detection/footer-layout-fixtures.mjs";

const native = requireFreshAddon();
const { newPage } = await import("./index.mjs");
const TYPES = [
  "pointerdown",
  "touchstart",
  "pointerup",
  "touchend",
  "mousedown",
  "mouseup",
  "click",
];
const APP = `<style>body{margin:0}input,button{box-sizing:border-box;position:absolute;left:0;width:100px;height:50px}#q{top:0}#b{top:60px}</style><input id=q><button id=b disabled>Disabled</button><script>window.rows=[];window.block=false;for(const id of ['q','b'])for(const type of ['pointerdown','touchstart','pointerup','touchend','mousedown','mouseup','click'])document.getElementById(id).addEventListener(type,e=>{const t=e.changedTouches&&e.changedTouches[0];rows.push({type:e.type,trusted:e.isTrusted,id:e.target.id,detail:e.detail,client:t?[t.clientX,t.clientY]:null,touches:e.touches?e.touches.length:null,changed:e.changedTouches?e.changedTouches.length:null});if(block&&e.type==='touchstart')e.preventDefault()},{passive:false});</script>`;

async function withPage(html, run) {
  const page = newPage({ viewport: { width: 400, height: 240 } });
  try {
    await page.setContent(html);
    await run(page);
  } finally {
    await page.close();
  }
}
function assertTrustedSequence(rows, expected = TYPES) {
  assert.deepEqual(
    rows.map((row) => row.type),
    expected,
  );
  assert.ok(rows.every((row) => row.trusted === true));
}

test("shim tap has exact native trusted order, focus, activation and synthetic control", async () => {
  await withPage(APP, async (page) => {
    await page.touchscreen.tap(20.25, 20.5);
    const rows = await page.evaluate(() => window.rows);
    assertTrustedSequence(rows);
    assert.deepEqual(
      rows
        .filter((row) => row.client !== null)
        .map((row) => [row.client, row.touches, row.changed]),
      [
        [[20.25, 20.5], 1, 1],
        [[20.25, 20.5], 0, 1],
      ],
    );
    assert.deepEqual(
      rows.slice(4).map((row) => row.detail),
      [1, 1, 1],
    );
    assert.deepEqual(
      await page.evaluate(() => [
        document.activeElement.id,
        navigator.userActivation.hasBeenActive,
      ]),
      ["q", true],
    );
    assert.equal(await page.evaluate(() => new TouchEvent("touchstart").isTrusted), false);
    await page.evaluate(() => {
      window.rows = [];
      HTMLElement.prototype.focus = () => {
        throw Error("guest focus");
      };
      document.elementFromPoint = () => {
        throw Error("guest hit");
      };
      window.TouchEvent = function () {
        throw Error("guest constructor");
      };
    });
    await page.touchscreen.tap(20, 20);
    assertTrustedSequence(await page.evaluate(() => window.rows));
  });
});

test("cancelled/disabled taps suppress compatibility and invalid points leave input usable", async () => {
  await withPage(APP, async (page) => {
    await page.evaluate(() => {
      window.block = true;
    });
    await page.touchscreen.tap(20, 20);
    assertTrustedSequence(await page.evaluate(() => window.rows), TYPES.slice(0, 4));
    await page.evaluate(() => {
      window.rows = [];
      window.block = false;
    });
    for (const point of [
      [NaN, 1],
      [Infinity, 1],
      [-1, 1],
      [1, -1],
    ]) {
      await assert.rejects(() => page.touchscreen.tap(...point), /finite nonnegative/);
    }
    assert.deepEqual(await page.evaluate(() => window.rows), []);
    await page.touchscreen.tap(20, 80);
    const disabled = await page.evaluate(() => window.rows);
    assertTrustedSequence(disabled, TYPES.slice(0, 4));
    assert.ok(disabled.every((row) => row.id === "b"));
    await page.evaluate(() => {
      window.rows = [];
      const cover = document.createElement("div");
      cover.inert = true;
      cover.style.cssText = "position:absolute;left:0;top:0;width:100px;height:50px;z-index:10";
      document.body.append(cover);
    });
    await page.touchscreen.tap(20, 20);
    const recovered = await page.evaluate(() => window.rows);
    assertTrustedSequence(recovered);
    assert.ok(recovered.every((row) => row.id === "q"));
  });
});

test("shim tap routes a child and uses current root scroll for page coordinates", async () => {
  const html = `<style>body{margin:0;height:2000px}#q{position:absolute;left:0;top:120px;width:100px;height:40px}iframe{position:absolute;left:140px;top:50px;width:200px;height:100px;border:0}</style><input id=q><iframe srcdoc="<body style='margin:0'><button id=child style='width:100px;height:60px'>Child</button><script>window.rows=[];child.addEventListener('touchstart',e=>{const t=e.changedTouches[0];rows.push([e.isTrusted,t.clientX,t.clientY])})</script>"></iframe><script>window.rows=[];q.addEventListener('touchstart',e=>{const t=e.changedTouches[0];rows.push([e.isTrusted,t.clientX,t.clientY,t.pageX,t.pageY])})</script>`;
  await withPage(html, async (page) => {
    await page.touchscreen.tap(160.25, 70.5);
    assert.deepEqual(
      await page.evaluate(() => document.querySelector("iframe").contentWindow.rows),
      [[true, 20.25, 20.5]],
    );
    assert.deepEqual(await page.evaluate(() => window.rows), []);
    await page.evaluate(() => {
      document.querySelector("iframe").remove();
      scrollTo(0, 100);
    });
    await page.touchscreen.tap(20.25, 30.5);
    assert.deepEqual(await page.evaluate(() => window.rows), [[true, 20.25, 30.5, 20.25, 130.5]]);
  });
});

test("fresh addon touch rejects invalid and retired session addresses without replay", async () => {
  let closed;
  await withPage(APP, async (page) => {
    closed = page._session;
    await assert.rejects(async () => native.liveTouchTap(closed, NaN, 1), /finite nonnegative/);
    assert.deepEqual(await page.evaluate(() => window.rows), []);
    await native.liveTouchTap(closed, 20, 20);
    assertTrustedSequence(await page.evaluate(() => window.rows));
  });
  await assert.rejects(async () => native.liveTouchTap(closed, 20, 20), /session|closed|actor/i);
});

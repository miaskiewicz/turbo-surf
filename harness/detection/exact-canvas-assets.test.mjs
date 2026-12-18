import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const path = fileURLToPath(
  new URL("../../rust/crates/turbo-surf-render/src/exact_canvas_assets.js", import.meta.url),
);
const context = vm.createContext({});
new vm.Script(readFileSync(path, "utf8"), { filename: path }).runInContext(context);
const factory = context.__createExactCanvasAssetSnapshot;
const limits = (extra = {}) => ({
  sourceBytes: 16777216,
  rgbaBytes: 67108864,
  perSourceBytes: 4194304,
  records: 256,
  ...extra,
});
const canvas = (extra = {}) => ({
  size: [1, 1],
  context: true,
  pixels: { width: 1, height: 1, rgba: [255, 0, 0, 255], owner: { secret: true } },
  ...extra,
});
function fixture(nodes, configured) {
  const reads = [];
  const host = {
    size: (node) => node.size,
    readContext: (node) => node.context,
    snapshotPatternSource: (node) => {
      reads.push(node);
      return node.pixels;
    },
  };
  return {
    reads,
    host,
    capture: factory(
      host,
      () => nodes,
      (list) => list.length,
      (list, index) => list[index],
      configured,
    ),
  };
}
const plain = (value) => JSON.parse(JSON.stringify(value));

test("native exact pixels retain HTML canvas indices without owner objects", () => {
  const { capture, reads } = fixture([
    canvas({ size: null }),
    canvas({ context: null }),
    canvas({ size: [0, 1] }),
    canvas({ size: [1, 0] }),
    canvas(),
  ]);
  const result = capture();
  assert.deepEqual(plain(result), {
    canvases: [{ index: 3, width: 1, height: 1, rgba: [255, 0, 0, 255] }],
    zeroSizedCanvases: [1, 2],
  });
  assert.equal(reads.length, 1);
  for (const value of [
    result,
    result.canvases,
    result.zeroSizedCanvases,
    result.canvases[0],
    result.canvases[0].rgba,
  ])
    assert.equal(Object.getPrototypeOf(value), null);
  assert.equal(Object.hasOwn(result.canvases[0], "owner"), false);
  assert.deepEqual(plain(fixture([]).capture()), { canvases: [], zeroSizedCanvases: [] });
});

test("all source and aggregate bounds preflight before native readback", () => {
  const tooMany = fixture([canvas(), canvas()], limits({ records: 1 }));
  assert.throws(tooMany.capture, /initialized-canvas limit/);
  assert.equal(tooMany.reads.length, 0);
  assert.equal(fixture(Array.from({ length: 256 }, () => canvas())).capture().canvases.length, 256);
  assert.throws(
    fixture(Array.from({ length: 257 }, () => canvas())).capture,
    /initialized-canvas limit/,
  );
  const aggregate = fixture([canvas(), canvas()], limits({ rgbaBytes: 4 }));
  assert.throws(aggregate.capture, /aggregate RGBA budget/);
  assert.equal(aggregate.reads.length, 0);
  const source = fixture([canvas()], limits({ sourceBytes: 399 }));
  assert.throws(source.capture, /JSON byte budget before readback/);
  assert.equal(source.reads.length, 0);
  assert.equal(fixture([canvas()], limits({ sourceBytes: 400 })).capture().canvases.length, 1);
  const perSource = fixture([canvas({ size: [1024, 1025] })]);
  assert.throws(perSource.capture, /4 MiB per-source limit/);
  assert.equal(perSource.reads.length, 0);
  for (const size of [
    [Infinity, 1],
    [-1, 1],
    [1e30, 1],
  ])
    assert.throws(fixture([canvas({ size })]).capture, /4 MiB per-source limit/);
});

test("tainted and unproved sources reject without cached pixels", () => {
  const node = canvas({ pixels: null });
  const { capture, reads } = fixture([node]);
  assert.throws(capture, /Unsupported exact canvas asset readback/);
  node.pixels = { width: 1, height: 1, rgba: [1, 2, 3, 4] };
  assert.deepEqual(plain(capture().canvases[0].rgba), [1, 2, 3, 4]);
  assert.equal(reads.length, 2);
});

test("native readback shape is checked without guessing output pixels", () => {
  for (const pixels of [
    { width: 2, height: 1, rgba: [0, 0, 0, 0] },
    { width: 1, height: 2, rgba: [0, 0, 0, 0] },
    { width: 1, height: 1, rgba: { length: 4 } },
    { width: 1, height: 1, rgba: [] },
  ])
    assert.throws(fixture([canvas({ pixels })]).capture, /Invalid native exact canvas/);
});

test("snapshots retain no canvas plan between calls", () => {
  const nodes = [canvas()];
  const { capture } = fixture(nodes);
  assert.equal(capture().canvases.length, 1);
  nodes.length = 0;
  assert.deepEqual(plain(capture()), { canvases: [], zeroSizedCanvases: [] });
});

test("private host and intrinsics stay captured after guest replacement", () => {
  const { capture, host } = fixture([canvas()]);
  host.size = () => {
    throw Error("guest host replacement");
  };
  host.snapshotPatternSource = () => {
    throw Error("guest host replacement");
  };
  const saved = vm.runInContext(
    "({create:Object.create,setPrototypeOf:Object.setPrototypeOf,isArray:Array.isArray,isSafeInteger:Number.isSafeInteger,TypeError})",
    context,
  );
  context.saved = saved;
  vm.runInContext(
    "Object.create=Object.setPrototypeOf=Array.isArray=Number.isSafeInteger=()=>{throw Error('guest intrinsic')};TypeError=()=>{throw Error('guest error')}",
    context,
  );
  try {
    assert.deepEqual(plain(capture().canvases[0].rgba), [255, 0, 0, 255]);
  } finally {
    vm.runInContext(
      "Object.create=saved.create;Object.setPrototypeOf=saved.setPrototypeOf;Array.isArray=saved.isArray;Number.isSafeInteger=saved.isSafeInteger;TypeError=saved.TypeError",
      context,
    );
  }
});

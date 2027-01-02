import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const sourcePath = fileURLToPath(
  new URL("../../rust/crates/turbo-surf-render/src/performance_snapshot.js", import.meta.url),
);
const source = readFileSync(sourcePath, "utf8");
function helper() {
  const context = vm.createContext({});
  vm.runInContext(
    "const __G={};const __navigationPhases={navigationStart:1000,domLoading:1002};",
    context,
  );
  vm.runInContext(source, context, { filename: sourcePath });
  return {
    read: (limit) =>
      JSON.parse(vm.runInContext(`__G.performanceSnapshot(${JSON.stringify(limit)})`, context)),
    run: (code) => vm.runInContext(code, context),
  };
}

test("empty phases remain unknown; resource recording is bounded and nondestructive", () => {
  const h = helper();
  const first = h.read(100);
  assert.equal(first.navigation.domLoading, 2);
  assert.equal(first.navigation.loadEventEnd, null);
  assert.equal(first.navigation.duration, null);
  assert.deepEqual(first.resources, []);
  assert.equal(first.resources_truncated, false);
  h.run(
    "__navigationPhases.loadEventEnd=1010;__performanceHostResource('https://test/a','script',1,4)",
  );
  const one = h.read(1);
  assert.equal(one.navigation.duration, 10);
  assert.equal(one.resource_duration_sum_ms, 3);
  assert.equal(one.resources[0].responseEnd, 4);
  assert.equal(one.resources[0].encodedBodySize, null);
  assert.deepEqual(h.read(1), one);
  assert.equal(h.read(0).resources_truncated, true);
  for (const limit of [-1, 257, 1.5, null, "1", false])
    assert.throws(() => h.read(limit), /max_resources/);
});

test("all resource guards, string limits and overflow preserve honest seen counts", () => {
  const h = helper();
  h.run(
    "for(const [a,b] of [[NaN,1],[1,NaN],[-1,0],[2,1]])__performanceHostResource('bad','script',a,b)",
  );
  assert.equal(h.read(256).resources_seen, 0);
  h.run(
    "for(let i=0;i<257;i++)__performanceHostResource('x'.repeat(1025),'image'.repeat(20),i,i+2)",
  );
  const result = h.read(256);
  assert.equal(result.resources_seen, 257);
  assert.equal(result.resources_returned, 256);
  assert.equal(result.resources_truncated, true);
  assert.equal(result.resource_duration_sum_ms, 514);
  assert.equal(result.resources[0].name.length, 1024);
  assert.equal(result.resources[0].name_truncated, true);
  assert.equal(result.resources[0].initiatorType.length, 32);
  assert.equal(h.read(1).resources_returned, 1);
});

test("guest prototype, iterator and JSON replacement cannot run during host serialization", () => {
  const h = helper();
  h.run("__performanceHostResource('ready','script',0,1)");
  const before = h.read(256);
  h.run(
    "Object.prototype.toJSON=()=>{throw Error('guest')};Array.prototype.toJSON=()=>{throw Error('guest')};Array.prototype[Symbol.iterator]=()=>{throw Error('guest')};String.prototype.slice=()=>{throw Error('guest')};JSON.stringify=()=>{throw Error('guest')};Object.create=()=>{throw Error('guest')};Number.isInteger=()=>false;Number.isFinite=()=>false;globalThis.String=()=>{throw Error('guest')}",
  );
  assert.deepEqual(h.read(256), before);
  h.run("__performanceHostResource('next','script',1,3)");
  assert.equal(h.read(256).resources_seen, 2);
});

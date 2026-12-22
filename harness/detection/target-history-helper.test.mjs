import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const file = new URL("../../rust/crates/turbo-surf-render/src/window_location.js", import.meta.url);
const whole = readFileSync(file, "utf8");
const start = whole.indexOf("  __G.historyMetadata = () => {");
const end = whole.indexOf("  __G.historyExportLocal =", start);
assert.ok(start >= 0 && end > start);
const source = whole.slice(start, end);
const sourceUrl = `${file.href}#history-metadata-helper.js`;
const profiler = new inspector.Session();
profiler.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) =>
    profiler.post(method, params, (error, result) => (error ? reject(error) : resolve(result))),
  );
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { detailed: true, callCount: true });
after(async () => {
  const coverage = await post("Profiler.takePreciseCoverage");
  const scripts = coverage.result.filter((script) => script.url === sourceUrl);
  assert.ok(scripts.length > 0);
  if (process.env.TURBO_SURF_TARGET_HISTORY_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_TARGET_HISTORY_COVERAGE,
      JSON.stringify({
        source,
        sourceUrl,
        sourceSha256: createHash("sha256").update(source).digest("hex"),
        scripts,
        scope:
          "Exact bounded frame history metadata helper unit controls; no native DOM acceptance claim",
      }),
    );
  }
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
});
function fixture() {
  const context = vm.createContext({});
  const api = vm.runInContext(
    `let entries=[],index=0,nativeHistory=false,allocations=0;
     const __G={},ErrorType=TypeError,LocalRangeError=RangeError,setPrototype=Object.setPrototypeOf;
     const privateArray=()=>{allocations++;return setPrototype([],null)};
     ${source}
     ({read:__G.historyMetadata,set(value,position=0,native=false){entries=value;index=position;nativeHistory=native},allocations:()=>allocations})`,
    context,
    { filename: sourceUrl },
  );
  return { ...api, run: (code) => vm.runInContext(code, context) };
}
test("metadata keeps the exact URL, local identity and current index, without state", () => {
  const f = fixture();
  let value = f.read();
  assert.equal(value.entries.length, 0);
  const entry = { hostId: 7, url: "https://example.test/é?q=🌋#part" };
  for (const key of ["serialized", "navState", "scroll", "key", "id"]) {
    Object.defineProperty(entry, key, {
      get() {
        assert.fail(`must not read ${key}`);
      },
    });
  }
  f.set([entry, { hostId: 9, url: "about:blank" }], 1);
  value = f.read();
  assert.equal(value.index, 1);
  assert.equal(value.entries.length, 2);
  assert.equal(value.entries[0].local, 7);
  assert.equal(value.entries[0].url, entry.url);
  assert.deepEqual(Object.keys(value.entries[0]), ["local", "url"]);
  assert.equal(Object.getPrototypeOf(value), null);
  assert.equal(Object.getPrototypeOf(value.entries), null);
  assert.equal(Object.getPrototypeOf(value.entries[0]), null);
});
test("entry and URL limits reject before any metadata array allocation", () => {
  for (const entries of [
    Array.from({ length: 257 }, () => ({ hostId: 1, url: "x" })),
    [{ hostId: 1, url: "x".repeat(16385) }],
    Array.from({ length: 9 }, () => ({ hostId: 1, url: "x".repeat(16384) })),
  ]) {
    const f = fixture();
    f.set(entries);
    assert.throws(() => f.read(), /exceeds/);
    assert.equal(f.allocations(), 0);
    assert.equal(entries[0].hostId, 1);
  }
});
test("all exact maximum boundaries succeed and later reads reflect only current history", () => {
  const f = fixture();
  f.set(
    Array.from({ length: 256 }, (_, at) => ({ hostId: at + 1, url: "x" })),
    255,
  );
  assert.equal(f.read().entries.length, 256);
  assert.equal(f.read().index, 255);
  f.set(
    Array.from({ length: 8 }, (_, at) => ({ hostId: at + 1, url: "🌋".repeat(8192) })),
    7,
  );
  assert.equal(f.read().entries.length, 8);
  assert.equal(f.read().entries[7].url.length, 16384);
  f.set([{ hostId: 20, url: "https://example.test/replaced" }]);
  assert.equal(f.read().entries.length, 1);
  assert.equal(f.read().entries[0].local, 20);
});
test("native root history rejects and captured primitives ignore guest prototype changes", () => {
  const f = fixture();
  f.run(
    "Array.prototype.map=()=>{throw Error('guest map')};Object.prototype.toJSON=()=>{throw Error('guest JSON')};Object.setPrototypeOf=()=>{throw Error('guest prototype')};TypeError=RangeError=()=>{throw Error('guest error')}",
  );
  f.set([{ hostId: 1, url: "about:blank" }]);
  assert.equal(f.read().entries[0].url, "about:blank");
  f.set([], 0, true);
  assert.throws(() => f.read(), /child document/);
  f.set(Array.from({ length: 257 }, () => ({ hostId: 1, url: "x" })));
  assert.throws(() => f.read(), /256 entries/);
});

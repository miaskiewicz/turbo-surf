import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";
const file = new URL("../../rust/crates/turbo-surf-render/src/media_provider.js", import.meta.url);
const source = readFileSync(file, "utf8");
const sourceUrl = `${file.href}#media-provider-unit.js`;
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
  const scripts = coverage.result.filter((item) => item.url === sourceUrl);
  assert.ok(scripts.length > 0);
  if (process.env.TURBO_SURF_MEDIA_PROVIDER_COVERAGE)
    writeFileSync(
      process.env.TURBO_SURF_MEDIA_PROVIDER_COVERAGE,
      JSON.stringify({
        source,
        sourceUrl,
        sourceSha256: createHash("sha256").update(source).digest("hex"),
        scripts,
        scope:
          "Exact trusted media dispatch factory unit coverage; native CSS/owner acceptance runs separately",
      }),
    );
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
});
function fixture() {
  const owner = {};
  const child = {};
  const windows = new Set([owner, child]);
  const calls = [];
  const context = vm.createContext({});
  const factory = vm.runInContext(source, context, { filename: sourceUrl });
  const fallback = (text, view) => {
    calls.push(["fallback", text, view]);
    return text === "screen";
  };
  const namespace = { mediaTextMatches: fallback };
  const captured = new Set();
  const ops = {
    op_capture_media_defaults(view, callback, receiver) {
      assert.equal(receiver, namespace);
      if (captured.has(view)) return false;
      captured.add(view);
      calls.push(["capture", view]);
      assert.equal(Reflect.apply(callback, receiver, ["screen", view]), true);
      return true;
    },
    op_surf_is_window(view) {
      return windows.has(view);
    },
    op_live_media_provider(view, text) {
      calls.push(["native", text, view]);
      if (text === "(forced-colors:unavailable)") throw Error("native host media unavailable");
      if (["screen", "(made-up:yes)", ""].includes(text)) return text === "screen";
      return view === child;
    },
  };
  const matches = factory(namespace, ops, owner);
  assert.deepEqual(calls.splice(0), [
    ["capture", owner],
    ["fallback", "screen", owner],
  ]);
  return {
    owner,
    child,
    calls,
    matches,
    namespace,
    fallback,
    again: () => factory(namespace, ops, owner),
    run: (code) => vm.runInContext(code, context),
  };
}
test("native preference and viewport dispatch keeps the exact real owner", () => {
  const f = fixture();
  for (const query of [
    "(forced-colors:active)",
    "(prefers-color-scheme:dark)",
    "(min-width:40px)",
    "(resolution:2dppx)",
    "(hover:hover)",
  ]) {
    assert.equal(f.matches(query), false);
    assert.deepEqual(f.calls.pop(), ["native", query, f.owner]);
    assert.equal(f.matches(query, f.child), true);
    assert.deepEqual(f.calls.pop(), ["native", query, f.child]);
  }
  assert.equal(f.matches("(forced-colors:active)", null), false);
  assert.equal(f.matches({ toString: () => "(forced-colors:active)" }), false);
});
test("other and unknown queries use native state without calling producer JS", () => {
  const f = fixture();
  for (const [query, text, expected] of [
    ["screen", "screen", true],
    ["(made-up:yes)", "(made-up:yes)", false],
    [null, "", false],
    [undefined, "", false],
  ]) {
    assert.equal(f.matches(query), expected);
    assert.deepEqual(f.calls.pop(), ["native", text, f.owner]);
  }
  assert.equal(f.matches("screen", f.child), true);
  assert.deepEqual(f.calls.pop(), ["native", "screen", f.child]);
});
test("invalid owners and unavailable capabilities reject without a false fallback", () => {
  const f = fixture();
  assert.throws(
    () =>
      f.matches(
        {
          toString() {
            assert.fail("must check owner first");
          },
        },
        {},
      ),
    /Illegal media owner/,
  );
  assert.equal(f.calls.length, 0);
  assert.throws(() => f.matches("(forced-colors:unavailable)"), /native host media unavailable/);
  assert.equal(f.calls.length, 1);
  const factory = vm.runInNewContext(source, {}, { filename: sourceUrl });
  assert.throws(() => factory({}, {}, {}), /Native media provider unavailable/);
});
test("captured primitives and immutable native state survive repeat installation", () => {
  const f = fixture();
  f.owner.matchMedia = () => {
    assert.fail("must not call guest matchMedia");
  };
  f.run(
    "String=()=>{throw Error('guest String')};Reflect.apply=()=>{throw Error('guest apply')};RegExp.prototype.test=()=>{throw Error('guest regexp')}",
  );
  const capturedString = f.namespace.hostMediaPrimordials.string;
  f.namespace.hostMediaFallback = () => {
    assert.fail("must not recapture after guest runs");
  };
  assert.equal(f.matches("(forced-colors:active)", f.child), true);
  assert.equal(f.matches("screen"), true);
  const again = f.again();
  assert.equal(f.namespace.hostMediaPrimordials.string, capturedString);
  assert.equal(again("screen"), true);
  assert.equal(again("(forced-colors:active)"), false);
});

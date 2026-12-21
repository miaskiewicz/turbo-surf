// The exact new driver decision function, isolated from the rest of the device.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";
const path = new URL("../../rust/crates/turbo-surf-render/src/host_input.js", import.meta.url);
const source = readFileSync(path, "utf8");
const start = source.indexOf("  function exposedInput(step)");
const end = source.indexOf("\n  function immediateStep(step)", start);
assert.ok(start >= 0 && end > start);
const captureStart = source.indexOf("  const RawTypeError = TypeError;");
const captureEnd = source.indexOf("\n  const checkInput =", captureStart);
assert.ok(captureStart >= 0 && captureEnd > captureStart);
const text = `${source.slice(captureStart, captureEnd)}\n${source.slice(start, end)}`;
const sourceUrl = `${path.href}#input-tools-unit.js`;
const profiler = new inspector.Session();
profiler.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) =>
    profiler.post(method, params, (error, result) => (error ? reject(error) : resolve(result))),
  );
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });
after(async () => {
  const coverage = await post("Profiler.takePreciseCoverage");
  const scripts = coverage.result.filter((script) => script.url === sourceUrl);
  assert.ok(scripts.length > 0, "exact input capture/decision source must be measured");
  if (process.env.TURBO_SURF_INPUT_HELPER_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_INPUT_HELPER_COVERAGE,
      JSON.stringify(
        {
          sourceUrl,
          source: text,
          sourceSha256: createHash("sha256").update(text).digest("hex"),
          hostSourceSha256: createHash("sha256").update(source).digest("hex"),
          scripts,
          scope:
            "Exact new raw capture and input decision source unit controls; not whole driver or native DOM coverage",
        },
        null,
        2,
      ),
    );
  }
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
});
function fixture() {
  const calls = [];
  const target = { id: "q" };
  const state = { cursorX: 3, cursorY: 4 };
  const context = {
    apply: Reflect.apply,
    RawTypeError: TypeError,
    rawEvents: {
      Event: class {
        constructor(type, init) {
          this.type = type;
          this.init = init;
          this.bubbles = init.bubbles;
          this.isTrusted = false;
        }
      },
    },
    rawDispatch(event) {
      calls.push(["dispatch", this.id, event]);
      return false;
    },
    element(selector) {
      if (selector === "missing") throw Error("Missing");
      return target;
    },
    checkInput() {
      calls.push(["check"]);
    },
    centerPoint(node) {
      calls.push(["center", node.id]);
      return [10, 20];
    },
    sendPointer(kind, point, command) {
      calls.push([kind, [...point], { ...command }]);
    },
    pointerDevice() {
      return state;
    },
    ops: {
      op_live_scroll_into_view(...args) {
        calls.push(["into", ...args]);
        return context.moved;
      },
    },
    __G: {
      scheduleScroll(node, viewport) {
        calls.push(["notify", node, viewport]);
      },
    },
    document: { id: "document" },
    moved: { elements: [{ id: "scroller" }], viewport: true },
  };
  context.Event = context.rawEvents.Event;
  context.EventTarget = { prototype: { dispatchEvent: context.rawDispatch } };
  vm.createContext(context);
  const run = vm.runInContext(`${text};exposedInput`, context, { filename: sourceUrl });
  return { context, calls, run };
}
test("raw dispatch remains untrusted and uses a null-prototype init without activation", () => {
  const f = fixture();
  f.context.Event = () => {
    throw Error("guest constructor");
  };
  f.context.EventTarget.prototype.dispatchEvent = () => {
    throw Error("guest dispatch");
  };
  f.context.TypeError = () => {
    throw Error("guest TypeError");
  };
  vm.runInContext(
    "Object.defineProperty(Object.prototype, 'bubbles', {get(){throw Error('guest init getter')}, configurable:true})",
    f.context,
  );
  assert.equal(
    f.run({
      rawDispatch: {
        locator: "#q",
        event_class: "Event",
        type: "probe",
        init: { cancelable: true },
      },
    }),
    true,
  );
  assert.equal(f.calls[0][0], "check");
  const event = f.calls[1][2];
  assert.equal(event.type, "probe");
  assert.equal(event.isTrusted, false);
  assert.equal(Object.getPrototypeOf(event.init), null);
  assert.equal(event.init.cancelable, true);
  assert.equal(event.bubbles, undefined);
  assert.deepEqual(
    f.calls.map((row) => row[0]),
    ["check", "dispatch", "check"],
  );
  assert.throws(
    () =>
      f.run({ rawDispatch: { locator: "#q", event_class: "Missing", type: "probe", init: {} } }),
    /constructor/,
  );
  assert.throws(
    () =>
      f.run({ rawDispatch: { locator: "missing", event_class: "Event", type: "probe", init: {} } }),
    /Missing/,
  );
});
test("wheel and into-view use native paths and exact scroll notifications", () => {
  const f = fixture();
  assert.equal(f.run({ surfaceScroll: { locator: null, x: 0, y: 40 } }), true);
  assert.deepEqual(
    f.calls.map((row) => row[0]),
    ["wheel"],
  );
  assert.deepEqual(f.calls[0][1], [3, 4]);
  f.calls.length = 0;
  f.run({ surfaceScroll: { locator: "#q", x: 30, y: 0 } });
  assert.deepEqual(
    f.calls.map((row) => row[0]),
    ["center", "move", "wheel"],
  );
  f.calls.length = 0;
  assert.equal(f.run({ surfaceIntoView: "#q" }), true);
  assert.deepEqual(
    f.calls.map((row) => row[0]),
    ["into", "notify", "notify"],
  );
  assert.deepEqual(f.calls[0].slice(2), [1, 1, 0, false]);
  assert.equal(f.calls[1][2], false);
  assert.equal(f.calls[2][2], true);
  f.context.moved = { elements: [], viewport: false };
  f.calls.length = 0;
  f.run({ surfaceIntoView: "#q" });
  assert.deepEqual(
    f.calls.map((row) => row[0]),
    ["into"],
  );
  assert.equal(f.run({}), false);
});

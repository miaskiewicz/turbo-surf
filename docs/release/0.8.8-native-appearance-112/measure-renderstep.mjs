import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import vm from "node:vm";
import inspector from "node:inspector";
import assert from "node:assert/strict";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const outputIndex = process.argv.indexOf("--out");
assert.ok(outputIndex === -1 || process.argv[outputIndex + 1], "--out needs a directory");
const dir =
  outputIndex === -1
    ? mkdtempSync(join(tmpdir(), "surf-appearance-coverage-"))
    : resolve(process.argv[outputIndex + 1]);
mkdirSync(dir, { recursive: true });
const sourcePath = "rust/crates/turbo-surf-render/src/runtime.rs";
const path = resolve(repoRoot, sourcePath);
const expectedSourceSha256 = "46f9e65a078eae84e769e36cb980d3a7031b42cdd7e266819bd19f1f2e28c411";
const expectedFunctionSha256 = "62e14731f0dd683529f500831f2a1a7aff59736389f361bd0fd16c12c8401612";
const source = readFileSync(path, "utf8");
const hash = (value) => createHash("sha256").update(value).digest("hex");
assert.equal(hash(source), expectedSourceSha256, "Source changed; regenerate the evidence.");
const marker = "  __renderingSteps.push(";
const start = source.indexOf(`${marker}() => {`);
assert.ok(start >= 0);
const end = source.indexOf("\n  const __mqLen", start);
const registered = source.slice(start + marker.length, end).trimEnd();
assert.ok(registered.endsWith(");"));
const renderstep = registered.slice(0, -2);
assert.ok(renderstep.startsWith("() => {") && renderstep.endsWith("}"));
const viewportStart =
  source.indexOf("  const __viewportSize = ") + "  const __viewportSize = ".length;
const viewportEnd = source.indexOf("\n  };", viewportStart) + "\n  }".length;
const viewport = source.slice(viewportStart, viewportEnd);
const matchesStart = source.indexOf("    const matches = ") + "    const matches = ".length;
const matches = source.slice(matchesStart, source.indexOf(";", matchesStart));
const flip = source.match(
  /flip\(now\) \{ if \(now === last\) return false; last = now; return true; \}/,
)?.[0];
assert.ok(flip);
assert.equal(hash(renderstep), expectedFunctionSha256, "Extracted production function drifted.");
writeFileSync(`${dir}/renderstep.capture`, renderstep);
writeFileSync(
  `${dir}/renderstep.callbacks.json`,
  JSON.stringify({ viewport, matches, flip }, null, 2),
);

const session = new inspector.Session();
session.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) =>
    session.post(method, params, (error, value) => (error ? reject(error) : resolve(value))),
  );
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });

const events = [];
const state = { available: false, size: [1280, 720], appearance: "light" };
const owner = { state: 2, override: null };
const media = "(prefers-color-scheme:dark)";
const mql = { media };
class MediaQueryListEvent extends Event {
  constructor(type, init) {
    super(type);
    this.media = init.media;
    this.matches = init.matches;
  }
}
const context = vm.createContext({
  owner,
  media,
  mql,
  __mediaSize: null,
  __MediaEvent: Event,
  MediaQueryListEvent,
  apply: Reflect.apply,
  ops: {
    op_live_frame_dimension(_window, height) {
      if (!state.available) throw Error("unavailable");
      return state.size[height ? 1 : 0];
    },
    op_window_media_state(value) {
      return value.state;
    },
    op_report_exception(_document, error) {
      throw error;
    },
  },
  __evalMedia(_query, value) {
    return (value.override ?? state.appearance) === "dark";
  },
  dispatchEvent(event) {
    events.push(event.type);
  },
  __document: {},
});
context.__viewportSize = vm.runInContext(`(${viewport})`, context, {
  filename: "production-viewport-callback.js",
});
const capturedMatches = vm.runInContext(`(${matches})`, context, {
  filename: "production-matches-callback.js",
});
const capturedFlip = vm.runInContext(`(()=>{let last=false;return ({${flip}}).flip})()`, context, {
  filename: "production-flip-callback.js",
});
context.__mediaLists = [
  {
    owner,
    mql,
    matches: capturedMatches,
    flip: capturedFlip,
    listeners: [
      function (event) {
        assert.equal(this, mql);
        events.push(`change:${event.matches}`);
      },
    ],
  },
];
const code = `(${renderstep})`;
const update = vm.runInContext(code, context, { filename: "production-renderstep.js" });
update(); // Unavailable host viewport.
state.available = true;
update(); // First rendering update, no resize/change.
state.appearance = "dark";
update();
update(); // No duplicate event.
owner.override = "dark";
state.appearance = "light";
update();
owner.override = null;
update();
owner.state = 0;
state.appearance = "dark";
update(); // Retired owner.
owner.state = 2;
update();
state.size = [640, 480];
state.appearance = "light";
update(); // Resize before change.
update(); // Stable frame.
assert.deepEqual(events, ["change:true", "change:false", "change:true", "resize", "change:false"]);
const precise = await post("Profiler.takePreciseCoverage");
const script = precise.result.find((entry) => entry.url === "production-renderstep.js");
assert.ok(script);
const fn = script.functions.find((entry) => entry.ranges[0].startOffset === 1);
assert.ok(fn?.isBlockCoverage);
const countAt = (offset) => {
  const ranges = fn.ranges.filter(
    (range) => range.startOffset <= offset && offset < range.endOffset,
  );
  assert.ok(ranges.length);
  return ranges.sort(
    (left, right) => left.endOffset - left.startOffset - (right.endOffset - right.startOffset),
  )[0].count;
};
const cases = [
  { name: "resize", condition: "if (changed)", body: "try { globalThis.dispatchEvent" },
  {
    name: "inactiveOwner",
    condition: "if (ops.op_window_media_state(list.owner) !== 2)",
    body: "continue;",
  },
  { name: "unchanged", condition: "if (!list.flip(now))", body: "continue;" },
];
const branches = cases.map(({ name, condition, body }) => {
  const conditionOffset = code.indexOf(condition);
  const bodyOffset = code.indexOf(body, conditionOffset + condition.length);
  assert.ok(conditionOffset >= 0 && bodyOffset > conditionOffset);
  // V8 gives the early return a separate range, while this later condition
  // inherits the function's outer range. Subtract that native return counter.
  const earlyReturnOffset = code.indexOf("return;");
  const evaluated =
    name === "resize" ? fn.ranges[0].count - countAt(earlyReturnOffset) : countAt(conditionOffset);
  const trueCount = countAt(bodyOffset);
  const falseCount = evaluated - trueCount;
  assert.ok(
    trueCount > 0 && falseCount > 0,
    JSON.stringify({ name, evaluated, trueCount, falseCount }),
  );
  return {
    name,
    condition,
    conditionOffset,
    bodyOffset,
    evaluated,
    trueCount,
    falseCount,
    evaluationCountDerivation:
      name === "resize"
        ? {
            functionEntries: fn.ranges[0].count,
            earlyReturnCount: countAt(earlyReturnOffset),
            earlyReturnOffset,
          }
        : { nativeRangeCountAtCondition: evaluated },
  };
});
const result = {
  method:
    "Native Node/V8 Profiler.startPreciseCoverage(detailed=true) over exact extracted production render-step function",
  node: process.version,
  v8: process.versions.v8,
  sourcePath,
  sourceFileSha256: hash(source),
  extractedFunctionSha256: hash(renderstep),
  compiledScriptSha256: hash(code),
  sourceStartOffset: start + marker.length,
  branches,
  coveredOutcomes: branches.length * 2,
  totalOutcomes: branches.length * 2,
  events,
  rawCoverage: script,
  limitations: [
    "Node V8 runs the exact production function with host-op inputs and exact production matches/flip/viewport callbacks; it is not the surf SDK isolate.",
    "The separate real PageSession integration proves actual native preference/wire/media/CSS/events behavior. Native surf SDK V8 15.8.62.31 precise coverage crashes before collection; this Node/V8 14.6 result does not replace native SDK counters.",
  ],
};
writeFileSync(`${dir}/node-v8-renderstep-coverage.json`, JSON.stringify(result, null, 2));
writeFileSync(
  `${dir}/node-v8-raw-coverage.json`,
  JSON.stringify({ result: [script], timestamp: precise.timestamp }, null, 2),
);
await post("Profiler.stopPreciseCoverage");
await post("Profiler.disable");
session.disconnect();
console.log(
  JSON.stringify(
    {
      outputDirectory: dir,
      branches,
      coveredOutcomes: result.coveredOutcomes,
      totalOutcomes: result.totalOutcomes,
      extractedFunctionSha256: result.extractedFunctionSha256,
    },
    null,
    2,
  ),
);

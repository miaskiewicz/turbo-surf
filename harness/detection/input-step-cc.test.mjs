import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const path = new URL("../../rust/crates/turbo-surf-render/src/host_input.js", import.meta.url);
const source = readFileSync(path, "utf8");
const start = source.indexOf("  function immediateDeviceStep(step)");
const end = source.indexOf("\n  // One owner-scoped maintenance", start);
assert.ok(start >= 0 && end > start);
const text = source.slice(start, end);
const sourceUrl = `${path.href}#input-step-cc-unit.js`;
const profiler = new inspector.Session();
profiler.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) => {
    profiler.post(method, params, (error, result) => (error ? reject(error) : resolve(result)));
  });
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });
after(async () => {
  const coverage = await post("Profiler.takePreciseCoverage");
  const scripts = coverage.result.filter((script) => script.url === sourceUrl);
  assert.ok(scripts.length > 0, "actual extracted input functions must be measured");
  if (process.env.TURBO_SURF_INPUT_STEP_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_INPUT_STEP_COVERAGE,
      JSON.stringify(
        {
          sourceUrl,
          source: text,
          sourceSha256: createHash("sha256").update(text).digest("hex"),
          hostSourceSha256: createHash("sha256").update(source).digest("hex"),
          scripts,
          scope:
            "Exact immediateDeviceStep/editableInputStep/input source; unit controls, not whole driver or native DOM coverage",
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
  const target = { id: "active" };
  const options = { editReturn: undefined, pressReturn: undefined, gate: undefined };
  const context = vm.createContext({
    apply: Reflect.apply,
    document: {},
    ownDescriptor: Object.getOwnPropertyDescriptor,
    max: Math.max,
    checkInput() {
      calls.push(["check"]);
      if (options.checkError) throw options.checkError;
    },
    activeElement() {
      calls.push(["target"]);
      if (options.targetError) throw options.targetError;
      return target;
    },
    hostString(value) {
      calls.push(["string", value]);
      return String(value);
    },
    hostNumber(value) {
      calls.push(["number", value]);
      return Number(value);
    },
    keyboard: {
      begin() {
        calls.push(["begin"]);
      },
      transition(value) {
        calls.push(["modifier", value]);
      },
    },
    sendPointer(kind, point) {
      calls.push([kind, [...point]]);
      options.sync?.(kind);
    },
    dragLifecycle(value) {
      calls.push(["drag", value]);
      options.sync?.("drag");
    },
    inputGuard(value) {
      calls.push(["guard", value]);
    },
    mouseCommand(value, run) {
      calls.push(["mouse", value, run]);
      return options.gate;
    },
    wait(value) {
      calls.push(["wait", value]);
      return options.gate;
    },
    keyboardCommand(value, run) {
      calls.push(["keyboard", value, run]);
      return options.gate;
    },
    immediateStep(step) {
      calls.push(["immediate"]);
      return !!step.immediate;
    },
    edit(node, value, run, timing) {
      calls.push(["edit", node, value, run, timing]);
      return options.editReturn;
    },
    pressKey(node, value, run, dwell, information) {
      calls.push(["press", node, value, run, dwell, information]);
      options.pressSync?.();
      return options.pressReturn;
    },
    humanPlan(steps, configuration) {
      calls.push(["human", configuration]);
      return steps;
    },
  });
  vm.runInContext("let activeRun = 0;", context);
  const functions = vm.runInContext(
    `${text}\n({immediateDeviceStep,editableInputStep,input})`,
    context,
    { filename: sourceUrl },
  );
  return {
    calls,
    target,
    options,
    ...functions,
    bump: () => vm.runInContext("++activeRun", context),
  };
}
const operations = (calls) =>
  calls
    .filter(
      ([kind]) => !["begin", "check", "target", "immediate", "string", "number"].includes(kind),
    )
    .map(([kind]) => kind);

test("device helper preserves touch/drag/guard priority and zero guard values", () => {
  const f = fixture();
  assert.equal(
    f.immediateDeviceStep({ touch: { x: 1, y: 2 }, drag: "ignored", inputGuard: 3 }),
    true,
  );
  assert.equal(f.immediateDeviceStep({ drag: "payload", inputGuard: 3 }), true);
  for (const value of [0, false, ""])
    assert.equal(f.immediateDeviceStep({ inputGuard: value }), true);
  for (const value of [null, undefined])
    assert.equal(f.immediateDeviceStep({ inputGuard: value }), false);
  assert.equal(f.immediateDeviceStep({}), false);
  assert.deepEqual(operations(f.calls), ["touch", "drag", "guard", "guard", "guard"]);
  assert.deepEqual(f.calls[0], ["touch", [1, 2]]);
});

test("editable helper returns exact promises or synchronous undefined and preserves read/coercion order", () => {
  const f = fixture();
  const editPromise = Promise.resolve("edit");
  const pressPromise = Promise.resolve("press");
  f.options.editReturn = editPromise;
  f.options.pressReturn = pressPromise;
  assert.strictEqual(
    f.editableInputStep({ type: 0, press: "ignored", keyTiming: "timing" }, 7),
    editPromise,
  );
  assert.deepEqual(f.calls, [["target"], ["string", 0], ["edit", f.target, "0", 7, "timing"]]);
  f.calls.length = 0;
  assert.strictEqual(
    f.editableInputStep({ type: null, press: false, keyDwell: 9, keyInfo: "info" }, 8),
    pressPromise,
  );
  assert.deepEqual(f.calls, [
    ["target"],
    ["string", false],
    ["press", f.target, "false", 8, 9, "info"],
  ]);
  f.options.pressReturn = undefined;
  assert.strictEqual(f.editableInputStep({ press: "Escape" }, 9), undefined);
  assert.throws(() => f.editableInputStep({ type: null, press: null }, 1), /Unsupported/);
  assert.throws(() => f.editableInputStep({}, 1), /Unsupported/);
  f.options.targetError = Error("target first");
  assert.throws(
    () =>
      f.editableInputStep(
        {
          get type() {
            throw Error("wrong order");
          },
        },
        1,
      ),
    /target first/,
  );
  delete f.options.targetError;
  assert.throws(
    () =>
      f.editableInputStep(
        {
          type: {
            toString() {
              throw Error("coercion");
            },
          },
        },
        1,
      ),
    /coercion/,
  );
});

test("complete input priority and default routing preserve step order", async () => {
  const f = fixture();
  await f.input([
    {
      modifier: "mod",
      mouse: 1,
      touch: { x: 1, y: 2 },
      drag: 1,
      inputGuard: 1,
      wait: 1,
      keyboard: 1,
      immediate: true,
      type: 1,
    },
    { mouse: "mouse", touch: { x: 1, y: 2 }, drag: 1 },
    { touch: { x: 2, y: 3 }, drag: 1, inputGuard: 1 },
    { drag: "drag", inputGuard: 1 },
    { inputGuard: 0, wait: 1 },
    { wait: -5, keyboard: 1 },
    { keyboard: 0, immediate: true },
    { immediate: true, type: "ignored" },
    { type: "text", press: "ignored" },
    { press: "Enter" },
  ]);
  assert.deepEqual(operations(f.calls), [
    "modifier",
    "mouse",
    "touch",
    "drag",
    "guard",
    "wait",
    "keyboard",
    "edit",
    "press",
  ]);
  assert.deepEqual(
    f.calls.find(([kind]) => kind === "wait"),
    ["wait", 0],
  );
  assert.equal(f.calls.filter(([kind]) => kind === "check").length, 10);
  assert.equal(f.calls[0][0], "begin");
  await assert.rejects(f.input([{}]), /Unsupported/);
  f.options.checkError = Error("admission stopped");
  await assert.rejects(f.input([{ modifier: "not-run" }]), /admission stopped/);
  assert.ok(!f.calls.some(([kind, value]) => kind === "modifier" && value === "not-run"));
});

test("touch and drag advance synchronously before reentrant microtasks", async () => {
  const f = fixture();
  const timeline = [];
  f.options.sync = (kind) => {
    timeline.push(kind);
    queueMicrotask(() => {
      timeline.push(`micro:${kind}`);
      f.bump();
    });
  };
  const result = f.input([
    { touch: { x: 1, y: 2 } },
    { drag: "payload" },
    { modifier: "after-sync" },
  ]);
  assert.deepEqual(timeline, ["touch", "drag"]);
  assert.deepEqual(operations(f.calls), ["touch", "drag", "modifier"]);
  await result;
  assert.deepEqual(timeline, ["touch", "drag", "micro:touch", "micro:drag"]);
  const stopped = fixture();
  stopped.options.sync = () => stopped.bump();
  await stopped.input([{ touch: { x: 0, y: 0 } }, { modifier: "not-run" }]);
  assert.deepEqual(operations(stopped.calls), ["touch"]);
});

function deferred() {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
function awaitedStep(kind) {
  if (kind === "mouse") return { mouse: "mouse" };
  if (kind === "wait") return { wait: 0 };
  if (kind === "keyboard") return { keyboard: "keyboard" };
  if (kind === "edit") return { type: "text" };
  return { press: "Enter" };
}
test("mouse wait keyboard edit and press await original completion before next step", async () => {
  for (const kind of ["mouse", "wait", "keyboard", "edit", "press"]) {
    const f = fixture();
    const gate = deferred();
    f.options.gate = gate.promise;
    f.options.editReturn = gate.promise;
    f.options.pressReturn = gate.promise;
    const result = f.input([awaitedStep(kind), { modifier: "after" }]);
    assert.deepEqual(operations(f.calls), [kind]);
    gate.resolve();
    await result;
    assert.deepEqual(operations(f.calls), [kind, "modifier"]);
  }
});
test("active run cancellation while awaited stops the next step", async () => {
  for (const kind of ["mouse", "wait", "keyboard", "edit", "press"]) {
    const f = fixture();
    const gate = deferred();
    f.options.gate = gate.promise;
    f.options.editReturn = gate.promise;
    f.options.pressReturn = gate.promise;
    const result = f.input([awaitedStep(kind), { modifier: "must-not-run" }]);
    f.bump();
    gate.resolve();
    await result;
    assert.deepEqual(operations(f.calls), [kind]);
  }
});

test("single human descriptor expands once without invoking accessors or inherited plans", async () => {
  const f = fixture();
  const plan = { steps: [{ modifier: "planned" }], options: { pacing: "fixture" } };
  await f.input([{ human: plan }]);
  assert.deepEqual(operations(f.calls), ["human", "modifier"]);
  assert.strictEqual(f.calls[1][1], plan.options);
  const accessor = { immediate: true };
  Object.defineProperty(accessor, "human", {
    get() {
      throw Error("must not read getter");
    },
  });
  await f.input([accessor]);
  const inherited = Object.assign(Object.create({ human: plan }), { immediate: true });
  await f.input([inherited]);
  await f.input([{ human: null, immediate: true }]);
  await f.input([{ human: plan, immediate: true }, { modifier: "no-expansion" }]);
  await f.input([]);
  assert.equal(f.calls.filter(([kind]) => kind === "human").length, 1);
  assert.ok(f.calls.some(([kind, value]) => kind === "modifier" && value === "no-expansion"));
});

test("synchronous press completion adds no microtask before the next step", async () => {
  const f = fixture();
  const timeline = [];
  f.options.pressSync = () => {
    timeline.push("press");
    queueMicrotask(() => {
      timeline.push("micro");
      f.bump();
    });
  };
  const result = f.input([{ press: "Tab" }, { modifier: "after-press" }]);
  assert.deepEqual(operations(f.calls), ["press", "modifier"]);
  assert.deepEqual(timeline, ["press"]);
  await result;
  assert.deepEqual(timeline, ["press", "micro"]);
});

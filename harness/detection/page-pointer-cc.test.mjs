// Exact host routing functions. Native input cohorts cover the device itself.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";
const path = new URL("../../rust/crates/turbo-surf-render/src/host_input.js", import.meta.url);
const source = readFileSync(path, "utf8");
const start = source.indexOf("  function routePointerAt(kind, point, command)");
const end = source.indexOf("  function sendPointer(", start);
assert.ok(start >= 0 && end > start, "extract the applied routing helper and entry");
const text = source.slice(start, end);
const sourceUrl = `${path.href}#page-pointer-cc-unit.js`;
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
  assert.ok(scripts.length > 0, "measure the exact routing functions");
  if (process.env.TURBO_SURF_PAGE_POINTER_CC_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_PAGE_POINTER_CC_COVERAGE,
      JSON.stringify(
        {
          sourceUrl,
          source: text,
          sourceSha256: createHash("sha256").update(text).digest("hex"),
          hostSourceSha256: createHash("sha256").update(source).digest("hex"),
          scripts,
          scope: "Exact pagePointer and routePointerAt unit controls; not native device coverage",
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
  const point = [12.5, 30.25];
  const command = { button: "left" };
  const context = {
    engaged: false,
    activeChild: null,
    activeFrame: null,
    active: true,
    captured: false,
    nextChild: null,
    hit: { id: "hit" },
    document: { id: "document" },
    inputWindow: { id: "window" },
    ops: {
      op_window_active(window) {
        calls.push(["active", window]);
        return context.active;
      },
      op_host_child_pointer(document, hit) {
        calls.push(["child-query", document, hit]);
        return context.nextChild;
      },
    },
    localHit(point) {
      calls.push(["hit", point]);
      return context.hit;
    },
    captureHere() {
      calls.push(["capture-here"]);
      return context.captured;
    },
    boundaryAt(...args) {
      calls.push(["boundary", ...args]);
    },
    pointerAction(...args) {
      calls.push(["action", ...args]);
      return "ignored action result";
    },
    touchAt(point) {
      calls.push(["touch", point]);
      return "touch result";
    },
    cancelPointerState(point) {
      calls.push(["cancel", point]);
    },
    reconcileAt(...args) {
      calls.push(["reconcile", ...args]);
    },
    wheelPointer(...args) {
      calls.push(["wheel", ...args]);
    },
  };
  vm.createContext(context);
  const run = vm.runInContext(`${text};({pagePointer,routePointerAt})`, context, {
    filename: sourceUrl,
  });
  function child(id, captured = false) {
    return (kind, ...args) => {
      calls.push([id, kind, ...args]);
      return kind === "capture" ? captured : "ignored child result";
    };
  }
  return { context, calls, point, command, run, child };
}
function names(f) {
  return f.calls.map((row) => row[0]);
}
test("retired windows reject before any routing and preserve current state", () => {
  const f = fixture();
  const child = f.child("old");
  const frame = { id: "frame" };
  Object.assign(f.context, { active: false, activeChild: child, activeFrame: frame });
  assert.equal(f.run.pagePointer("touch", f.point, f.command), false);
  assert.deepEqual(names(f), ["active"]);
  assert.equal(f.context.activeChild, child);
  assert.equal(f.context.activeFrame, frame);
  assert.equal(f.context.engaged, false);
});
test("touch cancel reconcile and wheel keep their special paths and return values", () => {
  const f = fixture();
  assert.equal(f.run.pagePointer("touch", f.point, f.command), "touch result");
  assert.deepEqual(names(f), ["active", "touch"]);
  assert.equal(f.context.engaged, false);
  f.calls.length = 0;
  assert.equal(f.run.pagePointer("cancel", f.point, f.command), undefined);
  assert.deepEqual(f.calls[1], ["cancel", f.point]);
  assert.equal(f.context.engaged, false);
  f.calls.length = 0;
  assert.equal(f.run.pagePointer("reconcile", f.point, f.command), undefined);
  assert.deepEqual(f.calls[1], ["reconcile", f.point, f.command]);
  assert.equal(f.context.engaged, false);
  f.calls.length = 0;
  assert.equal(f.run.pagePointer("wheel", f.point, f.command), undefined);
  assert.deepEqual(f.calls[1], ["wheel", f.point, f.command]);
  assert.equal(f.context.engaged, true);
});
test("capture queries preserve local priority child fallback and boolean results", () => {
  const f = fixture();
  f.context.activeChild = f.child("child", true);
  f.context.captured = { id: "local capture" };
  assert.equal(f.run.pagePointer("capture"), true);
  assert.deepEqual(names(f), ["active", "capture-here"]);
  f.calls.length = 0;
  f.context.captured = false;
  assert.equal(f.run.pagePointer("capture"), true);
  assert.deepEqual(f.calls[2], ["child", "capture"]);
  f.context.activeChild = f.child("child", false);
  assert.equal(f.run.pagePointer("capture"), false);
  f.context.activeChild = null;
  assert.equal(f.run.pagePointer("capture"), false);
  assert.equal(f.context.engaged, false);
});
test("leave forwards first then clears child and frame before the null boundary", () => {
  const f = fixture();
  f.context.activeChild = f.child("child");
  f.context.activeFrame = { id: "frame" };
  assert.equal(f.run.pagePointer("leave", f.point, f.command), undefined);
  assert.deepEqual(names(f), ["active", "child", "boundary"]);
  assert.deepEqual(f.calls[1], ["child", "leave", f.point, f.command]);
  assert.deepEqual(f.calls[2], ["boundary", null, f.point, f.command]);
  assert.equal(f.context.activeChild, null);
  assert.equal(f.context.activeFrame, null);
  f.calls.length = 0;
  f.run.pagePointer("leave", f.point, f.command);
  assert.deepEqual(names(f), ["active", "boundary"]);
  assert.equal(f.context.engaged, false);
});
test("uncaptured local movement and unknown kinds keep action arguments and ignore its result", () => {
  const f = fixture();
  f.context.activeFrame = { id: "old frame" };
  assert.equal(f.run.routePointerAt("unknown", f.point, f.command), undefined);
  assert.deepEqual(names(f), ["hit", "capture-here", "child-query", "action"]);
  assert.deepEqual(f.calls[3], ["action", "unknown", f.context.hit, null, f.point, f.command]);
  assert.equal(f.context.activeFrame, null);
  assert.equal(f.context.engaged, true);
  f.calls.length = 0;
  assert.equal(f.run.pagePointer("move", f.point, f.command), undefined);
  assert.deepEqual(names(f), ["active", "hit", "capture-here", "child-query", "action"]);
});
test("new child routing leaves the old child and updates frame before dispatch", () => {
  const f = fixture();
  f.context.activeChild = f.child("old");
  const child = f.child("new");
  f.context.nextChild = child;
  assert.equal(f.run.pagePointer("down", f.point, f.command), undefined);
  assert.deepEqual(names(f), [
    "active",
    "hit",
    "old",
    "capture-here",
    "child-query",
    "old",
    "boundary",
    "new",
  ]);
  assert.deepEqual(f.calls[2], ["old", "capture"]);
  assert.deepEqual(f.calls[5], ["old", "leave", f.point, f.command]);
  assert.deepEqual(f.calls[6], ["boundary", f.context.hit, f.point, f.command]);
  assert.deepEqual(f.calls[7], ["new", "down", f.point, f.command]);
  assert.equal(f.context.activeChild, child);
  assert.equal(f.context.activeFrame, f.context.hit);
  f.calls.length = 0;
  f.run.pagePointer("move", f.point, f.command);
  assert.equal(f.calls.filter((row) => row[1] === "leave").length, 0);
});
test("captured child keeps its frame while local capture can take priority", () => {
  const f = fixture();
  const frame = { id: "captured frame" };
  const child = f.child("child", true);
  Object.assign(f.context, { activeChild: child, activeFrame: frame });
  assert.equal(f.run.pagePointer("move", f.point, f.command), undefined);
  assert.deepEqual(names(f), ["active", "hit", "child", "capture-here", "boundary", "child"]);
  assert.deepEqual(f.calls[4], ["boundary", frame, f.point, f.command]);
  assert.equal(f.context.activeFrame, frame);
  assert.equal(f.context.activeChild, child);
  f.calls.length = 0;
  f.context.captured = { id: "local capture" };
  assert.equal(f.run.pagePointer("up", f.point, f.command), undefined);
  assert.deepEqual(names(f), ["active", "hit", "child", "capture-here", "child", "action"]);
  assert.deepEqual(f.calls[4], ["child", "leave", f.point, f.command]);
  assert.equal(f.context.activeChild, null);
  assert.equal(f.context.activeFrame, null);
});

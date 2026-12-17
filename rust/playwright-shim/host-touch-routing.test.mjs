// Exercise host policy and frame routing without a native build.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(
  new URL("../crates/turbo-surf-render/src/host_input.js", import.meta.url),
  "utf8",
);
const start = source.indexOf("  function touchAt(point)");
const end = source.indexOf("  function pagePointer", start);
function fixture(options = {}) {
  const calls = [];
  const hit = options.hit === undefined ? { id: "hit" } : options.hit;
  const touch = runInNewContext(source.slice(start, end) + ";touchAt", {
    document: {},
    checkInput: () => calls.push("check"),
    localHit: () => hit,
    backdropOf: () => options.backdrop || null,
    matches() {
      return !!options.disabled;
    },
    focus() {
      calls.push(["focus", this.id]);
    },
    apply: Reflect.apply,
    ops: {
      op_host_child_pointer: () => options.child && ((kind, point) => calls.push([kind, ...point])),
      op_host_pointer_coordinates: (_document, x, y) => [x - 10, y - 20],
      op_host_touch: (_document, target, coordinates, focus) => {
        calls.push([target.id, ...coordinates.client, ...coordinates.screen]);
        focus(target);
      },
    },
  });
  return { calls, touch };
}

test("host touch uses frame-local clients, root screen coordinates and captured focus", () => {
  const { calls, touch } = fixture();
  touch([30.25, 40.5]);
  assert.deepEqual(calls, ["check", ["hit", 20.25, 20.5, 30.25, 40.5], ["focus", "hit"], "check"]);
});

test("host touch descends child frames and targets a modal backdrop owner", () => {
  const child = fixture({ child: true });
  child.touch([30, 40]);
  assert.deepEqual(child.calls, ["check", ["touch", 30, 40]]);
  const modal = fixture({ backdrop: { id: "dialog" } });
  modal.touch([30, 40]);
  assert.equal(modal.calls[1][0], "dialog");
});

test("host touch rejects missing hits and unsupported disabled targets", () => {
  assert.throws(() => fixture({ hit: null }).touch([30, 40]), /under the point/);
  assert.throws(() => fixture({ disabled: true }).touch([30, 40]), /disabled/);
});

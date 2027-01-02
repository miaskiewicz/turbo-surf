import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const path = new URL("../../rust/crates/turbo-surf-render/src/host_input.js", import.meta.url);
const source = readFileSync(path, "utf8");
const start = source.indexOf("  function releaseClick(");
const end = source.indexOf("\n  function finishPointerRelease(", start);
assert.ok(start >= 0 && end > start);
const releaseSource = source.slice(start, end);

// Native integration owns CSS matching. Isolate the real release decision here.
function fixture() {
  const events = [];
  const device = { downTarget: null };
  const context = vm.createContext({
    device,
    apply: Reflect.apply,
    matches(selector) {
      assert.equal(selector, ":disabled");
      return this.nativeDisabled;
    },
    openDialog() {
      return this.open;
    },
    clickTarget(_down, target) {
      return target;
    },
    fire(target, constructor, type, init) {
      events.push({ target, constructor, type, detail: init.detail });
    },
    legacyPointerInit(init, mouseInit) {
      return { ...init, clientX: mouseInit.clientX, clientY: mouseInit.clientY };
    },
  });
  const release = vm.runInContext(`${releaseSource}\nreleaseClick`, context, {
    filename: `${path.href}#releaseClick`,
  });
  return { device, events, release };
}

function send(f, target, detail = 2, button = 0, captured = null, locked = null, backdrop = null) {
  f.device.downTarget = target;
  f.release(target, captured, locked, { button, detail }, {}, {}, backdrop);
  assert.equal(f.device.downTarget, null, "release always clears the pending press");
}

test("native disabled release blocks click and dblclick without keeping a pending press", () => {
  const f = fixture();
  const disabled = { nativeDisabled: true };
  send(f, disabled);
  assert.deepEqual(f.events, []);
  send(f, disabled, 1, 2);
  assert.deepEqual(f.events, []);
  // Matching comes from the captured native method, not an own guest method.
  const ordinary = {
    nativeDisabled: false,
    disabled: true,
    matches() {
      throw Error("guest");
    },
  };
  send(f, ordinary);
  assert.deepEqual(
    f.events.map((e) => [e.type, e.detail]),
    [
      ["click", 2],
      ["dblclick", 2],
    ],
  );
});

test("enabled default and double release preserve sequence and native button policy", () => {
  const f = fixture();
  const enabled = { nativeDisabled: false };
  send(f, enabled, 1);
  send(f, enabled);
  send(f, enabled, 2, 2);
  assert.deepEqual(
    f.events.map((e) => [e.type, e.detail]),
    [
      ["click", 1],
      ["click", 2],
      ["dblclick", 2],
      ["auxclick", 2],
    ],
  );
});

test("capture, lock, missing press and closed backdrop retain existing release choices", () => {
  const f = fixture();
  const enabled = { nativeDisabled: false };
  const disabled = { nativeDisabled: true };
  send(f, enabled, 2, 0, disabled);
  send(f, enabled, 2, 0, null, disabled);
  assert.deepEqual(f.events, []);
  send(f, enabled, 2, 0, null, null, { open: false });
  assert.deepEqual(f.events, []);
  send(f, enabled, 2, 0, enabled, null, { open: true });
  assert.equal(f.events.length, 2);
  f.events.length = 0;
  f.device.downTarget = null;
  f.release(enabled, null, null, { button: 0, detail: 2 }, {}, {}, null);
  send(f, null);
  assert.deepEqual(f.events, []);
});

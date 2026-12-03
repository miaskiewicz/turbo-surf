import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { test } from "node:test";

const sourceUrl = new URL(
  "../../rust/crates/turbo-surf-render/src/host_keyboard_modifiers.js",
  import.meta.url,
);
const source = readFileSync(sourceUrl, "utf8");
const create = new vm.Script(`${source}\n_createHostKeyboardModifiers`, {
  filename: fileURLToPath(sourceUrl),
}).runInNewContext();
const plain = (value) => JSON.parse(JSON.stringify(value));

test("retired operation rollback restores its captured device only", () => {
  const oldDevice = Object.create(null);
  const nextDevice = Object.create(null);
  let current = oldDevice;
  const events = [];
  const keyboard = create(
    () => current,
    (...args) => events.push(args),
    () => "focused",
  );
  keyboard.begin();
  keyboard.transition({ kind: "down", key: "Shift" });
  keyboard.begin();
  keyboard.transition({ kind: "down", key: "Control" });
  current = nextDevice;
  const nextKeyboard = create(
    () => nextDevice,
    () => {},
    () => "next",
  );
  nextKeyboard.begin();
  nextKeyboard.transition({ kind: "down", key: "Meta" });
  keyboard.cancel();
  keyboard.cancel();
  assert.equal(oldDevice.keyboardModifiers, 8);
  assert.equal(nextDevice.keyboardModifiers, 4);
  assert.equal(events.length, 2, "abort must not synthesize late keyboard events");
  assert.deepEqual(plain(keyboard.flags()), {
    altKey: false,
    ctrlKey: false,
    metaKey: true,
    shiftKey: false,
  });
});

test("explicit pointer overrides cannot alter held key state", () => {
  const device = Object.create(null);
  const events = [];
  let target = "first";
  const keyboard = create(
    () => device,
    (...args) => events.push(args),
    () => target,
  );
  keyboard.cancel();
  assert.deepEqual(plain(keyboard.flags()), {
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
  });
  keyboard.begin();
  for (const key of ["Alt", "Control", "Meta", "Shift"]) keyboard.transition({ kind: "down", key });
  keyboard.transition({ kind: "down", key: "Shift" });
  assert.equal(events.at(-1)[3].repeat, true);
  assert.deepEqual(plain(keyboard.flags([])), {
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
  });
  assert.deepEqual(plain(keyboard.flags(["Control", "Shift"])), {
    altKey: false,
    ctrlKey: true,
    metaKey: false,
    shiftKey: true,
  });
  assert.equal(device.keyboardModifiers, 15);
  target = "second";
  for (const key of ["Alt", "Control", "Meta", "Shift"]) keyboard.transition({ kind: "up", key });
  keyboard.transition({ kind: "up", key: "Shift" });
  assert.equal(events.at(-1)[0], "second");
  assert.equal(events.at(-1)[2], "keyup");
  assert.equal(events.at(-1)[3].repeat, false);
  assert.equal(device.keyboardModifiers, 0);
  assert.equal(keyboard.isModifier("Shift"), true);
  assert.equal(keyboard.isModifier("Enter"), false);
  assert.equal(keyboard.isModifier("__proto__"), false);
});

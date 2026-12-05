import assert from "node:assert/strict";
import test from "node:test";
import { makeKeyboard } from "./keyboard.mjs";

// The main-page keyboard routes through the native trusted keyboard (#568): a press
// carries its hold as `hold_ms` and a type carries its per-key cadence as `interval_ms`,
// each in ONE native command — not a shim-side down/sleep/up loop per character.
function nativeHarness() {
  const commands = [];
  const keyboard = makeKeyboard({
    async _ensureLive() {},
    async _keyboardInput(batch) {
      commands.push(...batch);
    },
  });
  return { keyboard, commands };
}

test("press hold and type cadence map to native hold_ms / interval_ms in single commands", async () => {
  const { keyboard, commands } = nativeHarness();
  await keyboard.press("a");
  await keyboard.press("b", { delay: 11 });
  await keyboard.type("cd", { delay: 25 });
  assert.deepEqual(commands, [
    { op: "press", code: "KeyA", modifiers: [], hold_ms: 0 },
    { op: "press", code: "KeyB", modifiers: [], hold_ms: 11 },
    // The whole string is one native type command carrying the cadence.
    { op: "type", text: "cd", interval_ms: 25 },
  ]);
});

test("a bare modifier press still holds for its delay via down/sleep/up", async (t) => {
  const delays = [];
  t.mock.method(globalThis, "setTimeout", (callback, delay) => {
    delays.push(delay);
    callback();
  });
  const { keyboard, commands } = nativeHarness();
  await keyboard.press("Shift", { delay: 7 });
  assert.deepEqual(commands, [
    { op: "down", code: "ShiftLeft" },
    { op: "up", code: "ShiftLeft" },
  ]);
  assert.deepEqual(delays, [7]);
});

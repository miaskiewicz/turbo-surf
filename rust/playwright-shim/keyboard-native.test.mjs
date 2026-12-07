import assert from "node:assert/strict";
import test from "node:test";
import { makeKeyboard } from "./keyboard.mjs";

// The main page (no parent) routes page.keyboard through the native trusted keyboard
// (#568). These tests pin the Playwright-token → native-command mapping with a fake page
// that captures each native batch; the render side re-validates every descriptor.
function harness() {
  const commands = [];
  const inserts = [];
  const keyboard = makeKeyboard({
    async _ensureLive() {},
    async _keyboardInput(batch) {
      commands.push(...batch);
    },
    async _sessionEval(script, options) {
      inserts.push({ script, options });
    },
  });
  return { keyboard, commands, inserts };
}

test("down/up emit physical-code commands; modifiers and named keys resolve", async () => {
  const { keyboard, commands } = harness();
  await keyboard.down("a");
  await keyboard.up("a");
  await keyboard.down("Shift");
  await keyboard.up("Shift");
  await keyboard.down("ArrowLeft");
  await keyboard.down("ShiftRight");
  assert.deepEqual(commands, [
    { op: "down", code: "KeyA" },
    { op: "up", code: "KeyA" },
    { op: "down", code: "ShiftLeft" },
    { op: "up", code: "ShiftLeft" },
    { op: "down", code: "ArrowLeft" },
    { op: "down", code: "ShiftRight" },
  ]);
});

test("press maps a plain key, a chord, and injects Shift for shifted glyphs", async () => {
  const { keyboard, commands } = harness();
  await keyboard.press("Enter");
  await keyboard.press("Control+a");
  await keyboard.press("A"); // uppercase → Shift injected
  await keyboard.press("!"); // shifted digit → Shift injected
  await keyboard.press("Shift+A"); // Shift already present → not duplicated
  await keyboard.press("Control+Control+c"); // duplicate modifier token → deduped
  assert.deepEqual(commands, [
    { op: "press", code: "Enter", modifiers: [], hold_ms: 0 },
    { op: "press", code: "KeyA", modifiers: ["ControlLeft"], hold_ms: 0 },
    { op: "press", code: "KeyA", modifiers: ["ShiftLeft"], hold_ms: 0 },
    { op: "press", code: "Digit1", modifiers: ["ShiftLeft"], hold_ms: 0 },
    { op: "press", code: "KeyA", modifiers: ["ShiftLeft"], hold_ms: 0 },
    { op: "press", code: "KeyC", modifiers: ["ControlLeft"], hold_ms: 0 },
  ]);
});

test("a literal plus and the ControlOrMeta alias resolve per platform", async () => {
  const { keyboard, commands } = harness();
  await keyboard.press("+");
  await keyboard.press("ControlOrMeta+q");
  const modifier = process.platform === "darwin" ? "MetaLeft" : "ControlLeft";
  assert.deepEqual(commands, [
    { op: "press", code: "Equal", modifiers: ["ShiftLeft"], hold_ms: 0 },
    { op: "press", code: "KeyQ", modifiers: [modifier], hold_ms: 0 },
  ]);
});

test("type sends the whole string in one command with optional cadence", async () => {
  const { keyboard, commands } = harness();
  await keyboard.type("Ab 9");
  await keyboard.type("");
  assert.deepEqual(commands, [
    { op: "type", text: "Ab 9", interval_ms: 0 },
    { op: "type", text: "", interval_ms: 0 },
  ]);
});

test("insertText stays on the faithful guest edit path (no native key equivalent)", async () => {
  const { keyboard, commands, inserts } = harness();
  await keyboard.insertText("héllo");
  assert.equal(commands.length, 0);
  assert.equal(inserts.length, 1);
  assert.deepEqual(inserts[0].options, { waitForBindings: false });
  assert.match(inserts[0].script, /editKeyboardText/);
  assert.match(inserts[0].script, /insertText/);
});

test("Esc alias, physical codes, and Space token all resolve", async () => {
  const { keyboard, commands } = harness();
  await keyboard.press("Esc");
  await keyboard.press("KeyZ");
  await keyboard.press("Digit0");
  await keyboard.press("Space");
  assert.deepEqual(commands, [
    { op: "press", code: "Escape", modifiers: [], hold_ms: 0 },
    { op: "press", code: "KeyZ", modifiers: [], hold_ms: 0 },
    { op: "press", code: "Digit0", modifiers: [], hold_ms: 0 },
    { op: "press", code: "Space", modifiers: [], hold_ms: 0 },
  ]);
});

test("every punctuation glyph class maps to its physical key", async () => {
  const { keyboard, commands } = harness();
  // unshifted punctuation, a shifted-punct glyph, a bare digit, and the space character
  await keyboard.press("-");
  await keyboard.press(":");
  await keyboard.press("5");
  await keyboard.press(" ");
  assert.deepEqual(commands, [
    { op: "press", code: "Minus", modifiers: [], hold_ms: 0 },
    { op: "press", code: "Semicolon", modifiers: ["ShiftLeft"], hold_ms: 0 },
    { op: "press", code: "Digit5", modifiers: [], hold_ms: 0 },
    { op: "press", code: "Space", modifiers: [], hold_ms: 0 },
  ]);
});

test("an unsupported key is rejected honestly rather than silently dropped", async () => {
  const { keyboard, commands } = harness();
  await assert.rejects(() => keyboard.press("€"), /not supported by the native US layout/);
  await assert.rejects(() => keyboard.press("NoSuchKey"), /not supported by the native US layout/);
  // The backquote glyph still resolves (unshifted punctuation).
  await keyboard.down("`");
  assert.deepEqual(commands, [{ op: "down", code: "Backquote" }]);
});

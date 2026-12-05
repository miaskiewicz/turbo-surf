import { keyboardDefaultsSource } from "./keyboard-defaults.mjs";

// ─── Playwright key token → native US-layout key (#568) ──────────────────────
// The native keyboard protocol (#542) is physical-`code` based. The shim speaks
// Playwright's key names, so a resolver maps each token to the native `code` and
// whether that glyph needs Shift. The render side re-validates every descriptor,
// so a drift here surfaces as a clear rejection, never a silently wrong key.

const isMac = process.platform === "darwin";
// `ControlOrMeta` resolves once at load (platform-fixed), like the frame `aliases` map,
// so the per-call resolver carries no OS-specific branch.
const controlOrMeta = isMac ? "Meta" : "Control";
const modifierCode = {
  Shift: "ShiftLeft",
  Control: "ControlLeft",
  Alt: "AltLeft",
  Meta: "MetaLeft",
};
// The eleven editing/control keys the native layout admits.
const namedKeys = new Set([
  "Enter",
  "Tab",
  "Escape",
  "Backspace",
  "Delete",
  "ArrowLeft",
  "ArrowRight",
  "ArrowUp",
  "ArrowDown",
  "Home",
  "End",
]);
// US punctuation glyphs → physical code (unshifted and shifted forms).
const punctUnshifted = {
  "`": "Backquote",
  "-": "Minus",
  "=": "Equal",
  "[": "BracketLeft",
  "]": "BracketRight",
  "\\": "Backslash",
  ";": "Semicolon",
  "'": "Quote",
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
};
const punctShifted = {
  "~": "Backquote",
  _: "Minus",
  "+": "Equal",
  "{": "BracketLeft",
  "}": "BracketRight",
  "|": "Backslash",
  ":": "Semicolon",
  '"': "Quote",
  "<": "Comma",
  ">": "Period",
  "?": "Slash",
};
const digitShifted = {
  ")": "Digit0",
  "!": "Digit1",
  "@": "Digit2",
  "#": "Digit3",
  $: "Digit4",
  "%": "Digit5",
  "^": "Digit6",
  "&": "Digit7",
  "*": "Digit8",
  "(": "Digit9",
};

// Map one printable character to its physical key + Shift requirement, mirroring the
// render-side `resolve_char`. Returns null for anything the US layout can't produce.
function charKey(ch) {
  if (/^[a-z]$/.test(ch)) return { code: `Key${ch.toUpperCase()}`, shift: false };
  if (/^[A-Z]$/.test(ch)) return { code: `Key${ch}`, shift: true };
  if (/^[0-9]$/.test(ch)) return { code: `Digit${ch}`, shift: false };
  if (ch === " ") return { code: "Space", shift: false };
  if (punctUnshifted[ch]) return { code: punctUnshifted[ch], shift: false };
  if (punctShifted[ch]) return { code: punctShifted[ch], shift: true };
  if (digitShifted[ch]) return { code: digitShifted[ch], shift: true };
  return null;
}

// Resolve a Playwright key token to `{ code, shift, modifier }`. Physical codes pass
// through; names and single glyphs are mapped. Unknown tokens throw (honest, like
// Playwright's own "Unknown key").
function nativeKey(token) {
  const text = String(token);
  const resolved = text === "ControlOrMeta" ? controlOrMeta : text === "Esc" ? "Escape" : text;
  if (/^(?:Key[A-Z]|Digit[0-9])$/.test(resolved))
    return { code: resolved, shift: false, modifier: false };
  if (/^(?:Shift|Control|Alt|Meta)(?:Left|Right)$/.test(resolved))
    return { code: resolved, shift: false, modifier: true };
  if (resolved === "Space") return { code: "Space", shift: false, modifier: false };
  if (namedKeys.has(resolved)) return { code: resolved, shift: false, modifier: false };
  if (modifierCode[resolved]) return { code: modifierCode[resolved], shift: false, modifier: true };
  if (resolved.length === 1) {
    const mapped = charKey(resolved);
    if (mapped) return { ...mapped, modifier: false };
  }
  throw new Error(`turbo-surf: keyboard key "${text}" is not supported by the native US layout`);
}

// page.keyboard on the main page (#568): route down/up/press/type through the merged
// native trusted keyboard. One `type` string is ONE native call (not one round-trip per
// character), and held-key/modifier/selection state lives in the native executor, shared
// with page.mouse — not a shim-side Set. Events are `isTrusted` (deliberate; see
// LIMITATIONS). `insertText` has no native-key equivalent (it inserts without key events),
// so it stays on the faithful guest edit path.
function makeNativeKeyboard(page) {
  const send = async (command) => {
    await page._ensureLive();
    await page._keyboardInput([command]);
  };
  const down = (key) => send({ op: "down", code: nativeKey(key).code });
  const up = (key) => send({ op: "up", code: nativeKey(key).code });
  const press = async (chord, { delay = 0 } = {}) => {
    const parts = String(chord) === "+" ? ["+"] : String(chord).split("+");
    const main = nativeKey(parts.pop());
    // A bare modifier press is down→up; the native `press` main key must not be a modifier.
    if (main.modifier) {
      await down(chord);
      if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
      await up(chord);
      return;
    }
    const modifiers = [];
    for (const part of parts) {
      const code = nativeKey(part).code;
      if (!modifiers.includes(code)) modifiers.push(code);
    }
    // A shifted glyph (e.g. "A", "!") carries its own Shift unless one is already held.
    if (main.shift && !modifiers.some((code) => code === "ShiftLeft" || code === "ShiftRight"))
      modifiers.push("ShiftLeft");
    await send({ op: "press", code: main.code, modifiers, hold_ms: delay });
  };
  return {
    press,
    down,
    up,
    async type(text, { delay = 0 } = {}) {
      // The whole string is admitted and dispatched in one native call.
      await send({ op: "type", text: String(text), interval_ms: delay });
    },
    async insertText(text) {
      await page._ensureLive();
      await page._sessionEval(
        `(() => { ${keyboardDefaultsSource()} editKeyboardText(document.activeElement, ${JSON.stringify(String(text))}, "insertText", __tsNs.replaceControlSelection); })()`,
        { waitForBindings: false },
      );
    },
  };
}

// ─── Frame keyboard (guest dispatch) ─────────────────────────────────────────
// A child frame shares the parent session but addresses its own document; native input
// is main-page only (mirroring page.mouse #538), so a frame keeps the untrusted guest
// `KeyboardEvent` dispatch with a local modifier Set, selected in one actor job so a host
// snapshot between keys can't go stale.

const modifierCodes = {
  Shift: "ShiftLeft",
  Control: "ControlLeft",
  Alt: "AltLeft",
  Meta: "MetaLeft",
};
const aliases = {
  Space: " ",
  Esc: "Escape",
  ControlOrMeta: isMac ? "Meta" : "Control",
};
const punctuation = {
  " ": "Space",
  "-": "Minus",
  "=": "Equal",
  "[": "BracketLeft",
  "]": "BracketRight",
  ";": "Semicolon",
  "'": "Quote",
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
  "\\": "Backslash",
  "`": "Backquote",
};

function legacyKeyCode(key) {
  if (key === "Enter") return 13;
  return /^[a-z0-9]$/i.test(key) ? key.toUpperCase().charCodeAt(0) : 0;
}

function keyDefinition(input, pressed) {
  const name = aliases[input] ?? input;
  let key = name;
  let code = modifierCodes[name] ?? punctuation[name] ?? name;
  if (/^[a-z]$/i.test(name)) code = `Key${name.toUpperCase()}`;
  if (/^[0-9]$/.test(name)) code = `Digit${name}`;
  if (/^Key[A-Z]$/.test(name)) key = name.slice(3).toLowerCase();
  if (/^Digit[0-9]$/.test(name)) key = name.slice(5);
  if (/^(Shift|Control|Alt|Meta)(Left|Right)$/.test(name)) key = name.replace(/(Left|Right)$/, "");
  if (/^[a-z]$/.test(key) && (pressed.has("ShiftLeft") || pressed.has("ShiftRight")))
    key = key.toUpperCase();
  return {
    key,
    code,
    keyCode: legacyKeyCode(key),
    location: code.endsWith("Right") ? 2 : code.endsWith("Left") ? 1 : 0,
  };
}

function makeFrameKeyboard(page) {
  const parent = page._parentPage;
  page._assertAttached();
  const parentDocument = parent._readEngine("return __tsNs.shimBindingId();");
  if (!Number.isSafeInteger(parentDocument) || parentDocument <= 0)
    throw new Error("Native keyboard parent identity is unavailable");
  if (parentDocument !== parent._requestContextId) throw new Error("turbo-surf: frame is detached");
  let firstKey = true;
  const pressed = new Set();
  const canceled = new Set();
  const dispatch = async (type, input) => {
    const continuing = pressed.size > 0 || (firstKey && type === "keydown");
    if (type === "keydown" && pressed.size === 0) firstKey = false;
    await parent._ensureLive();
    const definition = keyDefinition(String(input), pressed);
    const repeat = type === "keydown" && pressed.has(definition.code);
    if (type === "keydown") pressed.add(definition.code);
    else pressed.delete(definition.code);
    const has = (name) => pressed.has(`${name}Left`) || pressed.has(`${name}Right`);
    const options = {
      ...definition,
      repeat,
      shiftKey: has("Shift"),
      ctrlKey: has("Control"),
      altKey: has("Alt"),
      metaKey: has("Meta"),
    };
    const script = `(() => {
      ${keyboardDefaultsSource()}
      const element = document.activeElement || document.body || document.documentElement;
      const options = {...${JSON.stringify(options)}, bubbles: true, cancelable: true, view: globalThis};
      let allowed = element.dispatchEvent(new KeyboardEvent(${JSON.stringify(type)}, options));
      if (allowed && ${JSON.stringify(type)} === 'keydown' && !options.ctrlKey && !options.metaKey && (options.key.length === 1 || options.key === 'Enter')) {
        const charCode = options.key === 'Enter' ? 13 : options.key.charCodeAt(0);
        allowed = element.dispatchEvent(new KeyboardEvent('keypress', {...options, charCode, keyCode: charCode}));
      }
      if (allowed && ${!canceled.has(definition.code) || type === "keydown"}) applyKeyboardDefault(element, options, ${JSON.stringify(type)}, __tsNs.replaceControlSelection, __tsNs.implicitSubmit, __tsNs.keyboardClick);
      globalThis.__RESULT = allowed ? 'OK' : 'CANCELED';
    })()`;
    const result = await page._keyboardSessionEval(script, parentDocument, continuing);
    if (type === "keydown" && result === "CANCELED") canceled.add(definition.code);
    else canceled.delete(definition.code);
  };
  const down = (key) => dispatch("keydown", key);
  const up = (key) => dispatch("keyup", key);
  const press = async (chord, { delay = 0 } = {}) => {
    const parts = String(chord) === "+" ? ["+"] : String(chord).split("+");
    const key = parts.pop();
    const introduced = [];
    for (const modifier of parts) {
      const definition = keyDefinition(modifier, pressed);
      if (!pressed.has(definition.code)) {
        await down(modifier);
        introduced.push(modifier);
      }
    }
    try {
      await down(key);
      if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
      await up(key);
    } finally {
      for (const modifier of introduced.reverse()) await up(modifier);
    }
  };
  return {
    press,
    down,
    up,
    async type(text, options) {
      for (const character of String(text)) await press(character, options);
    },
    async insertText(text) {
      await page._ensureLive();
      await page._sessionEval(
        `(() => { ${keyboardDefaultsSource()} editKeyboardText(document.activeElement, ${JSON.stringify(String(text))}, "insertText", __tsNs.replaceControlSelection); })()`,
        { waitForBindings: false },
      );
    },
  };
}

export function makeKeyboard(page) {
  // A frame keeps the guest dispatch (native input is main-page only, #538); the main
  // page routes through the native trusted keyboard (#568).
  return page._parentPage ? makeFrameKeyboard(page) : makeNativeKeyboard(page);
}

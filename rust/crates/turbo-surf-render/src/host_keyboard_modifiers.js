// Private bootstrap lexical binding; never installed on a guest object.
// The one shared host keyboard state for a Page: every physical key held by trusted
// input, modifiers and non-modifiers alike. Modifier event flags are DERIVED from the
// held side codes (either Shift side keeps shiftKey true), and the legacy
// `keyboardModifiers` bitmask the mouse path reads is kept in sync. There is no second
// keyboard tracker; #542 granular keys extend this same object.
// eslint-disable-next-line no-unused-vars -- Called after source concatenation.
const createHostKeyboardModifiers = (device, fire, focused) => {
  // Captured before guest script can tamper with Object/array prototypes.
  const objectCreate = Object.create,
    objectKeys = Object.keys,
    defineProperty = Object.defineProperty;
  // Modifier name -> [bit, legacy keyCode, event flag].
  const keys = {
    __proto__: null,
    Alt: [1, 18, "altKey"],
    Control: [2, 17, "ctrlKey"],
    Meta: [4, 91, "metaKey"],
    Shift: [8, 16, "shiftKey"],
  };
  const names = ["Alt", "Control", "Meta", "Shift"];
  // Modifier side physical code -> [name, location]. Both sides share one bit.
  const sides = {
    __proto__: null,
    AltLeft: ["Alt", 1],
    AltRight: ["Alt", 2],
    ControlLeft: ["Control", 1],
    ControlRight: ["Control", 2],
    MetaLeft: ["Meta", 1],
    MetaRight: ["Meta", 2],
    ShiftLeft: ["Shift", 1],
    ShiftRight: ["Shift", 2],
  };
  let baseline = null;
  const held = () => device().keyboardModifiers ?? 0;
  // The held-code set, a null-prototype object used as a set so no guest Array/Object
  // prototype is ever consulted. Persists on the shared device object across calls.
  function heldSet() {
    let set = device().keyboardKeys;
    if (set === undefined || set === null) {
      set = objectCreate(null);
      device().keyboardKeys = set;
    }
    return set;
  }
  function isHeld(code) {
    return heldSet()[code] === true;
  }
  function mark(code, down) {
    const set = heldSet();
    if (down) {
      defineProperty(set, code, {
        __proto__: null,
        value: true,
        writable: true,
        enumerable: true,
        configurable: true,
      });
    } else delete set[code];
  }
  // Recompute the legacy modifier bitmask the mouse path reads from the held sides.
  function syncMask() {
    const set = heldSet();
    let mask = 0;
    const codes = objectKeys(set);
    for (let index = 0; index < codes.length; index++) {
      const spec = sides[codes[index]];
      if (spec) mask |= keys[spec[0]][0];
    }
    device().keyboardModifiers = mask;
  }
  function flags(values) {
    let mask = held();
    if (values !== undefined && values !== null) {
      mask = 0;
      for (let index = 0; index < values.length; index++) mask |= keys[values[index]][0];
    }
    const result = { __proto__: null };
    for (let index = 0; index < names.length; index++) {
      const spec = keys[names[index]];
      result[spec[2]] = (mask & spec[0]) !== 0;
    }
    return result;
  }
  // A modifier transition on an explicit physical side (default: the left side). Both
  // sides keep the derived flag true until the last side releases.
  function transition(command) {
    const name = command.key;
    const code = command.code && sides[command.code] ? command.code : name + "Left";
    const location = sides[code][1];
    const spec = keys[name];
    const repeat = command.kind === "down" && isHeld(code);
    mark(code, command.kind === "down");
    syncMask();
    fire(focused(), "KeyboardEvent", command.kind === "down" ? "keydown" : "keyup", {
      __proto__: null,
      ...flags(),
      key: name,
      code,
      keyCode: spec[1],
      location,
      repeat,
      bubbles: true,
      cancelable: true,
      composed: true,
    });
  }
  return {
    __proto__: null,
    flags,
    transition,
    isModifier(key) {
      return keys[key] !== undefined;
    },
    isModifierCode(code) {
      return sides[code] !== undefined;
    },
    isHeld,
    // Record a non-modifier physical key; returns whether it was already held (repeat).
    hold(code) {
      const repeat = isHeld(code);
      mark(code, true);
      return repeat;
    },
    release(code) {
      mark(code, false);
    },
    // Count of physical keys held, for redacted receipts (never the key identities).
    heldCount() {
      return objectKeys(heldSet()).length;
    },
    // The Rust verdict follows JS completion. Keep rollback until the next run.
    begin() {
      const current = device();
      const set = current.keyboardKeys ?? objectCreate(null);
      const snapshot = objectCreate(null);
      const codes = objectKeys(set);
      for (let index = 0; index < codes.length; index++) snapshot[codes[index]] = true;
      baseline = { device: current, mask: current.keyboardModifiers ?? 0, keys: snapshot };
    },
    cancel() {
      if (baseline !== null) {
        baseline.device.keyboardModifiers = baseline.mask;
        baseline.device.keyboardKeys = baseline.keys;
        baseline = null;
      }
    },
  };
};

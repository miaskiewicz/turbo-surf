// Private bootstrap lexical binding; never installed on a guest object.
const _createHostKeyboardModifiers = (device, fire, focused) => {
  const keys = {
    __proto__: null,
    Alt: [1, "AltLeft", 18, "altKey"],
    Control: [2, "ControlLeft", 17, "ctrlKey"],
    Meta: [4, "MetaLeft", 91, "metaKey"],
    Shift: [8, "ShiftLeft", 16, "shiftKey"],
  };
  const names = ["Alt", "Control", "Meta", "Shift"];
  let baseline = null;
  const held = () => device().keyboardModifiers ?? 0;
  function flags(values) {
    let mask = held();
    if (values != null) {
      mask = 0;
      for (let index = 0; index < values.length; index++) mask |= keys[values[index]][0];
    }
    const result = { __proto__: null };
    for (let index = 0; index < names.length; index++) {
      const spec = keys[names[index]];
      result[spec[3]] = (mask & spec[0]) !== 0;
    }
    return result;
  }
  function transition(command) {
    const spec = keys[command.key];
    const old = held();
    const down = command.kind === "down";
    device().keyboardModifiers = down ? old | spec[0] : old & ~spec[0];
    fire(focused(), "KeyboardEvent", down ? "keydown" : "keyup", {
      __proto__: null,
      ...flags(),
      key: command.key,
      code: spec[1],
      keyCode: spec[2],
      location: 1,
      repeat: down && (old & spec[0]) !== 0,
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
    // The Rust verdict follows JS completion. Keep rollback until the next run.
    begin() {
      const current = device();
      baseline = { device: current, mask: current.keyboardModifiers ?? 0 };
    },
    cancel() {
      if (baseline !== null) {
        baseline.device.keyboardModifiers = baseline.mask;
        baseline = null;
      }
    },
  };
};

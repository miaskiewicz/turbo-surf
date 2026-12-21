import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const currentPath = new URL(
  "../../rust/crates/turbo-surf-render/src/host_input.js",
  import.meta.url,
);
const current = readFileSync(currentPath, "utf8");
// Frozen pre-refactor source is an independent test oracle, not a runtime helper.
const baseline = String.raw`
  function isSelectAll(init) {
    return (init.ctrlKey || init.metaKey) && apply(lowerCase, init.key, []) === "a" && !init.altKey;
  }
  // The uncanceled keydown default: keypress for printable/Enter, then activation and the
  // canonical editing/navigation default. A Control/Meta command chord produces no
  // character, so (like Chrome) it fires no keypress — the select-all and other command
  // defaults below still run.
  function keydownDefault(kd, init, target) {
    const printable = kd.unshifted !== undefined;
    const enter = kd.edit === "enter";
    if ((printable || enter) && !init.ctrlKey && !init.metaKey) {
      const charPoint = enter ? 13 : apply(codePointAt, init.key, [0]);
      if (
        !fire(target, "KeyboardEvent", "keypress", {
          ...init,
          charCode: charPoint,
          keyCode: charPoint,
        })
      )
        return;
    }
    keyboardActivate(kd, init, target, "down");
    if (printable && isSelectAll(init)) {
      selectAllDefault(target);
      return;
    }
    if (init.ctrlKey || init.metaKey || init.altKey) return;
    if (enter) enterDefault(target);
    else if (kd.edit === "deleteBackward") deleteDefault(target, false);
    else if (kd.edit === "deleteForward") deleteDefault(target, true);
    else if (printable) insertDefault(target, "insertText", init.key);
    else if (kd.edit === "tab") tabDefault(init.shiftKey === true);
    else if (kd.edit === "escape") closeRequest(document);
    else if (caretEdits[kd.edit]) caretDefault(target, kd.edit, init.shiftKey);
  }
  // Down-anchored hold: frozen baseline fixture end.
`;
function extract(source, begin, end) {
  const start = source.indexOf(begin);
  const stop = source.indexOf(end, start);
  assert.ok(start >= 0 && stop > start, `missing exact source: ${begin}`);
  return source.slice(start, stop);
}
const entry = (source) => extract(source, "  function keydownDefault(", "  // Down-anchored hold:");
assert.ok(
  entry(current).includes("keyboardEditDefault"),
  "parent must apply the reviewed fragment",
);
const selectAll = (source) =>
  extract(source, "  function isSelectAll(", "  // The uncanceled keydown default:");

function run(source, kdValue, initValue, options = {}) {
  const events = [];
  const reads = [];
  const proxy = (value, name) =>
    new Proxy(
      { ...value },
      {
        get(target, key, receiver) {
          reads.push([name, String(key)]);
          return Reflect.get(target, key, receiver);
        },
      },
    );
  const kd = proxy(kdValue, "kd");
  const init = proxy(
    { key: "x", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...initValue },
    "init",
  );
  const target = {};
  const document = {};
  const context = vm.createContext({
    apply: Reflect.apply,
    lowerCase: String.prototype.toLowerCase,
    codePointAt: String.prototype.codePointAt,
    caretEdits: Object.assign(Object.create(null), {
      caretLeft: true,
      caretRight: true,
      caretUp: true,
      caretDown: true,
      home: true,
      end: true,
    }),
    document,
    fire(actual, constructor, type, keypress) {
      assert.equal(actual, target);
      assert.equal(constructor, "KeyboardEvent");
      assert.equal(type, "keypress");
      events.push(["keypress", keypress.charCode, keypress.keyCode]);
      options.onFire?.(kd, init);
      return options.accepted ?? true;
    },
    keyboardActivate(actualKd, actualInit, actual, phase) {
      assert.equal(actualKd, kd);
      assert.equal(actualInit, init);
      assert.equal(actual, target);
      events.push(["activate", phase]);
      options.onActivate?.(kd, init);
    },
    selectAllDefault(actual) {
      assert.equal(actual, target);
      events.push(["selectAll"]);
    },
    enterDefault(actual) {
      assert.equal(actual, target);
      events.push(["enter"]);
    },
    deleteDefault(actual, forward) {
      assert.equal(actual, target);
      events.push(["delete", forward]);
    },
    insertDefault(actual, type, text) {
      assert.equal(actual, target);
      events.push(["insert", type, text]);
    },
    tabDefault(backward) {
      events.push(["tab", backward]);
    },
    closeRequest(actual) {
      assert.equal(actual, document);
      events.push(["escape"]);
    },
    caretDefault(actual, kind, extend) {
      assert.equal(actual, target);
      events.push(["caret", kind, extend]);
    },
  });
  vm.runInContext(`${selectAll(source)}\n${entry(source)}\nkeydownDefault`, context, {
    filename:
      source === current ? `${currentPath.href}#keyboard-default` : "keyboard-default-baseline.js",
  })(kd, init, target);
  return { events, reads };
}
function equivalent(kd, init, expected, options) {
  const actual = run(current, kd, init, options);
  assert.deepEqual(actual.events, expected);
  assert.deepEqual(
    actual,
    run(baseline, kd, init, options),
    "default effects and getter order changed",
  );
}

test("ordinary keys keep keypress, activation and each canonical default in order", () => {
  equivalent({ unshifted: "x" }, { key: "🌋" }, [
    ["keypress", 127755, 127755],
    ["activate", "down"],
    ["insert", "insertText", "🌋"],
  ]);
  equivalent({ edit: "enter" }, { key: "Enter" }, [
    ["keypress", 13, 13],
    ["activate", "down"],
    ["enter"],
  ]);
  for (const [edit, expected] of [
    ["deleteBackward", ["delete", false]],
    ["deleteForward", ["delete", true]],
    ["tab", ["tab", false]],
    ["escape", ["escape"]],
  ])
    equivalent({ edit }, { key: edit }, [["activate", "down"], expected]);
  for (const edit of ["caretLeft", "caretRight", "caretUp", "caretDown", "home", "end"])
    equivalent({ edit }, { key: edit, shiftKey: true }, [
      ["activate", "down"],
      ["caret", edit, true],
    ]);
  equivalent({ edit: "unknown" }, {}, [["activate", "down"]]);
  equivalent({ edit: "tab" }, { shiftKey: true }, [
    ["activate", "down"],
    ["tab", true],
  ]);
  equivalent({ edit: "tab" }, { shiftKey: "truthy" }, [
    ["activate", "down"],
    ["tab", false],
  ]);
});

test("cancellation and command chords retain admission before editing", () => {
  equivalent({ unshifted: "x" }, {}, [["keypress", 120, 120]], { accepted: false });
  equivalent({ edit: "enter" }, { key: "Enter" }, [["keypress", 13, 13]], { accepted: false });
  for (const flags of [{ ctrlKey: true }, { metaKey: true }]) {
    equivalent({ unshifted: "a" }, { key: "A", ...flags }, [["activate", "down"], ["selectAll"]]);
    equivalent({ unshifted: "x" }, { key: "x", ...flags }, [["activate", "down"]]);
    equivalent({ edit: "enter" }, { key: "Enter", ...flags }, [["activate", "down"]]);
  }
  equivalent({ unshifted: "a" }, { key: "a", ctrlKey: true, altKey: true }, [["activate", "down"]]);
  equivalent({ unshifted: "x" }, { altKey: true }, [
    ["keypress", 120, 120],
    ["activate", "down"],
  ]);
  equivalent({ edit: "tab" }, { altKey: true }, [["activate", "down"]]);
});

test("callbacks still affect late state reads without recomputing early flags", () => {
  equivalent(
    { unshifted: "x" },
    {},
    [
      ["keypress", 120, 120],
      ["activate", "down"],
    ],
    {
      onFire(_kd, init) {
        init.ctrlKey = true;
      },
    },
  );
  equivalent(
    { unshifted: "x" },
    {},
    [
      ["keypress", 120, 120],
      ["activate", "down"],
      ["insert", "insertText", "x"],
    ],
    {
      onFire(kd) {
        kd.unshifted = undefined;
      },
    },
  );
  equivalent(
    { edit: "enter" },
    { key: "Enter" },
    [["keypress", 13, 13], ["activate", "down"], ["enter"]],
    {
      onActivate(kd) {
        kd.edit = "deleteBackward";
      },
    },
  );
  equivalent(
    { edit: "deleteBackward" },
    {},
    [
      ["activate", "down"],
      ["delete", true],
    ],
    {
      onActivate(kd) {
        kd.edit = "deleteForward";
      },
    },
  );
  equivalent(
    { edit: "tab" },
    {},
    [
      ["activate", "down"],
      ["tab", true],
    ],
    {
      onActivate(_kd, init) {
        init.shiftKey = true;
      },
    },
  );
  equivalent(
    { edit: "caretLeft" },
    {},
    [
      ["activate", "down"],
      ["caret", "end", false],
    ],
    {
      onActivate(kd) {
        kd.edit = "end";
      },
    },
  );
});

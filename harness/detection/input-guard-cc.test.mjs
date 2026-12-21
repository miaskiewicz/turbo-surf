import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const hostPath = new URL("../../rust/crates/turbo-surf-render/src/host_input.js", import.meta.url);
const evidence = new URL("../../.evidence/surf-input-cc-20261221/", import.meta.url);
const host = readFileSync(hostPath, "utf8");
const diagnostic = process.env.TURBO_SURF_INPUT_GUARD_FRAGMENT === "1";
const start = host.indexOf("  function beginInputGuard(request) {");
assert.ok(diagnostic || start >= 0, "parent must apply the guard fragment before acceptance");
const source = diagnostic
  ? readFileSync(new URL("input-guard.fragment.js", evidence), "utf8")
  : host.slice(start, host.indexOf("  let activeRun = 0;", start));
// Fixed pre-refactor reference, independent of local evidence files.
const before = String.raw`  function inputGuard(request) {
    if (request === "clear") {
      guardedInput = null;
      return;
    }
    if (request && typeof request.begin === "string") {
      guardedInput = null;
      const target = request.selector
        ? query(request.selector)
        : apply(activeElement, document, []);
      const getters = editingControl(target);
      if (
        !getters ||
        apply(getters.disabled, target, []) ||
        apply(getters.readOnly, target, []) ||
        apply(activeElement, document, []) !== target ||
        !apply(connected, target, [])
      )
        throw new Error(
          "Typing requires the intended connected editable control to remain focused",
        );
      const value = apply(getters.value.get, target, []);
      const start = apply(getters.selectionStart, target, []) ?? value.length;
      const end = apply(getters.selectionEnd, target, []) ?? value.length;
      guardedInput = {
        target,
        getters,
        expected: apply(slice, value, [0, start]) + request.begin + apply(slice, value, [end]),
      };
      return;
    }
    if (request !== "verify") throw new TypeError("Unsupported input guard request");
    if (!guardedInput) throw new Error("No retained input control to verify");
    const retained = guardedInput;
    guardedInput = null;
    const { target, getters, expected } = retained;
    const state = {
      expected,
      value: apply(getters.value.get, target, []),
      connected: apply(connected, target, []),
      focused: apply(activeElement, document, []) === target,
    };
    if (!state.connected || !state.focused || state.value !== expected) {
      throw new Error(
        "Trusted typing did not produce the expected focused query; Enter was not sent: " +
          JSON.stringify(state),
      );
    }
    guardedInput = retained;
  }
`;
const sourceUrl = `${hostPath.href}#input-guard-helper.js`;
const profiler = new inspector.Session();
profiler.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) =>
    profiler.post(method, params, (error, result) => (error ? reject(error) : resolve(result))),
  );
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { detailed: true, callCount: true });
after(async () => {
  const coverage = await post("Profiler.takePreciseCoverage");
  const scripts = coverage.result.filter((row) => row.url === sourceUrl);
  assert.ok(scripts.length > 0);
  if (process.env.TURBO_SURF_INPUT_GUARD_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_INPUT_GUARD_COVERAGE,
      JSON.stringify({
        source,
        sourceUrl,
        sourceSha256: createHash("sha256").update(source).digest("hex"),
        diagnostic,
        scripts,
        scope: "Exact input guard helper unit controls; no native DOM acceptance claim",
      }),
    );
  }
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
});

function fixture(body, filename) {
  const log = [];
  const target = {
    value: "abcd",
    selectionStart: 1,
    selectionEnd: 3,
    disabled: false,
    readOnly: false,
    connected: true,
    editable: true,
  };
  const document = { focused: target };
  const fail = new Set();
  function read(key) {
    log.push(key);
    if (fail.has(key)) throw new Error(`getter ${key}`);
    return this[key];
  }
  const getters = Object.fromEntries(
    ["disabled", "readOnly", "selectionStart", "selectionEnd"].map((key) => [
      key,
      function () {
        return read.call(this, key);
      },
    ]),
  );
  getters.value = {
    get: function () {
      return read.call(this, "value");
    },
  };
  const context = vm.createContext({
    document,
    apply: Reflect.apply,
    slice: String.prototype.slice,
    query(selector) {
      log.push(`query:${selector}`);
      if (fail.has("query")) throw new Error("getter query");
      return selector === "#field" ? target : null;
    },
    editingControl(value) {
      log.push("editingControl");
      return value?.editable ? getters : null;
    },
    activeElement() {
      log.push("activeElement");
      if (fail.has("activeElement")) throw new Error("getter activeElement");
      return this.focused;
    },
    connected() {
      return read.call(this, "connected");
    },
  });
  const api = vm.runInContext(
    `let guardedInput = null;\n${body}\n({ inputGuard, retained: () => guardedInput })`,
    context,
    { filename },
  );
  return { ...api, target, document, log, fail };
}
function both(scenario) {
  const expected = scenario(fixture(before, `${sourceUrl}.before`));
  const actual = scenario(fixture(source, sourceUrl));
  assert.deepEqual(actual, expected, "refactor must preserve original values and getter order");
}
function errorOf(action) {
  try {
    action();
    assert.fail("operation must throw");
  } catch (error) {
    assert.notEqual(error.code, "ERR_ASSERTION");
    return { name: error.name, message: error.message };
  }
}
function retained(f) {
  const state = f.retained();
  return state === null
    ? null
    : { expected: state.expected, sameTarget: state.target === f.target };
}
function seed(f) {
  f.inputGuard({ begin: "X", selector: "#field" });
  f.log.length = 0;
}

test("begin keeps selected UTF-16 caret range and null selection fallback", () => {
  for (const [value, start, end, text, expected] of [
    ["abcd", 1, 3, "X", "aXd"],
    ["abcd", 0, 0, "", "abcd"],
    ["a🌋b", 1, 3, "é", "aéb"],
    ["a🌋b", 2, 3, "X", "a\ud83cXb"],
    ["abcd", null, undefined, "\n", "abcd\n"],
  ]) {
    both((f) => {
      Object.assign(f.target, { value, selectionStart: start, selectionEnd: end });
      f.inputGuard({ begin: text, selector: "#field" });
      assert.equal(f.retained().expected, expected);
      return { state: retained(f), log: f.log };
    });
  }
  both((f) => {
    f.inputGuard({ begin: "X" });
    assert.deepEqual(f.log, [
      "activeElement",
      "editingControl",
      "disabled",
      "readOnly",
      "activeElement",
      "connected",
      "value",
      "selectionStart",
      "selectionEnd",
    ]);
    return retained(f);
  });
});

test("begin discards old guard before lookup and short-circuits eligibility checks", () => {
  for (const key of ["editable", "disabled", "readOnly", "focused", "connected", "missing"]) {
    both((f) => {
      seed(f);
      const request = { begin: "new", selector: "#field" };
      if (key === "focused") f.document.focused = null;
      else if (key === "missing") request.selector = "#missing";
      else f.target[key] = key === "disabled" || key === "readOnly";
      const error = errorOf(() => f.inputGuard(request));
      assert.match(error.message, /connected editable control/);
      assert.equal(f.retained(), null);
      return { error, log: f.log };
    });
  }
  for (const key of [
    "query",
    "disabled",
    "readOnly",
    "activeElement",
    "connected",
    "value",
    "selectionStart",
    "selectionEnd",
  ]) {
    both((f) => {
      seed(f);
      f.fail.add(key);
      const error = errorOf(() => f.inputGuard({ begin: "new", selector: "#field" }));
      assert.equal(error.message, `getter ${key}`);
      assert.equal(f.retained(), null);
      return { error, log: f.log };
    });
  }
});

test("clear, unsupported requests and verify admission keep their old reset rules", () => {
  both((f) => {
    assert.match(errorOf(() => f.inputGuard("verify")).message, /No retained/);
    seed(f);
    for (const request of [undefined, null, false, 0, 1, "other", {}, { begin: 2 }]) {
      assert.equal(errorOf(() => f.inputGuard(request)).name, "TypeError");
      assert.equal(f.retained().expected, "aXd");
    }
    f.inputGuard("clear");
    assert.equal(f.retained(), null);
    f.inputGuard("clear");
    assert.match(errorOf(() => f.inputGuard("verify")).message, /No retained/);
    return { state: retained(f), log: f.log };
  });
});

test("verify restores success identity and reads complete state before each failure", () => {
  both((f) => {
    seed(f);
    const saved = f.retained();
    f.target.value = "aXd";
    f.inputGuard("verify");
    assert.equal(f.retained(), saved);
    f.inputGuard("verify");
    return { state: retained(f), log: f.log };
  });
  for (const key of ["connected", "focused", "value"]) {
    both((f) => {
      seed(f);
      f.target.value = "aXd";
      if (key === "focused") f.document.focused = null;
      else f.target[key] = key === "value" ? "wrong" : false;
      const error = errorOf(() => f.inputGuard("verify"));
      assert.match(error.message, /Enter was not sent/);
      assert.deepEqual(f.log, ["value", "connected", "activeElement"]);
      assert.equal(f.retained(), null);
      return { error, log: f.log };
    });
  }
  for (const key of ["value", "connected", "activeElement"]) {
    both((f) => {
      seed(f);
      f.fail.add(key);
      const error = errorOf(() => f.inputGuard("verify"));
      assert.equal(error.message, `getter ${key}`);
      assert.equal(f.retained(), null);
      return { error, log: f.log };
    });
  }
});

test("request getters preserve exact begin, selector and reset ordering", () => {
  both((f) => {
    const request = {
      get begin() {
        f.log.push("request.begin");
        return "X";
      },
      get selector() {
        f.log.push("request.selector");
        return "#field";
      },
    };
    f.inputGuard(request);
    assert.equal(f.log.filter((item) => item === "request.begin").length, 2);
    assert.equal(f.log.filter((item) => item === "request.selector").length, 2);
    return { state: retained(f), log: f.log };
  });
  for (const which of ["firstBegin", "secondBegin", "selector"]) {
    both((f) => {
      seed(f);
      let count = 0;
      const request = {
        get begin() {
          count++;
          if (which === "firstBegin" || (which === "secondBegin" && count === 2))
            throw new Error("request begin");
          return "X";
        },
        get selector() {
          if (which === "selector") throw new Error("request selector");
          return "#field";
        },
      };
      const error = errorOf(() => f.inputGuard(request));
      assert.equal(f.retained() !== null, which === "firstBegin");
      return { error, state: retained(f), log: f.log };
    });
  }
});

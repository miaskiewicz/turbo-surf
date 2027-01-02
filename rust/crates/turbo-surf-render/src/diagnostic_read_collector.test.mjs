import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const sourceUrl = new URL("./diagnostic_read_collector.js", import.meta.url);
const source = readFileSync(sourceUrl, "utf8");

function setup(overrides = {}) {
  const calls = [];
  const ops = {
    op_diagnostic_begin() {
      calls.push(["begin"]);
    },
    op_diagnostic_read(...args) {
      calls.push(["read", ...args]);
    },
    op_diagnostic_fault(code) {
      calls.push(["fault", code]);
      throw new Error("host sticky fault");
    },
    ...overrides,
  };
  const context = vm.createContext({ ops });
  const factory = new vm.Script(source, {
    filename: sourceUrl.pathname,
  }).runInContext(context);
  const collector = factory(ops);
  return { calls, ops, context, collector };
}

test("the exact private helper calls host ops without a guest log", () => {
  const { collector, calls, context } = setup();
  collector.begin();
  collector.record("navigator", "userAgent", "get", true);
  collector.record("window", Symbol("private"), "get", false);
  collector.record("document", "", "set", false);
  assert.deepEqual(calls, [
    ["begin"],
    ["read", "navigator", "userAgent", "get", true],
    ["read", "window", "Symbol(private)", "get", false],
    ["read", "document", "", "set", false],
  ]);
  assert.equal(Object.isFrozen(collector), true);
  assert.deepEqual(Array.from(vm.runInContext("Object.keys(globalThis).sort()", context)), ["ops"]);
  assert.equal(vm.runInContext("globalThis.__tsProbeLog", context), undefined);
});

test("UTF-16 key units reach the native boundary unchanged", () => {
  const { collector, calls } = setup();
  const prop = `\ud800A\udc00${"😀".repeat(256)}`;
  collector.record("window", prop, "call", true);
  assert.equal(calls[0][2], prop);
  assert.equal(calls[0][2].charCodeAt(0), 0xd800);
  assert.equal(calls[0][2].charCodeAt(2), 0xdc00);
});

test("guest changes cannot replace captured ops or builtins", () => {
  const { collector, calls, ops, context } = setup();
  ops.op_diagnostic_begin = () => {
    throw new Error("guest replacement");
  };
  ops.op_diagnostic_read = () => {
    throw new Error("guest replacement");
  };
  ops.op_diagnostic_fault = () => {
    throw new Error("guest replacement");
  };
  vm.runInContext(
    `
    globalThis.String = () => { throw new Error("guest String"); };
    Reflect.apply = () => { throw new Error("guest apply"); };
    JSON.stringify = () => "[]";
    Array.prototype.push = () => { throw new Error("guest push"); };
    Object.prototype.toJSON = () => [];
  `,
    context,
  );
  collector.begin();
  collector.record("navigator", 123, "get", true);
  assert.deepEqual(calls, [["begin"], ["read", "navigator", "123", "get", true]]);
});

test("key conversion failures set a host fault even if the page catches", () => {
  const { collector, calls } = setup();
  const prop = {
    toString() {
      throw new Error("guest conversion");
    },
  };
  assert.throws(() => collector.record("window", prop, "get", true), /host sticky fault/);
  assert.deepEqual(calls, [["fault", "recording"]]);
});

test("native quota failures stay faults rather than a guest JSON success", () => {
  let failed = false;
  const { collector, calls } = setup({
    op_diagnostic_read() {
      failed = true;
      throw new Error("4096 read cap");
    },
  });
  assert.throws(() => collector.record("navigator", "x", "get", true), /host sticky fault/);
  assert.equal(failed, true);
  assert.deepEqual(calls, [["fault", "recording"]]);
});

test("startup errors propagate before any authored page executes", () => {
  const { collector, calls } = setup({
    op_diagnostic_begin() {
      throw new Error("native source unavailable");
    },
  });
  assert.throws(() => collector.begin(), /native source unavailable/);
  assert.deepEqual(calls, []);
});

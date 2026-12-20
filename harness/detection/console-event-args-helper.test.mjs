import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const path = fileURLToPath(
  new URL("../../rust/crates/turbo-surf-render/src/console_event_args.js", import.meta.url),
);
const source = readFileSync(path, "utf8");
function helper() {
  const context = vm.createContext({});
  vm.runInContext("const __G={};", context);
  vm.runInContext(source, context, { filename: path });
  return (script) => JSON.parse(JSON.stringify(vm.runInContext(script, context)));
}
test("console primitive snapshots keep type, exact text and explicit string truncation", () => {
  const read = helper();
  const rows = read(
    "__G.consoleEventArgs(['hello',42,true,null,undefined,3n,Symbol('x'),NaN,Infinity])",
  );
  assert.deepEqual(
    rows.map((row) => row.type),
    ["string", "number", "boolean", "null", "undefined", "bigint", "symbol", "number", "number"],
  );
  assert.deepEqual(
    rows.map((row) => row.text),
    ["hello", "42", "true", "null", "undefined", "3", "Symbol(x)", "NaN", "Infinity"],
  );
  assert.ok(rows.every((row) => row.truncated === false));
  const long = read("__G.consoleEventArgs(['x'.repeat(1025)])")[0];
  assert.equal(long.text.length, 1024);
  assert.equal(long.truncated, true);
});
test("object and function arguments stay opaque without property or coercion callbacks", () => {
  const read = helper();
  const rows = read(
    "__G.consoleEventArgs([new Proxy({}, {ownKeys(){throw Error('guest')},get(){throw Error('guest')}}),()=>{}, {get secret(){throw Error('getter')},toJSON(){throw Error('json')}}])",
  );
  assert.deepEqual(rows, [
    { type: "object", preview: "[object]" },
    { type: "function", preview: "[function]" },
    { type: "object", preview: "[object]" },
  ]);
});
test("argument count and captured intrinsics stay bounded under guest replacement", () => {
  const read = helper();
  assert.deepEqual(read("__G.consoleEventArgs([])"), []);
  assert.equal(read("__G.consoleEventArgs(Array(33).fill('a'))").length, 32);
  const rows = read(
    "String=()=>{throw Error('guest')};String.prototype={};Object.create=()=>{throw Error('guest')};Object.setPrototypeOf=()=>{throw Error('guest')};Reflect.apply=()=>{throw Error('guest')};__G.consoleEventArgs(['safe'])",
  );
  assert.deepEqual(rows, [{ type: "string", text: "safe", truncated: false }]);
});

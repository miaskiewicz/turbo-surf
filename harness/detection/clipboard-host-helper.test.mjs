import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const runtimePath = new URL("../../rust/crates/turbo-surf-render/src/runtime.rs", import.meta.url);
const runtime = readFileSync(runtimePath, "utf8");
const begin = runtime.indexOf("  clipboard: (() => {");
const end = runtime.indexOf("\n  // Descriptor conversion", begin);
assert.ok(begin >= 0 && end > begin);
const fragment = runtime.slice(begin, end);
const source = fragment.slice("  clipboard: ".length).trim().replace(/,$/, "");
const sourceUrl = `${runtimePath.href}#clipboard-host-helper.js`;
const profiler = new inspector.Session();
profiler.connect();
const post = (method, params = {}) =>
  new Promise((resolve, reject) =>
    profiler.post(method, params, (error, result) => (error ? reject(error) : resolve(result))),
  );
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });

after(async () => {
  const coverage = await post("Profiler.takePreciseCoverage");
  const scripts = coverage.result.filter((script) => script.url === sourceUrl);
  assert.ok(scripts.length > 0, "exact runtime clipboard source must be measured");
  if (process.env.TURBO_SURF_CLIPBOARD_HELPER_COVERAGE) {
    writeFileSync(
      process.env.TURBO_SURF_CLIPBOARD_HELPER_COVERAGE,
      JSON.stringify(
        {
          sourceUrl,
          source,
          sourceSha256: createHash("sha256").update(source).digest("hex"),
          fragmentSha256: createHash("sha256").update(fragment).digest("hex"),
          scripts,
          scope:
            "Exact extracted runtime clipboard IIFE unit controls; not native DOM or whole runtime coverage",
        },
        null,
        2,
      ),
    );
  }
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
});

function fixture() {
  const document = {};
  const denied = new Set();
  const calls = [];
  const context = vm.createContext({
    __document: document,
    __G: {},
    DOMException,
    ops: {
      op_permissions_policy(actual, name, origin, mode) {
        assert.equal(actual, document);
        assert.equal(origin, "");
        assert.equal(mode, 2);
        calls.push(name);
        return !denied.has(name);
      },
    },
  });
  const page = vm.runInContext(source, context, { filename: sourceUrl });
  return {
    page,
    host: context.__G.clipboardAccess,
    denied,
    calls,
    run(code) {
      return vm.runInContext(code, context);
    },
  };
}

test("same native closure holds empty, null, Unicode and exact maximum text", async () => {
  const f = fixture();
  assert.equal(f.host("get").text, "");
  for (const text of ["", "one\ntwo", "é🌋", "a".repeat(65536)]) {
    assert.equal(f.host("set", text).text, text);
    assert.equal(await f.page.readText(), text);
    await f.page.writeText(text);
    assert.equal(f.host("get").text, text);
  }
  await f.page.writeText(null);
  assert.equal(f.host("get").text, "");
  await f.page.writeText(undefined);
  assert.equal(f.host("get").text, "");
  await f.page.writeText(17);
  assert.equal(f.host("get").text, "17");
  f.host("set", "before");
  assert.throws(() => f.host("set", "x".repeat(65537)), /65536/);
  assert.equal(f.host("get").text, "before");
  await f.page.writeText("x".repeat(65537));
  assert.equal((await f.page.readText()).length, 65537, "existing page writes remain intact");
  assert.throws(() => f.host("get"), /65536/);
  assert.equal(f.host("set", "recovered").text, "recovered");
});

test("permission denial is checked before mutation on both host and page APIs", async () => {
  const f = fixture();
  f.host("set", "unchanged");
  f.denied.add("clipboard-write");
  assert.throws(() => f.host("set", "no"), /Permissions Policy/);
  await assert.rejects(f.page.writeText("no"), { name: "NotAllowedError" });
  assert.equal(f.host("get").text, "unchanged");
  f.denied.delete("clipboard-write");
  f.denied.add("clipboard-read");
  assert.throws(() => f.host("get"), /Permissions Policy/);
  await assert.rejects(f.page.readText(), { name: "NotAllowedError" });
  f.denied.clear();
  assert.equal(f.host("get").text, "unchanged");
  assert.ok(f.calls.includes("clipboard-read") && f.calls.includes("clipboard-write"));
});

test("host rejects invalid actions, coercion and every lone-surrogate form", async () => {
  const f = fixture();
  for (const action of [undefined, null, "read", 1])
    assert.throws(() => f.host(action), /Invalid clipboard action/);
  for (const value of [
    null,
    undefined,
    1,
    false,
    {
      toString() {
        assert.fail("host must not coerce");
      },
    },
  ])
    assert.throws(() => f.host("set", value), /must be a string/);
  for (const value of ["\ud800", "\ud800x", "\udc00", "x\udfff"]) {
    f.host("set", "before");
    assert.throws(() => f.host("set", value), /unpaired/);
    assert.equal(f.host("get").text, "before");
    await f.page.writeText(value);
    assert.throws(() => f.host("get"), /unpaired/);
  }
  assert.equal(f.host("set", "\ud800\udc00\udbff\udfff").text, "\ud800\udc00\udbff\udfff");
});

test("captured functions ignore later guest String, prototype and API replacements", () => {
  const f = fixture();
  f.run(
    "String.prototype.charCodeAt=()=>{throw Error('guest unit')};Reflect.apply=()=>{throw Error('guest apply')};Object.create=()=>{throw Error('guest create')};Object.prototype.toJSON=()=>{throw Error('guest serialization')};String=()=>{throw Error('guest string')};TypeError=RangeError=()=>{throw Error('guest error')}",
  );
  f.page.readText = () => Promise.resolve("forged");
  f.page.writeText = () => Promise.resolve();
  const result = f.host("set", "real 🌋\ntext");
  assert.equal(Object.getPrototypeOf(result), null);
  assert.equal(f.host("get").text, "real 🌋\ntext");
  assert.throws(() => f.host("set", 1), /must be a string/);
  assert.throws(() => f.host("set", "x".repeat(65537)), /65536/);
});

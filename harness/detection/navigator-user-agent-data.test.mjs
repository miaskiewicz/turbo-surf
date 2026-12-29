import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const sourceURL = new URL(
  "../../rust/crates/turbo-surf-render/src/navigator_user_agent_data.js",
  import.meta.url,
);
const source = fs.readFileSync(sourceURL, "utf8");
const brands = [{ brand: "Chromium", version: "158" }];
const fullBrands = [{ brand: "Chromium", version: "158.0.1.2" }];
const plain = (value) => JSON.parse(JSON.stringify(value));
function backing(fields = {}) {
  const context = vm.createContext({
    __pick: (key, fallback) => (fields[key] === undefined ? fallback : fields[key]),
    __brands: brands,
    __fullBrands: fullBrands,
    __uaPlatform: "macOS",
    __fullVersion: "158.0.1.2",
  });
  vm.runInContext(source, context, { filename: fileURLToPath(sourceURL) });
  return vm.runInContext("data", context);
}

test("missing fields keep the native default backing and method", async () => {
  const data = backing();
  assert.equal(typeof data.getHighEntropyValues, "function");
  assert.deepEqual(plain(await data.getHighEntropyValues([])), {
    brands,
    mobile: false,
    platform: "macOS",
  });
  assert.deepEqual(
    plain(
      await data.getHighEntropyValues([
        "architecture",
        "bitness",
        "model",
        "wow64",
        "platformVersion",
        "uaFullVersion",
        "fullVersionList",
        "formFactors",
        "unknown",
      ]),
    ),
    {
      brands,
      mobile: false,
      platform: "macOS",
      architecture: "arm",
      bitness: "64",
      model: "",
      wow64: false,
      platformVersion: "15.0.0",
      uaFullVersion: "158.0.1.2",
      fullVersionList: fullBrands,
      formFactors: ["Desktop"],
    },
  );
});

test("top-level registry defaults are used by missing UAData fields", async () => {
  const data = backing({ architecture: "x86", platformVersion: "10.0.0" });
  const result = await data.getHighEntropyValues(["architecture", "platformVersion"]);
  assert.equal(result.architecture, "x86");
  assert.equal(result.platformVersion, "10.0.0");
});

test("literal low and high overrides preserve the real method", async () => {
  const requested = {
    brands: [{ brand: "Requested", version: "157" }],
    mobile: true,
    platform: "Linux",
    architecture: "x86",
    bitness: "32",
    model: "device",
    wow64: true,
    platformVersion: "9.0.0",
    uaFullVersion: "157.1.2.3",
    fullVersionList: [{ brand: "Requested", version: "157.1.2.3" }],
    formFactors: ["Mobile"],
  };
  const before = JSON.stringify(requested);
  const data = backing({ userAgentData: requested });
  assert.equal(typeof data.getHighEntropyValues, "function");
  assert.deepEqual(plain(await data.getHighEntropyValues(Object.keys(requested))), requested);
  assert.equal(JSON.stringify(requested), before);
  assert.equal(data.mobile, true);
  assert.equal(data.platform, "Linux");
  assert.deepEqual(plain(data.brands), requested.brands);
});

test("falsy typed values override rather than falling back", async () => {
  const data = backing({
    userAgentData: { mobile: false, wow64: false, model: "", formFactors: [] },
  });
  const result = await data.getHighEntropyValues(["wow64", "model", "formFactors"]);
  assert.equal(result.mobile, false);
  assert.equal(result.wow64, false);
  assert.equal(result.model, "");
  assert.deepEqual(plain(result.formFactors), []);
});

test("malformed legacy dictionaries fail and invalid hints reject", async () => {
  for (const userAgentData of [null, 1, "text", []]) {
    assert.throws(() => backing({ userAgentData }), /must be an object/);
  }
  const data = backing();
  await assert.rejects(data.getHighEntropyValues(undefined), /iterable/);
  await assert.rejects(data.getHighEntropyValues({}), /iterable/);
});

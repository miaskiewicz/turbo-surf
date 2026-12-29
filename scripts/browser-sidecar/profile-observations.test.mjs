import assert from "node:assert/strict";
import test from "node:test";
import vm from "node:vm";
import { observeUserAgentData } from "./profile-observations.mjs";

const LOW = ["brands", "mobile", "platform"];
const HIGH = [
  "architecture",
  "bitness",
  "model",
  "platformVersion",
  "uaFullVersion",
  "fullVersionList",
  "wow64",
];
const ALL = [...LOW.map((key) => "low." + key), ...HIGH.map((key) => "high." + key)];
const low = () => ({
  brands: [{ brand: "Chromium", version: "159" }],
  mobile: false,
  platform: "macOS",
});
const high = () => ({
  architecture: "arm",
  bitness: "64",
  model: "",
  platformVersion: "15.0.0",
  uaFullVersion: "159.0.8154.112",
  fullVersionList: [{ brand: "Chromium", version: "159.0.8154.112" }],
  wow64: false,
});
const root = (agent) => ({ navigator: { userAgentData: agent } });
const agent = (patch = {}) => ({ ...low(), getHighEntropyValues: async () => high(), ...patch });
function throwing(target, key) {
  Object.defineProperty(target, key, {
    get() {
      throw new Error("secret not output");
    },
  });
  return target;
}
function revoked(value = {}) {
  const item = Proxy.revocable(value, {});
  item.revoke();
  return item.proxy;
}

test("real values and false/empty survive; high hints and receiver are exact", async () => {
  const value = agent();
  let calls = 0;
  value.getHighEntropyValues = async function (hints) {
    calls++;
    assert.equal(this, value);
    assert.deepEqual(hints, HIGH);
    hints.push("untrusted-addition");
    return high();
  };
  const observed = await observeUserAgentData(root(value));
  assert.deepEqual(observed, {
    status: "observed",
    low: low(),
    high: high(),
    unavailable: [],
    invalid: [],
  });
  assert.equal(calls, 1);
  assert.equal(observed.high.model, "");
  assert.equal(observed.low.mobile, false);
  assert.equal(observed.high.wow64, false);
});

test("serialized function runs without module closure and uses global default", async () => {
  const observed = await vm.runInNewContext(
    `(${observeUserAgentData.toString()})()`,
    root(agent()),
  );
  assert.deepEqual(JSON.parse(JSON.stringify(observed)), {
    status: "observed",
    low: low(),
    high: high(),
    unavailable: [],
    invalid: [],
  });
});

test("absent navigator or UAData is unavailable with fixed names only", async () => {
  for (const value of [{}, { navigator: {} }, root(undefined)]) {
    assert.deepEqual(await observeUserAgentData(value), {
      status: "unavailable",
      low: {},
      high: {},
      unavailable: ALL,
      invalid: [],
    });
  }
});

test("invalid root/navigator/UAData shapes are explicit", async () => {
  for (const value of [
    null,
    1,
    [],
    { navigator: null },
    { navigator: [] },
    root(null),
    root("not UAData"),
    root([]),
  ]) {
    assert.deepEqual(await observeUserAgentData(value), {
      status: "invalid",
      low: {},
      high: {},
      unavailable: [],
      invalid: ALL,
    });
  }
});

test("container getters and revoked containers report error without exception details", async () => {
  for (const value of [
    throwing({}, "navigator"),
    { navigator: throwing({}, "userAgentData") },
    revoked(),
    { navigator: revoked() },
    root(revoked()),
  ]) {
    const observed = await observeUserAgentData(value);
    assert.deepEqual(observed, {
      status: "error",
      low: {},
      high: {},
      unavailable: ALL,
      invalid: [],
    });
    assert.ok(!JSON.stringify(observed).includes("secret"));
  }
});

test("missing low and high fields stay absent instead of synthesized", async () => {
  const observed = await observeUserAgentData(root({ getHighEntropyValues: () => ({}) }));
  assert.deepEqual(observed, {
    status: "unavailable",
    low: {},
    high: {},
    unavailable: ALL,
    invalid: [],
  });
  const partial = await observeUserAgentData(
    root({ platform: "", getHighEntropyValues: () => ({ wow64: false }) }),
  );
  assert.equal(partial.status, "observed");
  assert.deepEqual(partial.low, { platform: "" });
  assert.deepEqual(partial.high, { wow64: false });
  assert.deepEqual(
    partial.unavailable,
    ALL.filter((key) => !["low.platform", "high.wow64"].includes(key)),
  );
});

test("missing high method is unavailable; invalid method is invalid", async () => {
  const missing = await observeUserAgentData(root(low()));
  assert.equal(missing.status, "observed");
  assert.deepEqual(
    missing.unavailable,
    HIGH.map((key) => "high." + key),
  );
  for (const method of [null, false, 1, "function", {}]) {
    const observed = await observeUserAgentData(root(agent({ getHighEntropyValues: method })));
    assert.equal(observed.status, "invalid");
    assert.deepEqual(observed.low, low());
    assert.deepEqual(
      observed.invalid,
      HIGH.map((key) => "high." + key),
    );
  }
});

test("method getter, synchronous throw and asynchronous rejection are explicit errors", async () => {
  const values = [
    throwing(low(), "getHighEntropyValues"),
    agent({
      getHighEntropyValues() {
        throw new Error("secret sync");
      },
    }),
    agent({ getHighEntropyValues: () => Promise.reject(new Error("secret async")) }),
  ];
  for (const value of values) {
    const observed = await observeUserAgentData(root(value));
    assert.equal(observed.status, "error");
    assert.deepEqual(observed.low, low());
    assert.deepEqual(observed.high, {});
    assert.deepEqual(
      observed.unavailable,
      HIGH.map((key) => "high." + key),
    );
    assert.ok(!JSON.stringify(observed).includes("secret"));
  }
});

test("invalid high API returns cannot produce synthetic fields", async () => {
  for (const value of [undefined, null, false, 1, "high", [], () => high()]) {
    const observed = await observeUserAgentData(root(agent({ getHighEntropyValues: () => value })));
    assert.equal(observed.status, "invalid");
    assert.deepEqual(observed.high, {});
    assert.deepEqual(
      observed.invalid,
      HIGH.map((key) => "high." + key),
    );
  }
  const observed = await observeUserAgentData(
    root(agent({ getHighEntropyValues: () => revoked() })),
  );
  assert.equal(observed.status, "error");
  assert.deepEqual(
    observed.unavailable,
    HIGH.map((key) => "high." + key),
  );
});

test("individual getter errors preserve independent observed values", async () => {
  for (const key of LOW) {
    const observed = await observeUserAgentData(root(throwing(agent(), key)));
    assert.equal(observed.status, "error");
    assert.deepEqual(observed.unavailable, ["low." + key]);
    assert.ok(!(key in observed.low));
    assert.deepEqual(observed.high, high());
  }
  for (const key of HIGH) {
    const observed = await observeUserAgentData(
      root(agent({ getHighEntropyValues: () => throwing(high(), key) })),
    );
    assert.equal(observed.status, "error");
    assert.deepEqual(observed.unavailable, ["high." + key]);
    assert.ok(!(key in observed.high));
    assert.deepEqual(observed.low, low());
  }
});

test("strings have a UTF16 bound and retain empty/maximum values", async () => {
  for (const value of ["", "x".repeat(256), "😀".repeat(128)]) {
    const observed = await observeUserAgentData(
      root(agent({ platform: value, getHighEntropyValues: () => ({ ...high(), model: value }) })),
    );
    assert.equal(observed.status, "observed");
    assert.equal(observed.low.platform, value);
    assert.equal(observed.high.model, value);
  }
  for (const value of [null, 1, true, {}, "x".repeat(257), "😀".repeat(129)]) {
    const observed = await observeUserAgentData(
      root(agent({ platform: value, getHighEntropyValues: () => ({ ...high(), model: value }) })),
    );
    assert.equal(observed.status, "invalid");
    assert.deepEqual(observed.invalid, ["low.platform", "high.model"]);
    assert.ok(!("platform" in observed.low));
    assert.ok(!("model" in observed.high));
  }
});

test("boolean fields reject coercion", async () => {
  for (const value of [null, 0, 1, "false", {}]) {
    const observed = await observeUserAgentData(
      root(agent({ mobile: value, getHighEntropyValues: () => ({ ...high(), wow64: value }) })),
    );
    assert.deepEqual(observed.invalid, ["low.mobile", "high.wow64"]);
  }
  const observed = await observeUserAgentData(
    root(agent({ mobile: true, getHighEntropyValues: () => ({ ...high(), wow64: true }) })),
  );
  assert.equal(observed.low.mobile, true);
  assert.equal(observed.high.wow64, true);
});

test("brand lists are copied without unknown fields or live references", async () => {
  const lists = [
    [],
    [{ brand: "", version: "" }],
    Array.from({ length: 8 }, () => ({
      brand: "x".repeat(256),
      version: "😀".repeat(128),
      secret: "discard",
    })),
  ];
  for (const list of lists) {
    const observed = await observeUserAgentData(
      root(
        agent({ brands: list, getHighEntropyValues: () => ({ ...high(), fullVersionList: list }) }),
      ),
    );
    assert.equal(observed.status, "observed");
    assert.deepEqual(
      observed.low.brands,
      list.map(({ brand, version }) => ({ brand, version })),
    );
    assert.notEqual(observed.low.brands, list);
    assert.notEqual(observed.low.brands, observed.high.fullVersionList);
    assert.ok(!JSON.stringify(observed).includes("discard"));
  }
});

test("invalid brand container, length and records are rejected as whole lists", async () => {
  const invalid = [
    null,
    {},
    false,
    Array(9).fill({ brand: "x", version: "1" }),
    [null],
    [[]],
    [{}],
    [{ brand: 1, version: "1" }],
    [{ brand: "x", version: false }],
    [{ brand: "x".repeat(257), version: "1" }],
    [{ brand: "x", version: "x".repeat(257) }],
    Array(1),
  ];
  for (const length of [-1, 0.5, "1", 9])
    invalid.push(
      new Proxy([], {
        get(target, key) {
          return key === "length" ? length : target[key];
        },
      }),
    );
  for (const list of invalid) {
    const observed = await observeUserAgentData(
      root(
        agent({ brands: list, getHighEntropyValues: () => ({ ...high(), fullVersionList: list }) }),
      ),
    );
    assert.deepEqual(observed.invalid, ["low.brands", "high.fullVersionList"]);
    assert.ok(!("brands" in observed.low));
    assert.ok(!("fullVersionList" in observed.high));
  }
});

test("brand getter/array errors are errors, never truncated valid lists", async () => {
  const values = [
    [throwing({ version: "1" }, "brand")],
    [throwing({ brand: "x" }, "version")],
    revoked([]),
    new Proxy([], {
      get() {
        throw new Error("secret");
      },
    }),
    new Proxy([{}], {
      get(target, key) {
        if (key === "0") throw new Error("secret");
        return target[key];
      },
    }),
  ];
  for (const list of values) {
    const observed = await observeUserAgentData(root(agent({ brands: list })));
    assert.equal(observed.status, "error");
    assert.deepEqual(observed.unavailable, ["low.brands"]);
    assert.ok(!("brands" in observed.low));
  }
});

test("error outranks invalid and no exception text escapes", async () => {
  const observed = await observeUserAgentData(
    root(throwing(agent({ mobile: "invalid" }), "platform")),
  );
  assert.equal(observed.status, "error");
  assert.deepEqual(observed.invalid, ["low.mobile"]);
  assert.deepEqual(observed.unavailable, ["low.platform"]);
  assert.deepEqual(
    Object.keys(observed).sort(),
    ["status", "low", "high", "invalid", "unavailable"].sort(),
  );
});

test("unresolved high observation stays pending until owner settles it", async () => {
  let release,
    settled = false;
  const pending = observeUserAgentData(
    root(
      agent({
        getHighEntropyValues: () =>
          new Promise((resolve) => {
            release = resolve;
          }),
      }),
    ),
  );
  pending.then(() => {
    settled = true;
  });
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(settled, false);
  release(high());
  assert.equal((await pending).status, "observed");
});

test("worst JSON escaping stays below 64 KiB and ignores unknown properties", async () => {
  const escaped = "\u0000".repeat(256);
  const brands = Array.from({ length: 8 }, () => ({ brand: escaped, version: escaped }));
  const supplied = {
    architecture: escaped,
    bitness: escaped,
    model: escaped,
    platformVersion: escaped,
    uaFullVersion: escaped,
    fullVersionList: brands,
    wow64: false,
  };
  throwing(supplied, "secret");
  const selected = agent({ brands, platform: escaped, getHighEntropyValues: () => supplied });
  throwing(selected, "secret");
  const observed = await observeUserAgentData(root(selected));
  assert.equal(observed.status, "observed");
  assert.ok(Buffer.byteLength(JSON.stringify(observed)) < 65536);
  assert.ok(Buffer.byteLength(JSON.stringify(observed)) > 32768);
});

// Host routing tests run without loading the native addon.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("index.mjs", import.meta.url), "utf8");
const start = source.indexOf("function makeTouchscreen(page)");
const end = source.indexOf("function screenshotMaskIndices", start);
const make = (native) => runInNewContext(source.slice(start, end) + ";makeTouchscreen", { native });

test("touchscreen routes fractional coordinates through native actor and refreshes", async () => {
  const calls = [];
  const touchscreen = make({ liveTouchTap: async (...args) => calls.push(args) });
  const page = { _live: true, _session: 7, _afterNativeInput: async () => calls.push("refresh") };
  page._sessionEval = () => {
    throw new Error("guest dispatch forbidden");
  };
  await touchscreen(page).tap(10.25, 20.5);
  assert.deepEqual(calls, [[7, 10.25, 20.5], "refresh"]);
});

test("touchscreen rejects invalid points before native input", async () => {
  const touchscreen = make({ liveTouchTap: () => assert.fail("invalid input reached host") });
  const page = { _live: true, _session: 7 };
  for (const point of [
    [NaN, 0],
    [0, Infinity],
    [-1, 0],
    [0, -1],
    ["1", 0],
  ])
    await assert.rejects(touchscreen(page).tap(...point), /finite nonnegative/);
});

test("closed touch pages no-op and host rejection skips refresh", async () => {
  const touchscreen = make({
    liveTouchTap: async () => {
      throw new Error("host rejected");
    },
  });
  await touchscreen({ _live: false, _session: 7 }).tap(1, 2);
  await touchscreen({ _live: true, _session: null }).tap(1, 2);
  await assert.rejects(
    touchscreen({
      _live: true,
      _session: 7,
      _afterNativeInput: () => assert.fail("refresh after rejection"),
    }).tap(1, 2),
    /host rejected/,
  );
});

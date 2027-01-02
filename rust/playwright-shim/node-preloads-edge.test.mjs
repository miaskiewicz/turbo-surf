// Extra coverage for NODE_OPTIONS error branches and empty-input edge cases.
import assert from "node:assert/strict";
import test from "node:test";
import { nodePreloadArgs } from "./node-preloads.mjs";

test("nodePreloadArgs rejects trailing escape characters inside a quoted option", () => {
  assert.throws(
    () => nodePreloadArgs([], '--import="/tmp/broken\\'),
    /Malformed NODE_OPTIONS quote/,
  );
});

test("nodePreloadArgs rejects import/require without a following value", () => {
  assert.throws(() => nodePreloadArgs(["--import"], ""), /Missing --import preload/);
  assert.throws(() => nodePreloadArgs(["--require"], ""), /Missing --require preload/);
  assert.throws(
    () => nodePreloadArgs(["--import", "--not-a-file"], ""),
    /Missing --import preload/,
  );
});

test("nodePreloadArgs accepts an empty env string and argv list", () => {
  assert.deepEqual(nodePreloadArgs([], ""), []);
});

test("nodePreloadArgs uses process defaults when called without arguments", () => {
  const priorOptions = process.env.NODE_OPTIONS;
  process.env.NODE_OPTIONS = "";
  try {
    assert.ok(Array.isArray(nodePreloadArgs()));
  } finally {
    if (priorOptions === undefined) delete process.env.NODE_OPTIONS;
    else process.env.NODE_OPTIONS = priorOptions;
  }
});

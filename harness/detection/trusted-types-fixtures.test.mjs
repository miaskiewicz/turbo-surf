import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const source = (name) => readFileSync(new URL(`./${name}`, import.meta.url));
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");

test("native Trusted Types controls pin independent case, probe and collector sources", () => {
  // The sinks/code/lifecycle controls stay on the frozen Chrome 155/156 shell (#154); the
  // values control was re-grounded to Chrome 158 (trusted-types-chrome158.json, the engine
  // target) with createParserOptions, so it carries the 158 identity and file name.
  const chrome155 = ["Chrome/155.0.8059.80", "15.5.35.23"];
  const chrome158 = ["Chrome/158.0.8127.107", "15.8.62.84"];
  for (const [name, suffix, collector, count, [browser, v8]] of [
    ["trusted-types", "chrome158", "trusted-types-chrome", 15, chrome158],
    ["trusted-types-sinks", "chrome155", "trusted-types-chrome", 4, chrome155],
    ["trusted-types-code", "chrome155", "trusted-types-code-chrome", 11, chrome155],
    ["trusted-types-lifecycle", "chrome155", "trusted-types-lifecycle-chrome", 1, chrome155],
  ]) {
    const control = JSON.parse(source(`${name}-${suffix}.json`));
    const cases = JSON.parse(source(`${name}-cases.json`));
    assert.equal(control.casesSha256, digest(source(`${name}-cases.json`)), name);
    assert.equal(control.probeSha256, digest(source(`${name}-probe.js`)), name);
    assert.equal(control.collectorSha256, digest(source(`${collector}.mjs`)), name);
    assert.equal(control.browser, browser);
    assert.equal(control.v8, v8);
    assert.deepEqual(control.errors, []);
    assert.equal(cases.length, count);
    assert.equal(control.result.length, count);
    assert.deepEqual(
      control.result.map((row) => row.id),
      cases.map((row) => row.id),
    );
  }
});

test("code collector keeps actual CSP enforcement and repeated timer lifecycle evidence", () => {
  assert.match(
    source("trusted-types-code-chrome.mjs").toString(),
    /allowUnsafeEvalBlockedByCSP:\s*false/,
  );
  const control = JSON.parse(source("trusted-types-code-chrome155.json"));
  for (const { result } of control.result) {
    assert.equal(result.repeating, 3);
    assert.equal(result.cancelled, false);
  }
});

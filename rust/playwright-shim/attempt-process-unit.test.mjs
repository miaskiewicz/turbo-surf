// Pure-JS unit coverage of the attempt-process validators: runs without the native addon.
import assert from "node:assert/strict";
import test from "node:test";
import { executionOptions, validateTimeout } from "./attempt-process.mjs";

test("validateTimeout accepts non-negative finite numbers and rejects others", () => {
  assert.equal(validateTimeout(0), 0);
  assert.equal(validateTimeout(500), 500);
  assert.throws(() => validateTimeout(-1), /non-negative finite/);
  assert.throws(() => validateTimeout(Number.NaN), /non-negative finite/);
  assert.throws(() => validateTimeout(Number.POSITIVE_INFINITY), /non-negative finite/);
});

test("executionOptions merges defaults with TURBO_PW_EXECUTION and per-scope overrides", () => {
  const prior = process.env.TURBO_PW_EXECUTION;
  try {
    delete process.env.TURBO_PW_EXECUTION;
    const base = executionOptions([]);
    assert.equal(base.timeout, 30000);
    assert.equal(base.retries, 0);

    process.env.TURBO_PW_EXECUTION = JSON.stringify({ timeout: 10000, retries: 1 });
    const env = executionOptions([]);
    assert.equal(env.timeout, 10000);
    assert.equal(env.retries, 1);

    const override = executionOptions([{ execution: { timeout: 2500 } }]);
    assert.equal(override.timeout, 2500);
    assert.equal(override.retries, 1);

    assert.throws(() => executionOptions([{ execution: { timeout: -1 } }]), /non-negative finite/);
    assert.throws(() => executionOptions([{ execution: { retries: -1 } }]), /non-negative integer/);
    assert.throws(
      () => executionOptions([{ execution: { retries: 1.5 } }]),
      /non-negative integer/,
    );
  } finally {
    if (prior === undefined) delete process.env.TURBO_PW_EXECUTION;
    else process.env.TURBO_PW_EXECUTION = prior;
  }
});

// Pure-JS unit coverage of the deep-equality helper: runs without the native addon.
import assert from "node:assert/strict";
import test from "node:test";
import { equalValues } from "./equality.mjs";

test("equalValues handles scalars and identity-preserving NaN", () => {
  assert.ok(equalValues(1, 1));
  assert.ok(equalValues("a", "a"));
  assert.ok(equalValues(true, true));
  assert.ok(equalValues(null, null));
  assert.ok(equalValues(undefined, undefined));
  assert.ok(equalValues(Number.NaN, Number.NaN));
  assert.ok(!equalValues(1, 2));
  assert.ok(!equalValues(1, null));
  assert.ok(!equalValues(null, 1));
  assert.ok(!equalValues({}, 1));
  assert.ok(!equalValues(1, {}));
});

test("equalValues delegates to an asymmetric matcher on either side", () => {
  const matcher = { asymmetricMatch: (value) => value === 7 };
  assert.ok(equalValues(7, matcher));
  assert.ok(equalValues(matcher, 7));
  assert.ok(!equalValues(8, matcher));
});

test("equalValues distinguishes arrays, plain objects and regexps", () => {
  assert.ok(equalValues([1, 2, 3], [1, 2, 3]));
  assert.ok(!equalValues([1, 2], [1, 2, 3]));
  // Non-strict: undefined keys are ignored, so the shapes match.
  assert.ok(equalValues({ a: 1 }, { a: 1, b: undefined }));
  // Strict: undefined keys count, so the objects differ.
  assert.ok(!equalValues({ a: 1 }, { a: 1, b: undefined }, true));
  assert.ok(equalValues({ a: 1, b: undefined }, { a: 1, b: undefined }, true));
  assert.ok(equalValues(/ab/gi, /ab/gi));
  assert.ok(!equalValues(/ab/gi, /ab/g));
  assert.ok(!equalValues(/ab/gi, /abc/gi));
});

test("equalValues compares wrapped scalars, dates and errors by content", () => {
  assert.ok(equalValues(Object(3), Object(3)));
  assert.ok(equalValues(new Date(0), new Date(0)));
  assert.ok(!equalValues(new Date(0), new Date(1)));
  assert.ok(equalValues(new Error("boom"), new Error("boom")));
  assert.ok(!equalValues(new Error("a"), new Error("b")));
});

test("equalValues treats opaque brands as distinct and tag mismatches as not equal", () => {
  // Different instances of opaque-tagged objects never compare equal by content.
  assert.ok(!equalValues(new WeakMap(), new WeakMap()));
  assert.ok(!equalValues(new WeakSet(), new WeakSet()));
  assert.ok(!equalValues(Promise.resolve(1), Promise.resolve(1)));
  assert.ok(!equalValues([1], new Set([1])));
});

test("equalValues compares Map and Set contents without order sensitivity", () => {
  assert.ok(equalValues(new Set([1, 2, 3]), new Set([3, 2, 1])));
  assert.ok(!equalValues(new Set([1, 2]), new Set([1, 3])));
  assert.ok(!equalValues(new Set([1, 2, 3]), new Set([1, 2, 3, 4])));
  assert.ok(
    equalValues(
      new Map([
        ["a", 1],
        ["b", 2],
      ]),
      new Map([
        ["b", 2],
        ["a", 1],
      ]),
    ),
  );
  assert.ok(
    !equalValues(
      new Map([
        ["a", 1],
        ["b", 2],
      ]),
      new Map([
        ["a", 1],
        ["b", 3],
      ]),
    ),
  );
});

test("equalValues respects strict-mode array length and prototype identity", () => {
  const sparse = [1];
  sparse.length = 3;
  sparse.push(1);
  // Non-strict ignores length gap in strict sense; here arrays differ by length.
  assert.ok(!equalValues([1, undefined, undefined], sparse, true));
  // Prototype mismatch in strict mode is a failure.
  class Sub extends Array {}
  assert.ok(!equalValues(Sub.from([1, 2]), [1, 2], true));
  // In non-strict mode, those compare equal because content matches.
  assert.ok(equalValues(Sub.from([1, 2]), [1, 2]));
});

test("equalValues detects shared substructure without infinite recursion on cycles", () => {
  const a = { value: 1 };
  a.self = a;
  const b = { value: 1 };
  b.self = b;
  assert.ok(equalValues(a, b));
  const c = { value: 1 };
  const d = { value: 1 };
  c.sibling = d;
  d.sibling = c;
  assert.ok(equalValues(c, d));
});

test("equalValues falls back to deep-strict-equal for non-array typed objects", () => {
  const leftBuffer = new Uint8Array([1, 2, 3]);
  const rightBuffer = new Uint8Array([1, 2, 3]);
  assert.ok(equalValues(leftBuffer, rightBuffer));
  assert.ok(!equalValues(leftBuffer, new Uint8Array([1, 2, 4])));
});

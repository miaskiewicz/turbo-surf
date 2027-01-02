// Pure-JS unit coverage of the evaluation codec: runs without the native addon.
import assert from "node:assert/strict";
import test from "node:test";
import {
  decodeEvaluationError,
  decodeEvaluationValue,
  encodeEvaluationError,
  encodeEvaluationValue,
  evaluationArgument,
  evaluationReadSource,
  safeStringifyEnvelope,
  safeStringifyTuple,
  stringifyEvaluationEnvelope,
} from "./evaluation-codec.mjs";

test("safeStringifyTuple escapes every JSON-reserved character class", () => {
  assert.equal(safeStringifyTuple(null), "null");
  assert.equal(safeStringifyTuple(true), "true");
  assert.equal(safeStringifyTuple(false), "false");
  assert.equal(safeStringifyTuple(0), "0");
  assert.equal(safeStringifyTuple(42), "42");
  assert.equal(safeStringifyTuple(-3.5), "-3.5");
  assert.equal(safeStringifyTuple(Number.POSITIVE_INFINITY), "null");
  assert.equal(safeStringifyTuple(Number.NEGATIVE_INFINITY), "null");
  assert.equal(safeStringifyTuple(Number.NaN), "null");
  assert.equal(safeStringifyTuple(""), '""');
  assert.equal(safeStringifyTuple('a"b\\c'), '"a\\"b\\\\c"');
  assert.equal(safeStringifyTuple("\b\t\n\f\r"), '"\\b\\t\\n\\f\\r"');
  assert.equal(safeStringifyTuple("\u0001"), '"\\u0001"');
  assert.equal(safeStringifyTuple("\u007e"), '"~"');
  // Paired surrogate round-trips as raw UTF-16 unchanged.
  const paired = "\ud83d\ude00";
  assert.equal(safeStringifyTuple(paired), `"${paired}"`);
  // Lone high surrogate at end is escaped.
  assert.equal(safeStringifyTuple("\ud800"), '"\\ud800"');
  // Lone high surrogate followed by non-low-surrogate is escaped.
  assert.equal(safeStringifyTuple("\ud800a"), '"\\ud800a"');
  // Lone low surrogate is escaped.
  assert.equal(safeStringifyTuple("\udc00"), '"\\udc00"');
  assert.equal(safeStringifyTuple([1, [2, null], "x"]), '[1,[2,null],"x"]');
  assert.throws(() => safeStringifyTuple({ x: 1 }), TypeError);
  assert.throws(() => safeStringifyTuple(undefined), TypeError);
});

test("encodeEvaluationValue tags every carrier shape and decodes back", () => {
  assert.deepEqual(encodeEvaluationValue(undefined), ["undefined"]);
  assert.deepEqual(
    encodeEvaluationValue(() => 1),
    ["undefined"],
  );
  assert.deepEqual(encodeEvaluationValue(Symbol("x")), ["undefined"]);
  assert.deepEqual(encodeEvaluationValue(123n), ["bigint", "123"]);
  assert.deepEqual(encodeEvaluationValue(-0), ["number", "-0"]);
  assert.deepEqual(encodeEvaluationValue(Number.POSITIVE_INFINITY), ["number", "Infinity"]);
  assert.deepEqual(encodeEvaluationValue(Number.NaN), ["number", "NaN"]);
  assert.deepEqual(encodeEvaluationValue(7), ["value", 7]);
  assert.deepEqual(encodeEvaluationValue(null), ["value", null]);
  assert.deepEqual(encodeEvaluationValue("abc"), ["value", "abc"]);
  assert.deepEqual(encodeEvaluationValue(true), ["value", true]);
  const date = new Date("2026-03-04T05:06:07.000Z");
  assert.deepEqual(encodeEvaluationValue(date), ["date", "2026-03-04T05:06:07.000Z"]);
  assert.deepEqual(encodeEvaluationValue(/abc/gi), ["regexp", "abc", "gi"]);

  const shared = { value: 5 };
  const cyclic = { shared, again: shared };
  cyclic.self = cyclic;
  const tagged = encodeEvaluationValue(cyclic);
  const wire = safeStringifyEnvelope("value", tagged);
  const result = decodeEvaluationValue(JSON.parse(wire).value);
  assert.equal(result.self, result);
  assert.equal(result.shared, result.again);
  assert.equal(result.shared.value, 5);

  const array = [1, "two"];
  const taggedArray = encodeEvaluationValue(array);
  const round = decodeEvaluationValue(taggedArray);
  assert.deepEqual(round, array);

  // decodeEvaluationValue handles every tag kind directly.
  assert.equal(decodeEvaluationValue(["undefined"]), undefined);
  assert.equal(decodeEvaluationValue(["value", 42]), 42);
  assert.ok(Object.is(decodeEvaluationValue(["number", "-0"]), -0));
  assert.equal(decodeEvaluationValue(["number", "Infinity"]), Number.POSITIVE_INFINITY);
  assert.equal(decodeEvaluationValue(["bigint", "99"]), 99n);
  assert.deepEqual(decodeEvaluationValue(["date", "1970-01-01T00:00:00.000Z"]), new Date(0));
  const pattern = decodeEvaluationValue(["regexp", "xy", "g"]);
  assert.equal(pattern.source, "xy");
  assert.equal(pattern.flags, "g");
});

test("stringifyEvaluationEnvelope preserves JSON scalar forms and drops unsupported members", () => {
  assert.equal(stringifyEvaluationEnvelope(undefined), undefined);
  assert.equal(stringifyEvaluationEnvelope(null), "null");
  assert.equal(stringifyEvaluationEnvelope(7), "7");
  assert.equal(stringifyEvaluationEnvelope("x"), '"x"');
  assert.equal(stringifyEvaluationEnvelope(true), "true");
  // Date brand → ISO string; invalid Date → null.
  assert.equal(stringifyEvaluationEnvelope(new Date(0)), '"1970-01-01T00:00:00.000Z"');
  assert.equal(stringifyEvaluationEnvelope(new Date(NaN)), "null");
  // Boxed primitive brands unwrap to their primitive values.
  assert.equal(stringifyEvaluationEnvelope(Object(7)), "7");
  assert.equal(stringifyEvaluationEnvelope(Object("hi")), '"hi"');
  assert.equal(stringifyEvaluationEnvelope(Object(true)), "true");
  // Boxed bigint brand still requires a handler (matches JSON.stringify's TypeError).
  assert.throws(() => stringifyEvaluationEnvelope(Object(5n)), TypeError);
  // Arrays render undefined slots as null; nested objects recurse.
  const values = [undefined];
  values.length = 3;
  values.push(1, "x", null);
  assert.equal(stringifyEvaluationEnvelope(values), '[null,null,null,1,"x",null]');
  // Ignored members: functions, undefined, bigint drop from object output.
  const record = { a: 1, b() {}, c: undefined, d: { e: 2 } };
  assert.equal(stringifyEvaluationEnvelope(record), '{"a":1,"d":{"e":2}}');
});

test("evaluationReadSource wraps the user script with the envelope serializer", () => {
  const src = evaluationReadSource("return 1 + 2");
  assert.ok(src.startsWith("return ("));
  assert.ok(src.includes("stringifyEvaluationEnvelope") || src.includes("[object Date]"));
  assert.ok(src.endsWith("return 1 + 2 })());"));
});

test("evaluationArgument returns decoder-free forms for plain and undefined values", () => {
  assert.equal(evaluationArgument(undefined), "undefined");
  assert.equal(evaluationArgument(42), "42");
  assert.equal(evaluationArgument("hi"), '"hi"');
  const source = evaluationArgument({ a: 1 });
  assert.ok(source.startsWith("(function "));
  assert.ok(source.includes('"object"'));
});

test("encodeEvaluationError accepts Error-shaped and string inputs", () => {
  const error = new TypeError("boom");
  const encoded = encodeEvaluationError(error);
  assert.equal(encoded.name, "TypeError");
  assert.equal(encoded.message, "boom");
  assert.equal(typeof encoded.stack, "string");
  const bare = encodeEvaluationError("plain");
  assert.equal(bare.name, "Error");
  assert.equal(bare.message, "plain");
  assert.equal(bare.stack, undefined);
  // An Error without stack → stack stays undefined.
  const bareError = { message: "m" };
  const enc = encodeEvaluationError(bareError);
  assert.equal(enc.name, "Error");
  assert.equal(enc.message, "m");
  assert.equal(enc.stack, undefined);
});

test("safeStringifyEnvelope wraps value/error payloads and rejects other keys", () => {
  const tagged = encodeEvaluationValue(["a", 1]);
  assert.equal(
    safeStringifyEnvelope("value", tagged),
    '{"value":' + safeStringifyTuple(tagged) + "}",
  );
  const error = encodeEvaluationError(new Error("msg"));
  const wire = JSON.parse(safeStringifyEnvelope("error", error));
  assert.equal(wire.error.name, "Error");
  assert.equal(wire.error.message, "msg");
  // No-stack path emits a shorter envelope (no `"stack"` key).
  assert.ok(!safeStringifyEnvelope("error", { name: "E", message: "m" }).includes('"stack"'));
  assert.throws(() => safeStringifyEnvelope("other", tagged), TypeError);
});

test("decodeEvaluationError recovers the standard error constructors, else Error", () => {
  for (const name of [
    "TypeError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "EvalError",
    "URIError",
  ]) {
    const reconstructed = decodeEvaluationError({ name, message: "m", stack: `${name} stack` });
    assert.equal(reconstructed.constructor.name, name);
    assert.equal(reconstructed.name, name);
    assert.equal(reconstructed.message, "m");
    assert.equal(reconstructed.stack, `${name} stack`);
  }
  const plain = decodeEvaluationError({ name: "NotBuiltIn", message: "x" });
  assert.equal(plain.constructor, Error);
  assert.equal(plain.name, "NotBuiltIn");
  // Missing stack stays as the synthesized default.
  assert.equal(typeof plain.stack, "string");
});

import assert from "node:assert/strict";
import test from "node:test";
import { newPage } from "./index.mjs";
import { stringifyEvaluationEnvelope } from "./evaluation-codec.mjs";

test("driver records preserve JSON scalar forms and omit unsupported object members", () => {
  const values = [undefined];
  values.length = 2;
  values.push(null, false, 0, "text", NaN);
  const record = {
    values,
    absent: undefined,
    callable() {},
    validDate: new Date(123),
    invalidDate: new Date(NaN),
    boxed: [new Number(7), new String("text"), new Boolean(false)],
    empty: {},
  };
  assert.deepEqual(JSON.parse(stringifyEvaluationEnvelope(record)), {
    values: [null, null, null, false, 0, "text", null],
    validDate: "1970-01-01T00:00:00.123Z",
    invalidDate: null,
    boxed: [7, "text", false],
    empty: {},
  });
  assert.equal(stringifyEvaluationEnvelope(undefined), undefined);
  assert.throws(() => stringifyEvaluationEnvelope(Object(1n)), TypeError);
});

async function poisonedPage(run) {
  const page = newPage();
  try {
    await page.setContent("<input value='kept'><p>text</p>");
    await run(page);
  } finally {
    await page.close();
  }
}

const poison = () => {
  globalThis.jsonHookCalls = 0;
  const hook = () => {
    globalThis.jsonHookCalls++;
    throw new Error("guest toJSON must not serialize evaluator envelopes");
  };
  Array.prototype.toJSON = hook;
  Object.prototype.toJSON = hook;
};

function check(value) {
  assert.equal(value.array[0], undefined);
  assert.ok(Number.isNaN(value.array[1]));
  assert.equal(value.array[2], Infinity);
  assert.equal(value.array[3], -Infinity);
  assert.ok(Object.is(value.array[4], -0));
  assert.equal(value.array[5], 42n);
  assert.equal(value.self, value);
  assert.equal(value.shared, value.again);
  assert.equal(value.date.getTime(), 123);
  assert.equal(value.pattern.source, "test");
  assert.equal(value.pattern.flags, "gi");
  assert.ok(Object.hasOwn(value, "toJSON"));
  assert.equal(value.toJSON, undefined);
}

const value = () => {
  const shared = { answer: 42 };
  const result = {
    array: [undefined, NaN, Infinity, -Infinity, -0, 42n],
    shared,
    again: shared,
    date: new Date(123),
    pattern: /test/gi,
    toJSON() {
      globalThis.jsonHookCalls++;
      throw new Error("result toJSON must not run");
    },
  };
  result.self = result;
  return result;
};

test("Page.evaluate transports cycles and typed values without invoking guest JSON hooks", async () => {
  await poisonedPage(async (page) => {
    await page.evaluate(poison);
    check(await page.evaluate(value));
    assert.equal(await page.evaluate(() => globalThis.jsonHookCalls), 0);
    assert.equal(await page.evaluate(() => undefined), undefined);
    assert.equal(await page.evaluate(() => 17n), 17n);
    await assert.rejects(
      page.evaluate(() => {
        throw new RangeError("expected guest failure");
      }),
      (error) => error instanceof RangeError && error.message === "expected guest failure",
    );
    assert.equal(await page.locator("input").inputValue(), "kept");
    assert.equal(await page.evaluate(() => globalThis.jsonHookCalls), 0);
  });
});

test("Frame.evaluate ignores inherited JSON hooks in its actual realm", async () => {
  await poisonedPage(async (page) => {
    await page.setContent("<iframe srcdoc='<p>frame</p>'></iframe>");
    const frame = page.frames()[1];
    await frame.evaluate(poison);
    check(await frame.evaluate(value));
    assert.equal(await frame.evaluate(() => globalThis.jsonHookCalls), 0);
  });
});

test("evaluateHandle and handle-based arguments preserve values under poisoned JSON prototypes", async () => {
  await poisonedPage(async (page) => {
    await page.evaluate(poison);
    const handle = await page.evaluateHandle(value);
    try {
      check(await handle.jsonValue());
      assert.equal(await page.evaluate((arg) => arg.shared.answer, handle), 42);
      assert.equal(await handle.evaluate((arg) => arg.array[5]), 42n);
      assert.equal(await page.evaluate(() => globalThis.jsonHookCalls), 0);
    } finally {
      await handle.dispose();
    }
  });
});

test("exposed-binding evaluations retain hook-free result and error carriers", async () => {
  await poisonedPage(async (page) => {
    await page.exposeFunction("hostAnswer", () => 42);
    await page.exposeFunction("hostArguments", (...args) => args);
    await page.evaluate(poison);
    assert.deepEqual(
      await page.evaluate(
        async () =>
          await hostArguments(
            new Date(123),
            new Date(NaN),
            new Number(7),
            new String("text"),
            new Boolean(false),
          ),
      ),
      ["1970-01-01T00:00:00.123Z", null, 7, "text", false],
    );
    assert.deepEqual(await page.evaluate(async () => ({ answer: await hostAnswer() })), {
      answer: 42,
    });
    await assert.rejects(
      page.evaluate(async () => {
        await hostAnswer();
        throw new TypeError("binding evaluation failure");
      }),
      /binding evaluation failure/,
    );
    assert.equal(await page.evaluate(() => globalThis.jsonHookCalls), 0);
  });
});

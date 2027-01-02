import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";

const source = readFileSync(new URL("./index.mjs", import.meta.url), "utf8");
const hashes = {};
function actualHelper(name, native = {}) {
  const marker = `function ${name}(`;
  const start = source.indexOf(marker);
  assert.ok(start >= 0, `Missing actual ${name}`);
  assert.equal(source.lastIndexOf(marker), start, `Ambiguous actual ${name}`);
  const end = source.indexOf("\n}\n", start);
  assert.ok(end > start, `Missing end of actual ${name}`);
  const text = source.slice(start, end + 2);
  hashes[name] = createHash("sha256").update(text).digest("hex");
  return new Function(
    "native",
    "Buffer",
    `"use strict";return (${text});\n//# sourceURL=shim-cc-extracted-${name}`,
  )(native, Buffer);
}
const native = {};
const follow = actualHelper("followStaticClickIntent", native);
const bodyBytes = actualHelper("hostRouteBody");
const owned = actualHelper("ownedNavigationResponse");

test("CC click fallback preserves late getters, query bases and follow result identity", (t) => {
  t.diagnostic(JSON.stringify(hashes));
  for (const [query, queryBase, base] of [
    [false, "unused", "https://owner.test/"],
    [true, "https://child.test/", "https://child.test/"],
    [true, null, "https://owner.test/"],
    [true, undefined, "https://owner.test/"],
  ]) {
    const reads = [];
    const result = {};
    native.clickNode = (html, node, url) => {
      reads.push("native");
      assert.deepEqual([html, node, url], ["source", 7, base]);
      return '{"action":"navigate","url":"https://next.test/"}';
    };
    const locator = {
      _node() {
        reads.push("node");
        return 7;
      },
      _needsQuery() {
        reads.push("query");
        return query;
      },
      get _queryBaseURL() {
        reads.push("query-base");
        return queryBase;
      },
      get _html() {
        reads.push("html");
        return "source";
      },
      _page: {
        get _url() {
          reads.push("owner-url");
          return "https://owner.test/";
        },
        _followIntent(intent) {
          reads.push("follow");
          assert.equal(intent.action, "navigate");
          return result;
        },
      },
    };
    assert.equal(follow(locator), result);
    const expected = ["node", "query"];
    if (query) expected.push("query-base");
    if (!query || queryBase == null) expected.push("owner-url");
    assert.deepEqual(reads, [...expected, "html", "native", "follow"]);
  }
});

test("CC click missing targets and non-navigation intents cannot call a late follow getter", () => {
  for (const node of [null, undefined]) {
    assert.equal(
      follow({
        _node: () => node,
        get _page() {
          throw new Error("late page read");
        },
        _needsQuery() {
          throw new Error("late query read");
        },
      }),
      undefined,
    );
  }
  native.clickNode = () => '{"action":"inert"}';
  assert.equal(
    follow({
      _node: () => 4,
      _needsQuery: () => false,
      _html: "source",
      _page: {
        _url: "https://owner.test/",
        get _followIntent() {
          throw new Error("late follow");
        },
      },
    }),
    undefined,
  );
  const failure = new Error("native click failed");
  native.clickNode = () => {
    throw failure;
  };
  assert.throws(
    () =>
      follow({
        _node: () => 4,
        _needsQuery: () => false,
        _html: "source",
        _page: { _url: "url" },
      }),
    (error) => error === failure,
  );
});

test("CC route abort and no-content status short circuit body getters", () => {
  const value = {
    get bodyBytes() {
      throw new Error("forbidden body read");
    },
  };
  assert.equal(bodyBytes(undefined, true, 200).length, 0);
  for (const status of [204, 205, 304]) assert.equal(bodyBytes(value, false, status).length, 0);
});

test("CC route bodies preserve bytes, nullish defaults and source failures", () => {
  let reads = 0;
  const original = Buffer.from([0, 255, 10]);
  const actual = bodyBytes(
    {
      get bodyBytes() {
        reads++;
        return original;
      },
    },
    false,
    200,
  );
  assert.deepEqual(actual, original);
  assert.notEqual(actual, original);
  assert.equal(reads, 1);
  for (const value of [undefined, null])
    assert.equal(bodyBytes({ bodyBytes: value }, false, 200).length, 0);
  const failure = new Error("body failed");
  assert.throws(
    () =>
      bodyBytes(
        {
          get bodyBytes() {
            throw failure;
          },
        },
        false,
        200,
      ),
    (error) => error === failure,
  );
});

test("CC navigation null responses never read unneeded request or owner getters", () => {
  const owner = {
    get responses() {
      throw new Error("late owner lookup");
    },
  };
  assert.equal(
    owned(
      {
        sameDocument: true,
        get requestId() {
          throw new Error("late request lookup");
        },
      },
      owner,
    ),
    null,
  );
  for (const [requestId, finalUrl] of [
    [null, "about:blank"],
    [undefined, "ABOUT:blank#next"],
  ])
    assert.equal(owned({ sameDocument: false, requestId, finalUrl }, owner), null);
});

test("CC navigation response lookup preserves order, identity and missing-response error", () => {
  const reads = [];
  const response = {};
  const receipt = {
    sameDocument: "true",
    requestId: {
      toString() {
        reads.push("key");
        return "17";
      },
    },
    get finalUrl() {
      throw new Error("unneeded URL read");
    },
  };
  const owner = {
    get responses() {
      reads.push("owner");
      return {
        get(key) {
          reads.push("get");
          assert.equal(key, "17");
          return response;
        },
      };
    },
  };
  assert.equal(owned(receipt, owner), response);
  assert.deepEqual(reads, ["owner", "key", "get"]);
  assert.throws(
    () => owned({ requestId: null, finalUrl: "https://missing.test/" }, { responses: new Map() }),
    /Native navigation completed without an owned navigation response/,
  );
});

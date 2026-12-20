import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const sourceUrl = new URL(
  "../../rust/crates/turbo-surf-mcp/src/element_inspect.js",
  import.meta.url,
);
const source = readFileSync(sourceUrl, "utf8");
const profiler = new inspector.Session();
profiler.connect();
const post = (name, args = {}) =>
  new Promise((resolve, reject) => {
    profiler.post(name, args, (error, result) => (error ? reject(error) : resolve(result)));
  });
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });

// Rust integration tests exercise the native engine. These fixtures isolate helper branches.
function fixture() {
  class Node {
    get isConnected() {
      return this.connected;
    }
    get ownerDocument() {
      return this.owner;
    }
  }
  class Element extends Node {
    getBoundingClientRect() {
      return this.box;
    }
  }
  class Document {
    querySelector(selector) {
      if (selector === "[") throw new SyntaxError("Invalid selector");
      return this.nodes[selector] ?? null;
    }
  }
  class CSSStyleDeclaration {
    constructor(values) {
      this.values = values;
    }
    get length() {
      return Object.keys(this.values).length;
    }
    item(index) {
      return Object.keys(this.values)[index];
    }
    getPropertyValue(key) {
      return Object.hasOwn(this.values, key) ? this.values[key] : "";
    }
  }
  class DOMRectReadOnly {}
  const box = new DOMRectReadOnly();
  box.data = { x: 2, y: 3, width: 4, height: 5, top: 3, right: 6, bottom: 8, left: 2 };
  for (const key of Object.keys(box.data)) {
    Object.defineProperty(DOMRectReadOnly.prototype, key, {
      configurable: true,
      get() {
        return this.data[key];
      },
    });
  }
  const node = Object.assign(new Element(), {
    connected: true,
    box,
    css: new CSSStyleDeclaration({ color: "red", "--x": "hi" }),
  });
  const doc = Object.assign(new Document(), { nodes: { "#x": node } });
  node.owner = doc;
  let view;
  const context = vm.createContext({
    Node,
    Element,
    Document,
    CSSStyleDeclaration,
    DOMRectReadOnly,
    getComputedStyle(element) {
      assert.equal(this, view, "native Window operation needs its captured realm receiver");
      return element.css;
    },
  });
  view = vm.runInContext("globalThis", context);
  const factory = vm.runInContext(source, context, { filename: sourceUrl.href });
  const inspect = factory(doc, (id) => (id === 1 ? node : undefined));
  return {
    inspect,
    node,
    doc,
    context,
    Node,
    Element,
    Document,
    CSSStyleDeclaration,
    DOMRectReadOnly,
  };
}
const environment = fixture();
const plain = (value) => JSON.parse(JSON.stringify(value));

test("reads rectangle edges and selected or enumerated CSS", () => {
  const { inspect } = environment;
  assert.deepEqual(plain(inspect({ selector: "#x" }, "get_box", null)), {
    x: 2,
    y: 3,
    width: 4,
    height: 5,
    top: 3,
    right: 6,
    bottom: 8,
    left: 2,
  });
  assert.deepEqual(plain(inspect({ handle: 1 }, "get_styles", null)), {
    color: "red",
    "--x": "hi",
  });
  assert.deepEqual(
    plain(inspect({ selector: "#x" }, "get_styles", ["--x", "missing", "__proto__"])),
    { "--x": "hi", missing: "", ["__proto__"]: "" },
  );
  assert.deepEqual(plain(inspect({ selector: "#x" }, "get_styles", [])), {});
});

test("missing, detached, invalid and oversized reads never pretend success", () => {
  const { inspect, node, CSSStyleDeclaration } = environment;
  assert.equal(inspect({ selector: "#missing" }, "get_box", null), null);
  assert.equal(inspect({ handle: 2 }, "get_styles", null), null);
  assert.throws(() => inspect({ selector: "[" }, "get_box", null), /Invalid selector/);
  node.connected = false;
  assert.throws(() => inspect({ handle: 1 }, "get_box", null), /Detached element/);
  node.connected = true;
  node.css = new CSSStyleDeclaration({});
  assert.deepEqual(plain(inspect({ handle: 1 }, "get_styles", null)), {});
  const values = Object.fromEntries(Array.from({ length: 1024 }, (_, n) => [`--p${n}`, `${n}`]));
  node.css = new CSSStyleDeclaration(values);
  assert.equal(Object.keys(inspect({ handle: 1 }, "get_styles", null)).length, 1024);
  values["--excess"] = "1";
  assert.throws(() => inspect({ handle: 1 }, "get_styles", null), /exceeds 1024/);
  assert.deepEqual(plain(inspect({ handle: 1 }, "get_styles", ["--excess"])), {
    "--excess": "1",
  });
  node.css = new CSSStyleDeclaration({ color: "red" });
});

test("handle lookup ignores inherited selector getters", () => {
  const { inspect } = environment;
  const locator = Object.create({
    get selector() {
      throw new Error("inherited selector must not run");
    },
  });
  locator.handle = 1;
  assert.equal(inspect(locator, "get_box", null).width, 4);
});

test("selected and enumerated CSS honor the aggregate UTF-16 budget", () => {
  const { inspect, node, CSSStyleDeclaration } = environment;
  const values = { "--a": "x".repeat(32765), "--b": "x".repeat(32765) };
  node.css = new CSSStyleDeclaration(values);
  for (const properties of [null, ["--a", "--b"]]) {
    assert.deepEqual(plain(inspect({ handle: 1 }, "get_styles", properties)), values);
  }
  values["--b"] += "x";
  for (const properties of [null, ["--a", "--b"]]) {
    assert.throws(
      () => inspect({ handle: 1 }, "get_styles", properties),
      /Computed CSS text exceeds 65536 UTF-16 units/,
    );
  }
  const unicode = { "--limit": "😀".repeat(32764) + "x" };
  node.css = new CSSStyleDeclaration(unicode);
  assert.deepEqual(plain(inspect({ handle: 1 }, "get_styles", null)), unicode);
  unicode["--limit"] += "x";
  assert.throws(
    () => inspect({ handle: 1 }, "get_styles", ["--limit"]),
    /Computed CSS text exceeds 65536 UTF-16 units/,
  );
  node.css = new CSSStyleDeclaration({ color: "red" });
});

test("adopted elements fail at the read boundary for selectors and retained handles", () => {
  const { inspect, node, doc } = environment;
  const foreign = {};
  node.owner = foreign;
  for (const locator of [{ selector: "#x" }, { handle: 1 }]) {
    assert.throws(() => inspect(locator, "get_box", null), /Element belongs to another document/);
    assert.throws(
      () => inspect(locator, "get_styles", ["color"]),
      /Element belongs to another document/,
    );
  }
  node.owner = doc;
  const adoptingLocator = {
    get handle() {
      node.owner = foreign;
      return 1;
    },
  };
  assert.throws(
    () => inspect(adoptingLocator, "get_styles", ["color"]),
    /Element belongs to another document/,
  );
  node.owner = doc;
  assert.equal(inspect({ handle: 1 }, "get_box", null).width, 4);
});

test("captured intrinsics resist guest changes and preserve layout errors", () => {
  const {
    inspect,
    node,
    doc,
    context,
    Node,
    Document,
    Element,
    CSSStyleDeclaration,
    DOMRectReadOnly,
  } = environment;
  const fail = () => {
    throw new Error("guest override");
  };
  Document.prototype.querySelector = fail;
  Element.prototype.getBoundingClientRect = fail;
  CSSStyleDeclaration.prototype.getPropertyValue = fail;
  CSSStyleDeclaration.prototype.item = fail;
  Object.defineProperty(CSSStyleDeclaration.prototype, "length", { get: fail });
  Object.defineProperty(DOMRectReadOnly.prototype, "x", { get: fail });
  Object.defineProperty(Node.prototype, "ownerDocument", { get: fail });
  context.getComputedStyle = fail;
  vm.runInContext('Object.prototype.hasOwnProperty = () => { throw Error("guest own"); }', context);
  assert.equal(inspect({ selector: "#x" }, "get_box", null).x, 2);
  assert.equal(inspect({ handle: 1 }, "get_styles", null).color, "red");
  node.owner = {};
  assert.throws(
    () => inspect({ handle: 1 }, "get_styles", []),
    /Element belongs to another document/,
  );
  node.owner = doc;
  Object.defineProperty(node, "box", {
    get() {
      throw new Error("unsupported layout");
    },
  });
  assert.throws(() => inspect({ selector: "#x" }, "get_box", null), /unsupported layout/);
});

test("guest Error replacement cannot mask host read failures", () => {
  const { inspect, node, context, CSSStyleDeclaration } = environment;
  context.Error = class GuestError extends Error {
    constructor() {
      super("guest replaced host error");
    }
  };
  node.connected = false;
  assert.throws(() => inspect({ handle: 1 }, "get_box", null), /Detached element reference/);
  node.connected = true;
  node.css = new CSSStyleDeclaration(
    Object.fromEntries(Array.from({ length: 1025 }, (_, n) => [`--p${n}`, `${n}`])),
  );
  assert.throws(() => inspect({ handle: 1 }, "get_styles", null), /Computed style exceeds 1024/);
  node.css = new CSSStyleDeclaration({ "--limit": "x".repeat(65530) });
  assert.throws(
    () => inspect({ handle: 1 }, "get_styles", ["--limit"]),
    /Computed CSS text exceeds 65536 UTF-16 units/,
  );
});

after(async () => {
  const { result } = await post("Profiler.takePreciseCoverage");
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
  const scripts = result.filter((script) => script.url === sourceUrl.href);
  assert.equal(scripts.length, 1, "one compiled helper gives one unmerged coverage record");
  const ranges = scripts[0].functions.flatMap((fn) => fn.ranges);
  const uncovered = ranges.filter((range) => range.count === 0);
  assert.ok(ranges.length > 0);
  assert.deepEqual(uncovered, [], "every emitted helper range must run");
  if (process.env.ELEMENT_INSPECT_COVERAGE) {
    writeFileSync(
      process.env.ELEMENT_INSPECT_COVERAGE,
      JSON.stringify(
        {
          file: sourceUrl.href,
          sourceSha256: createHash("sha256").update(source).digest("hex"),
          source,
          scripts,
          ranges: ranges.length,
          uncovered,
        },
        null,
        2,
      ),
    );
  }
  console.log(`element_inspect.js: ${ranges.length}/${ranges.length} emitted V8 ranges covered`);
});

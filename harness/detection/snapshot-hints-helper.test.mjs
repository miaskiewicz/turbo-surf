import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const sourceUrl = new URL(
  "../../rust/crates/turbo-surf-mcp/src/snapshot_hints.js",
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

// Rust tests compare real parsed and native documents; these fixtures isolate collector branches.
class Node {
  get parentNode() {
    return this.parent;
  }
  get textContent() {
    this.reads++;
    return this.content;
  }
}
class NodeList {
  #values;
  constructor(values) {
    this.#values = values;
  }
  get length() {
    return this.#values.length;
  }
  item(index) {
    return this.#values[index] ?? null;
  }
}
class Element extends Node {
  constructor(tag = "BUTTON", attrs = {}) {
    super();
    this.tag = tag;
    this.attrs = attrs;
    this.queries = {};
    this.classChildren = [];
    this.parent = null;
    this.content = "";
    this.reads = 0;
  }
  get tagName() {
    return this.tag;
  }
  getAttribute(name) {
    return this.attrs[name] ?? null;
  }
  querySelector(selector) {
    return this.queries[selector] ?? null;
  }
  querySelectorAll() {
    return new NodeList(this.classChildren);
  }
  matches() {
    return this.image === true;
  }
}
const doc = {};
const nodes = new Map();
const context = vm.createContext({ Node, Element, NodeList });
const factory = vm.runInContext(source, context, { filename: sourceUrl.href });
const attach = factory(doc, (key) => nodes.get(key));
const plain = (value) => JSON.parse(JSON.stringify(value));
let nextId = 0;
function record(node, name = "") {
  const key = ++nextId;
  nodes.set(key, node);
  return { key: `${key}`, name };
}
function collect(node) {
  const row = record(node);
  attach([row]);
  return plain(row._hint_signals);
}

const empty = {
  data_icon: "",
  sprite: "",
  classes: "",
  image: "",
  test_id: "",
  name: "",
  id: "",
  context: "",
};

test("collector binds author signals to each retained identity", () => {
  const first = new Element("BUTTON", {
    "data-icon": "cart",
    "data-testid": "buy",
    name: "checkout",
    id: "submit",
  });
  first.queries.use = new Element("USE", { href: "/sprites.svg#cart" });
  first.queries["img[src],input[type=image][src]"] = new Element("IMG", {
    src: "/img/cart.png?secret=x",
  });
  const second = new Element("INPUT", { src: "/img/second.png" });
  second.image = true;
  const rows = [record(second), record(first)];
  attach(rows);
  assert.equal(rows[0]._hint_signals.image, "/img/second.png");
  assert.deepEqual(plain(rows[1]._hint_signals), {
    ...empty,
    data_icon: "cart",
    sprite: "/sprites.svg#cart",
    image: "/img/cart.png?secret=x",
    test_id: "buy",
    name: "checkout",
    id: "submit",
  });
  const child = new Element("BUTTON", { "data-icon": "  " });
  child.queries["[data-icon]"] = new Element("I", { "data-icon": "heart" });
  child.queries.use = new Element("USE", { "xlink:href": "#old-sprite" });
  assert.equal(collect(child).data_icon, "heart");
  assert.equal(collect(child).sprite, "#old-sprite");
  assert.deepEqual(collect(new Element()), empty);
});

test("unique names avoid reads; duplicate and whitespace names receive signals", () => {
  const unique = new Element();
  Object.defineProperty(unique, "attrs", {
    get() {
      throw new Error("must not inspect unique control");
    },
  });
  const rows = [
    record(unique, "Only"),
    record(unique, "save"),
    record(new Element("BUTTON", { id: "first" }), "Save"),
    record(new Element("BUTTON", { id: "last" }), "Save"),
    record(new Element("BUTTON", { id: "blank" }), " \t "),
  ];
  attach(rows);
  assert.equal(rows[0]._hint_signals, undefined);
  assert.equal(rows[1]._hint_signals, undefined);
  assert.equal(rows[2]._hint_signals.id, "first");
  assert.equal(rows[3]._hint_signals.id, "last");
  assert.equal(rows[4]._hint_signals.id, "blank");
  const missing = { key: "99999999", name: "" };
  attach([missing]);
  assert.equal(missing._hint_signals, undefined);
  attach([]);
});

test("nearest container text is cached per capture and refreshed next time", () => {
  const article = new Element("ARTICLE");
  article.parent = doc;
  article.content = "Far";
  const list = new Element("LI");
  list.parent = article;
  list.content = "Near";
  const wrapper = new Element("DIV");
  wrapper.parent = list;
  const first = new Element();
  first.parent = wrapper;
  const second = new Element();
  second.parent = list;
  const rows = [record(first), record(second)];
  attach(rows);
  assert.equal(rows[0]._hint_signals.context, "Near");
  assert.equal(rows[1]._hint_signals.context, "Near");
  assert.equal(list.reads, 1);
  list.content = "Updated";
  attach(rows);
  assert.equal(rows[0]._hint_signals.context, "Updated");
  assert.equal(list.reads, 2);
  assert.equal(article.reads, 0);
  for (const tag of ["TR", "ARTICLE"]) {
    const container = new Element(tag);
    container.content = `${tag} text`;
    const node = new Element();
    node.parent = container;
    assert.equal(collect(node).context, `${tag} text`);
  }
  const noContainer = new Element();
  noContainer.parent = doc;
  assert.equal(collect(noContainer).context, "");
});

test("raw signals and class scans have exact finite bounds without broken surrogate pairs", () => {
  const long = new Element("BUTTON", { "data-icon": "😀".repeat(513), class: "x".repeat(512) });
  long.classChildren = [
    new Element("I", { class: "y".repeat(512) }),
    new Element("I", { class: "must not append" }),
  ];
  const signals = collect(long);
  assert.equal([...signals.data_icon].length, 512);
  assert.equal(signals.data_icon.length, 1024);
  assert.equal(signals.classes, "x".repeat(512));
  const invalid = new Element("BUTTON", { "data-icon": "\ud800x\udfff" });
  assert.equal(collect(invalid).data_icon, "�x�");
  const many = new Element();
  many.classChildren = Array.from({ length: 17 }, (_, n) => new Element("I", { class: `c${n}` }));
  assert.equal(
    collect(many).classes,
    " " + Array.from({ length: 16 }, (_, n) => `c${n}`).join(" "),
  );
  const article = new Element("ARTICLE");
  article.content = "a".repeat(513);
  const child = new Element();
  child.parent = article;
  assert.equal(collect(child).context, "a".repeat(512));
});

test("captured DOM and collection intrinsics resist guest replacement", () => {
  const node = new Element("BUTTON", { "data-icon": "real" });
  const container = new Element("ARTICLE");
  container.content = "Context";
  node.parent = container;
  node.classChildren = [new Element("I", { class: "fa-heart" })];
  const fail = () => {
    throw new Error("guest override");
  };
  Object.defineProperty(NodeList.prototype, "length", { get: fail });
  NodeList.prototype.item = fail;
  Element.prototype.getAttribute = fail;
  Element.prototype.querySelector = fail;
  Element.prototype.querySelectorAll = fail;
  Element.prototype.matches = fail;
  Object.defineProperty(Element.prototype, "tagName", { get: fail });
  Object.defineProperty(Node.prototype, "parentNode", { get: fail });
  Object.defineProperty(Node.prototype, "textContent", { get: fail });
  vm.runInContext(
    `
    Reflect.apply=()=>{throw Error('guest apply')};
    Object.create=()=>{throw Error('guest create')};
    Map.prototype.get=Map.prototype.set=()=>{throw Error('guest map')};
    WeakMap.prototype.get=WeakMap.prototype.set=()=>{throw Error('guest weak')};
    String.prototype.trim=String.prototype.slice=String.prototype.codePointAt=String.prototype.toWellFormed=()=>{throw Error('guest string')};
    Map=WeakMap=()=>{throw Error('guest constructor')};
  `,
    context,
  );
  const signals = collect(node);
  assert.equal(signals.data_icon, "real");
  assert.equal(signals.context, "Context");
  assert.equal(signals.classes, " fa-heart");
});

after(async () => {
  const { result } = await post("Profiler.takePreciseCoverage");
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
  const scripts = result.filter((script) => script.url === sourceUrl.href);
  assert.equal(scripts.length, 1);
  const ranges = scripts[0].functions.flatMap((fn) => fn.ranges);
  const uncovered = ranges.filter((range) => range.count === 0);
  const report = {
    file: sourceUrl.href,
    sourceSha256: createHash("sha256").update(source).digest("hex"),
    source,
    scripts,
    ranges: ranges.length,
    uncovered,
  };
  if (process.env.SNAPSHOT_HINTS_COVERAGE)
    writeFileSync(process.env.SNAPSHOT_HINTS_COVERAGE, JSON.stringify(report, null, 2));
  assert.ok(ranges.length > 0);
  assert.deepEqual(uncovered, [], "every emitted helper range must run");
  console.log(`snapshot_hints.js: ${ranges.length}/${ranges.length} emitted V8 ranges covered`);
});

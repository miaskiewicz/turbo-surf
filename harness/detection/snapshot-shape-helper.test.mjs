import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import inspector from "node:inspector";
import { after, test } from "node:test";
import vm from "node:vm";

const sourceURL = new URL(
  "../../rust/crates/turbo-surf-mcp/src/snapshot_shape.js",
  import.meta.url,
);
const sourceID = sourceURL.href;
const source = readFileSync(sourceURL, "utf8");
const profiler = new inspector.Session();
profiler.connect();
const post = (name, args = {}) =>
  new Promise((resolve, reject) => {
    profiler.post(name, args, (error, result) => (error ? reject(error) : resolve(result)));
  });
await post("Profiler.enable");
await post("Profiler.startPreciseCoverage", { callCount: true, detailed: true });

// Host seams supply known nodes/styles/control records. Rust tests use genuine native documents.
class Node {
  constructor(kind, data = null) {
    this.kind = kind;
    this.data = data;
    this.children = [];
    this.parent = null;
    this.owner = null;
  }
  get nodeType() {
    return this.kind;
  }
  get nodeValue() {
    return this.data;
  }
  get firstChild() {
    return this.children[0] ?? null;
  }
  get nextSibling() {
    if (!this.parent) return null;
    return this.parent.children[this.parent.children.indexOf(this) + 1] ?? null;
  }
  get parentElement() {
    return this.parent?.kind === 1 ? this.parent : null;
  }
  get baseURI() {
    return this.owner.base;
  }
}
class Element extends Node {
  constructor(tag, attrs = {}, style = {}) {
    super(1);
    this.tag = tag;
    this.attrs = attrs;
    this.style = { display: "block", opacity: "1", visibility: "visible", ...style };
    this.record = null;
  }
  get tagName() {
    return this.tag;
  }
  getAttribute(name) {
    return Object.hasOwn(this.attrs, name) ? this.attrs[name] : null;
  }
}
class NodeList {
  constructor(items) {
    this.items = items;
  }
  get length() {
    return this.items.length;
  }
  item(index) {
    return this.items[index] ?? null;
  }
}
class Document extends Node {
  constructor() {
    super(9);
    this.owner = this;
    this.base = "https://example.test/assets/";
    this.url = "https://example.test/path/page";
    this.caption = "Page";
    this.fixedRoots = null;
  }
  get body() {
    return this.find((node) => node.tag === "BODY")[0] ?? null;
  }
  get documentElement() {
    return this.find((node) => node.tag === "HTML")[0] ?? null;
  }
  get URL() {
    return this.url;
  }
  get title() {
    return this.caption;
  }
  find(predicate) {
    const result = [];
    const stack = [...this.children].reverse();
    while (stack.length) {
      const node = stack.pop();
      if (node.kind === 1 && predicate(node)) result.push(node);
      for (let at = node.children.length - 1; at >= 0; at--) stack.push(node.children[at]);
    }
    return result;
  }
  querySelectorAll(selector) {
    if (selector === "[") throw new SyntaxError("Invalid snapshot selector");
    if (this.fixedRoots) return new NodeList(this.fixedRoots);
    if (selector === ".scope")
      return new NodeList(
        this.find((node) => (node.attrs.class ?? "").split(" ").includes("scope")),
      );
    if (selector === "*") return new NodeList(this.find(() => true));
    if (selector === ".missing") return new NodeList([]);
    return new NodeList(this.find((node) => node.tag.toLowerCase() === selector));
  }
}
class CSSStyleDeclaration {
  constructor(values) {
    this.values = values;
  }
  getPropertyValue(name) {
    return this.values[name] ?? "";
  }
}
const urlHref = Object.getOwnPropertyDescriptor(URL.prototype, "href").get;
class RealmURL extends URL {
  get href() {
    return Reflect.apply(urlHref, this, []);
  }
}
let realmView;
const context = vm.createContext({
  Node,
  Element,
  NodeList,
  Document,
  CSSStyleDeclaration,
  URL: RealmURL,
  getComputedStyle(node) {
    assert.equal(this, realmView, "computed styles require their captured Window receiver");
    node.styleReads = (node.styleReads || 0) + 1;
    if (node.style.fail) throw new Error("unsupported native style");
    return new CSSStyleDeclaration(node.style);
  },
});
realmView = vm.runInContext("globalThis", context);
const factory = vm.runInContext(source, context, { filename: sourceID });
let nextKey = 0;
function own(node, doc) {
  const stack = [node];
  while (stack.length) {
    const current = stack.pop();
    current.owner = doc;
    stack.push(...current.children);
  }
}
function append(parent, ...children) {
  for (const child of children) {
    if (child.parent) child.parent.children.splice(child.parent.children.indexOf(child), 1);
    child.parent = parent;
    own(child, parent.owner);
    parent.children.push(child);
  }
  return parent;
}
function element(tag, attrs, style) {
  return new Element(tag, attrs, style);
}
function text(data, kind = 3) {
  return new Node(kind, data);
}
function control(tag = "BUTTON", name = "", attrs = {}) {
  const node = element(tag, attrs);
  node.record = {
    key: `${++nextKey}`,
    role: tag === "A" ? "link" : "button",
    name,
    value: tag === "INPUT" ? "live" : null,
    checked: null,
    disabled: false,
    form: tag === "A" ? null : "",
  };
  return node;
}
const options = (extra = {}) => ({
  selector: null,
  include_urls: false,
  forms_only: false,
  ...extra,
});
// `admits` is the host's pre-admission check, `annotate` its hint pass over admitted records.
function fixture({ admits = () => true, annotate = () => {} } = {}) {
  const doc = new Document();
  const html = element("HTML");
  const body = element("BODY");
  append(doc, html);
  append(html, body);
  const calls = [];
  const annotations = [];
  const capture = factory(
    doc,
    (node, forms, admit, budget) => {
      calls.push(node);
      if (!node.record || (forms && node.record.form === null)) return null;
      if (!admit) return true;
      if (!admits(node.record, budget)) return null;
      return Object.assign(Object.create(null), node.record);
    },
    (rows) => {
      annotations.push(Array.from(rows, (row) => row.key));
      annotate(rows);
    },
    () => null,
  );
  return { doc, html, body, calls, annotations, capture: (extra) => capture(options(extra)) };
}
const texts = (result) =>
  Array.from(result.nodes, (row) => row.text).filter((value) => value !== null);

test("raw structure keeps exact parent links, native keys, status and current values", () => {
  const f = fixture();
  const section = element("SECTION", { class: "scope" });
  const button = control("BUTTON", "Go");
  const input = control("INPUT", "Field");
  const status = element("DIV", { role: "status" });
  append(button, text("Go"));
  append(section, button, input, status, element("I", { "aria-live": "polite" }));
  append(f.body, section);
  const result = f.capture({ selector: ".scope" });
  assert.equal(result.matched_roots, 1);
  assert.equal(result.controls.length, 2);
  assert.equal(result.controls[0].key, button.record.key);
  assert.equal(result.controls[1].value, "live");
  assert.deepEqual(
    Array.from(result.nodes, (row) => row.parent),
    [null, 0, 1, 0, 0, 0],
  );
  assert.equal(result.nodes[1].key, button.record.key);
  assert.equal(result.nodes[4].status, true);
  assert.equal(result.nodes[5].status, true);
  assert.deepEqual(texts(result), ["Go"]);
  assert.deepEqual(f.annotations, [[button.record.key, input.record.key]]);
  input.record.value = "changed";
  assert.equal(f.capture({ selector: ".scope" }).controls[1].value, "changed");
  assert.equal(Object.getPrototypeOf(result), null);
  assert.equal(Object.getPrototypeOf(result.nodes), null);
  assert.equal(Object.getPrototypeOf(result.controls), null);
});

test("selector scope is applied before the control cap; overlap keeps one native record", () => {
  const f = fixture();
  append(f.body, ...Array.from({ length: 1024 }, () => control()));
  const outer = element("SECTION", { class: "scope" });
  const inner = element("DIV", { class: "scope" });
  const target = control("BUTTON", "Target");
  append(inner, target);
  append(outer, inner);
  append(f.body, outer);
  const result = f.capture({ selector: ".scope" });
  assert.equal(result.matched_roots, 2);
  assert.equal(result.controls.length, 1);
  assert.equal(result.controls[0].key, target.record.key);
  assert.equal(result.source_truncated, false);
  assert.equal(f.calls.filter((node) => node === target).length, 1);
  assert.equal(
    f.calls.some((node) => node.record && node !== target),
    false,
  );
  assert.equal(Array.from(result.nodes).filter((row) => row.key === target.record.key).length, 2);
});

test("1024 control records is exact; unadmitted overlap never duplicates host work", () => {
  const f = fixture();
  const outer = element("SECTION", { class: "scope" });
  const inner = element("DIV", { class: "scope" });
  append(inner, ...Array.from({ length: 1025 }, () => control()));
  append(outer, inner);
  append(f.body, outer);
  const result = f.capture({ selector: ".scope" });
  assert.equal(result.controls.length, 1024);
  assert.equal(result.source_truncated, true);
  const last = inner.children.at(-1);
  assert.equal(f.calls.filter((node) => node === last).length, 1);
  assert.equal(
    Array.from(result.nodes).filter((row) => row.tag === "BUTTON" && row.key === null).length,
    2,
  );
});

test("normalization occurs before the UTF-16 budget and matches Unicode whitespace", () => {
  const f = fixture();
  const section = element("SECTION");
  append(f.body, section);
  append(
    section,
    text("A" + " ".repeat(65536) + "B"),
    text(" \t\n"),
    text(""),
    text("C\u0085D "),
    text(" E"),
    text("F "),
    text("CDATA", 4),
  );
  assert.deepEqual(texts(f.capture()), ["A B", "C D", "E", "F", "CDATA"]);
  section.children.length = 0;
  append(section, text("x".repeat(65536)));
  const exact = f.capture();
  assert.equal(exact.source_truncated, false);
  assert.equal(texts(exact)[0].length, 65536);
  section.children[0].data += "x";
  const excess = f.capture();
  assert.equal(excess.source_truncated, true);
  assert.deepEqual(texts(excess), []);
  section.children[0].data = "😀".repeat(32768);
  assert.equal(f.capture().source_truncated, false);
  section.children[0].data += "😀";
  assert.equal(f.capture().source_truncated, true);
});

test("Unicode whitespace matches Rust while BOM and zero-width text stay literal", () => {
  const f = fixture();
  const whitespace = [
    0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004,
    0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000,
  ];
  const literal = [0x1c, 0x180e, 0x200b, 0xfeff];
  for (const code of whitespace) {
    append(f.body, text(` A${String.fromCodePoint(code)}B `));
  }
  for (const code of literal) {
    append(f.body, text(`A${String.fromCodePoint(code)}B`));
  }
  assert.deepEqual(texts(f.capture()), [
    ...whitespace.map(() => "A B"),
    ...literal.map((code) => `A${String.fromCodePoint(code)}B`),
  ]);
});

test("comment, blank text and ancestor visits all consume the finite work budget", () => {
  for (const make of [() => new Node(8, "comment"), () => text(" \t ")]) {
    const f = fixture();
    const section = element("SECTION", { class: "scope" });
    const tail = control("BUTTON", "Unvisited");
    append(section, ...Array.from({ length: 4097 }, make), tail);
    append(f.body, section);
    const result = f.capture({ selector: ".scope" });
    assert.equal(result.visited_nodes, 4096);
    assert.equal(result.source_truncated, true);
    assert.equal(result.controls.length, 0);
    assert.equal(f.calls.includes(tail), false);
  }
  const f = fixture();
  let current = f.body;
  for (let at = 0; at < 4097; at++) {
    const next = element("DIV");
    append(current, next);
    current = next;
  }
  f.doc.fixedRoots = [current];
  const result = f.capture({ selector: ".scope" });
  assert.equal(result.visited_nodes, 4096);
  assert.equal(result.source_truncated, true);
  assert.equal(result.nodes.length, 0);
});

test("display, opacity, visibility overrides, skipped tags and forms are honest", () => {
  const f = fixture();
  const hidden = element("DIV", {}, { visibility: "hidden" });
  const visible = element("SPAN", {}, { visibility: "visible" });
  append(hidden, text("Secret"), append(visible, text("Shown")));
  const collapsed = element("DIV", {}, { visibility: "collapse" });
  append(collapsed, text("Collapsed"));
  const none = element("DIV", {}, { display: "none" });
  append(none, text("Gone"));
  const transparent = element("DIV", {}, { opacity: "0" });
  append(transparent, text("Transparent"));
  const script = element("script");
  append(script, text("Never execute this"));
  const link = control("A", "Link", { href: "/next" });
  append(link, text("Link"));
  const button = control("BUTTON", "Button");
  append(
    f.body,
    hidden,
    collapsed,
    none,
    transparent,
    script,
    link,
    button,
    element("DIV", { "aria-live": "off" }),
  );
  const result = f.capture({ forms_only: true });
  assert.deepEqual(texts(result), ["Shown", "Link"]);
  assert.deepEqual(
    Array.from(result.controls, (row) => row.key),
    [button.record.key],
  );
  assert.equal(
    Array.from(result.nodes).some((row) => row.tag === "script"),
    false,
  );
  assert.equal(Array.from(result.nodes).filter((row) => row.status).length, 0);
  f.doc.fixedRoots = [none, transparent];
  const empty = f.capture({ selector: ".scope" });
  assert.equal(empty.matched_roots, 2);
  assert.equal(empty.nodes.length, 0);
  assert.equal(empty.source_truncated, false);
});

test("style work is once per distinct node per read and is fresh after mutation", () => {
  const f = fixture();
  const section = element("SECTION");
  const button = control("BUTTON", "Live");
  append(button, text("Live"));
  append(section, button);
  append(f.body, section);
  f.doc.fixedRoots = [section, button, section];
  const first = f.capture({ selector: ".overlap" });
  assert.equal(first.controls.length, 1);
  for (const node of [f.html, f.body, section, button]) assert.equal(node.styleReads, 1);
  button.style.visibility = "hidden";
  const second = f.capture({ selector: ".overlap" });
  assert.equal(second.controls.length, 0);
  for (const node of [f.html, f.body, section, button]) assert.equal(node.styleReads, 2);
});

test("URLs use the current actual base without execution, and invalid hrefs are marked", () => {
  const f = fixture();
  for (const [tag, href] of [
    ["A", "next"],
    ["AREA", "http://["],
    ["a", "javascript:void(0)"],
    ["A", null],
    ["DIV", "/not-a-link"],
  ]) {
    append(f.body, element(tag, href === null ? {} : { href }));
  }
  const off = f.capture();
  assert.equal(
    Array.from(off.nodes).some((row) => row.url !== null || row.url_error),
    false,
  );
  const on = f.capture({ include_urls: true });
  assert.equal(on.nodes[1].url, "https://example.test/assets/next");
  assert.equal(on.nodes[2].url_error, true);
  assert.equal(on.nodes[2].url, null);
  assert.equal(on.nodes[3].url, "javascript:void(0)");
  assert.equal(on.nodes[4].url, null);
  assert.equal(on.nodes[4].url_error, false);
  f.doc.base = "https://example.test/changed/";
  assert.equal(f.capture({ include_urls: true }).nodes[1].url, "https://example.test/changed/next");
});

test("empty documents, missing matches and native errors remain explicit", () => {
  const f = fixture();
  assert.equal(f.capture({ selector: ".missing" }).matched_roots, 0);
  assert.throws(() => f.capture({ selector: "[" }), /Invalid snapshot selector/);
  f.body.style.fail = true;
  assert.throws(() => f.capture(), /unsupported native style/);
  f.body.style.fail = false;
  f.html.children.length = 0;
  assert.equal(f.capture().nodes[0].tag, "HTML");
  f.doc.children.length = 0;
  const empty = f.capture();
  assert.equal(empty.matched_roots, 0);
  assert.equal(empty.nodes.length, 0);
});

test("adoption between captures moves records to the actual new document without stale cached nodes", () => {
  const first = fixture();
  const second = fixture();
  const button = control("BUTTON", "Move");
  append(first.body, button);
  assert.equal(first.capture().controls[0].key, button.record.key);
  append(second.body, button);
  assert.equal(button.owner, second.doc);
  assert.equal(first.capture().controls.length, 0);
  assert.equal(second.capture().controls[0].key, button.record.key);
});

test("caller limits lower the caps and never raise them", () => {
  const f = fixture();
  append(f.body, control("BUTTON", "One"), control("BUTTON", "Two"), text("Tail"));
  const keys = (result) => Array.from(result.controls, (row) => row.name);
  const controls = f.capture({ source_max_controls: 1 });
  assert.deepEqual(keys(controls), ["One"]);
  assert.equal(controls.source_truncated, true);
  assert.deepEqual(texts(controls), ["Tail"]);
  // The root's ancestor check visits BODY and HTML before the walk visits BODY again.
  const nodes = f.capture({ source_max_nodes: 3 });
  assert.equal(nodes.visited_nodes, 3);
  assert.equal(nodes.source_truncated, true);
  assert.deepEqual(
    Array.from(nodes.nodes, (row) => row.tag),
    ["BODY"],
  );
  const units = f.capture({ source_max_units: -1 });
  assert.equal(units.source_units, 0);
  assert.equal(units.source_truncated, true);
  assert.deepEqual(keys(units), []);
  assert.deepEqual(texts(units), []);
  append(f.body, ...Array.from({ length: 1023 }, () => control()));
  const raised = f.capture({ source_max_controls: 9999 });
  assert.equal(raised.controls.length, 1024);
  assert.equal(raised.source_truncated, true);
});

test("document metadata longer than its own bound is cut and marked", () => {
  const f = fixture();
  f.doc.caption = "t".repeat(4096);
  const exact = f.capture();
  assert.equal(exact.title.length, 4096);
  assert.equal(exact.source_truncated, false);
  f.doc.caption += "t";
  const excess = f.capture();
  assert.equal(excess.title, exact.title);
  assert.equal(excess.source_truncated, true);
});

test("a control whose record exceeds the remaining units keeps its node without a key", () => {
  const f = fixture();
  const button = control("BUTTON", "n".repeat(1024));
  append(f.body, button);
  const result = f.capture({ source_max_units: 512 });
  assert.equal(result.controls.length, 0);
  assert.equal(result.source_truncated, true);
  assert.deepEqual(
    Array.from(result.nodes, (row) => [row.tag, row.key]),
    [
      ["BODY", null],
      ["BUTTON", null],
    ],
  );
});

test("host pre-admission reserves the control key and its pending node record", () => {
  const keyUnits = 10;
  const bare = fixture();
  append(bare.body, element("BUTTON", { role: "tab" }));
  const f = fixture({ admits: (row, budget) => budget.canAdmitControl(row, keyUnits) });
  append(f.body, control("BUTTON", "Go", { role: "tab" }));
  // On top of the same page without a control: its role, its name, and its key twice, once
  // in the control record and once in the node record that is charged after it.
  const cost = bare.capture().source_units + "button".length + "Go".length + 2 * keyUnits;
  const exact = f.capture({ source_max_units: cost });
  assert.equal(exact.controls.length, 1);
  assert.equal(exact.source_truncated, false);
  const refused = f.capture({ source_max_units: cost - 1 });
  assert.equal(refused.controls.length, 0);
  assert.equal(refused.source_truncated, true);
});

test("hint signals are charged last and dropped without losing their control", () => {
  const f = fixture({
    annotate: (rows) => {
      for (const row of Array.from(rows).slice(0, 2)) row._hint_signals = { data_icon: "gear" };
    },
  });
  append(f.body, control("BUTTON", "One"), control("BUTTON", "Two"), control("BUTTON", "Plain"));
  const hinted = (result) => Array.from(result.controls, (row) => "_hint_signals" in row);
  const all = f.capture();
  assert.deepEqual(hinted(all), [true, true, false]);
  assert.equal(all.source_truncated, false);
  const tight = f.capture({ source_max_units: all.source_units - 1 });
  assert.deepEqual(hinted(tight), [true, false, false]);
  assert.equal(tight.source_units, all.source_units - "gear".length);
  assert.equal(tight.source_truncated, true);
});

test("captured intrinsics and null-prototype result records resist guest edits and toJSON hooks", () => {
  const f = fixture();
  const section = element("SECTION", { class: "scope" });
  const button = control("BUTTON", "Real");
  const link = element("A", { href: "next" });
  append(section, button, link, text(" A   B "));
  append(f.body, section);
  const fail = () => {
    throw new Error("guest override");
  };
  Document.prototype.querySelectorAll = fail;
  NodeList.prototype.item = fail;
  for (const key of [
    "nodeType",
    "nodeValue",
    "firstChild",
    "nextSibling",
    "parentElement",
    "baseURI",
  ])
    Object.defineProperty(Node.prototype, key, { get: fail });
  Object.defineProperty(NodeList.prototype, "length", { get: fail });
  Object.defineProperty(Element.prototype, "tagName", { get: fail });
  Element.prototype.getAttribute = fail;
  CSSStyleDeclaration.prototype.getPropertyValue = fail;
  Object.defineProperty(RealmURL.prototype, "href", { get: fail });
  vm.runInContext(
    `
    Object.prototype.toJSON=Array.prototype.toJSON=String.prototype.toJSON=()=>{throw Error('guest JSON')};
    Object.create=Object.setPrototypeOf=Reflect.apply=()=>{throw Error('guest intrinsic')};
    String.prototype.slice=String.prototype.startsWith=String.prototype.endsWith=String.prototype.toUpperCase=()=>{throw Error('guest string')};
    WeakMap.prototype.get=WeakMap.prototype.set=Set.prototype.has=()=>{throw Error('guest collection')};
    RegExp.prototype.exec=RegExp.prototype[Symbol.replace]=()=>{throw Error('guest regexp')};
    for(const key of ['global','unicode','unicodeSets'])Object.defineProperty(RegExp.prototype,key,{get(){throw Error('guest flags')}});
    getComputedStyle=URL=WeakMap=Set=()=>{throw Error('guest constructor')};
  `,
    context,
  );
  const result = f.capture({ selector: ".scope", include_urls: true });
  assert.deepEqual(texts(result), ["A B"]);
  assert.equal(result.controls[0].key, button.record.key);
  assert.equal(result.nodes[2].url, "https://example.test/assets/next");
  context.observed = result;
  assert.equal(
    JSON.parse(vm.runInContext("JSON.stringify(observed)", context)).controls[0].name,
    "Real",
  );
});

after(async () => {
  const { result } = await post("Profiler.takePreciseCoverage");
  await post("Profiler.stopPreciseCoverage");
  profiler.disconnect();
  const scripts = result.filter((script) => script.url === sourceID);
  assert.equal(scripts.length, 1);
  const ranges = scripts[0].functions.flatMap((fn) => fn.ranges);
  const uncovered = ranges.filter((range) => range.count === 0);
  const report = {
    file: sourceID,
    sourceSha256: createHash("sha256").update(source).digest("hex"),
    source,
    scripts,
    ranges: ranges.length,
    uncovered,
  };
  if (process.env.SNAPSHOT_SHAPE_COVERAGE)
    writeFileSync(process.env.SNAPSHOT_SHAPE_COVERAGE, JSON.stringify(report, null, 2));
  assert.ok(ranges.length > 0);
  assert.deepEqual(uncovered, [], "every emitted shaping-helper range must run");
  console.log(`snapshot_shape.js: ${ranges.length}/${ranges.length} emitted V8 ranges covered`);
});

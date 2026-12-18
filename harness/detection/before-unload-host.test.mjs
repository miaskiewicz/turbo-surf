import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import test from "node:test";
const sourcePath = fileURLToPath(
  new URL("../../rust/crates/turbo-surf-render/src/before_unload.js", import.meta.url),
);
const context = vm.createContext({});
new vm.Script(readFileSync(sourcePath, "utf8"), { filename: sourcePath }).runInContext(context);
const factory = context.__createBeforeUnloadHost;
function fixture() {
  const events = new WeakMap(),
    returned = new WeakMap(),
    observers = [],
    failures = [],
    listeners = [];
  class Event {
    constructor(type = "", init = {}) {
      events.set(this, { type, canceled: false, trusted: false, cancelable: !!init.cancelable });
    }
    initEvent(type, bubbles, cancelable) {
      Object.assign(events.get(this), { type, bubbles, cancelable });
    }
    get defaultPrevented() {
      return events.get(this).canceled;
    }
    preventDefault() {
      const e = events.get(this);
      if (e.cancelable) e.canceled = true;
    }
  }
  class BeforeUnloadEvent extends Event {
    constructor() {
      super();
      returned.set(this, "");
    }
    get returnValue() {
      if (!returned.has(this)) throw TypeError("Illegal invocation");
      return returned.get(this);
    }
    set returnValue(v) {
      if (!returned.has(this)) throw TypeError("Illegal invocation");
      returned.set(this, String(v));
    }
  }
  class Element {
    constructor(tag = "BODY") {
      this.tag = tag;
      this.attribute = null;
    }
    get tagName() {
      return this.tag;
    }
    getAttribute() {
      return this.attribute;
    }
  }
  class Document {
    get body() {
      return this.currentBody;
    }
    createEvent(name) {
      assert.equal(name, "BeforeUnloadEvent");
      return new BeforeUnloadEvent();
    }
  }
  class MutationRecord {
    constructor(target) {
      this.node = target;
    }
    get target() {
      return this.node;
    }
  }
  class MutationObserver {
    constructor(callback) {
      this.callback = callback;
      this.records = [];
      observers.push(this);
    }
    observe(target, options) {
      assert.equal(options.attributeFilter[0], "onbeforeunload");
      this.target = target;
    }
    takeRecords() {
      return this.records.splice(0);
    }
  }
  const realm = { Event, BeforeUnloadEvent, Element, Document, MutationRecord, MutationObserver };
  const document = new Document();
  document.currentBody = new Element();
  realm.document = document;
  let nativeCallback = null,
    slot = null,
    last = null,
    prepare = null;
  Object.defineProperty(realm, "onbeforeunload", {
    configurable: true,
    enumerable: true,
    get() {
      if (this !== realm) throw TypeError("Illegal invocation");
      return nativeCallback;
    },
    set(value) {
      if (this !== realm) throw TypeError("Illegal invocation");
      nativeCallback = typeof value === "function" ? value : null;
      if (slot) {
        if (nativeCallback) slot.fn = nativeCallback;
        else {
          slot.removed = true;
          slot = null;
        }
      } else if (nativeCallback) {
        slot = { fn: nativeCallback };
        listeners.push(slot);
      }
    },
  });
  const host = factory(
    realm,
    (fn) => fn,
    (event) => {
      events.get(event).trusted = true;
    },
    (event) => {
      last = event;
      for (const row of listeners.slice()) {
        if (events.get(event).stop) break;
        if (!row.removed)
          try {
            const result = row.fn.call(realm, event);
            if (result === false) event.preventDefault();
          } catch (e) {
            failures.push(e);
          }
      }
    },
    () => {
      if (prepare) prepare();
    },
  );
  return {
    realm,
    document,
    host,
    events,
    failures,
    last: () => last,
    observers,
    add(fn) {
      listeners.push({ fn });
    },
    change(fn, tag = "BODY") {
      document.currentBody.attribute = fn === null ? null : "source";
      document.currentBody.tag = tag;
      for (const o of observers) o.records.push(new MutationRecord(document.currentBody));
      prepare = () => {
        realm.onbeforeunload = fn;
      };
      realm.onbeforeunload = null;
    },
    clear() {
      nativeCallback = null;
      if (slot) slot.removed = true;
      slot = null;
    },
    setPrepare(fn) {
      prepare = fn;
    },
    generic(event) {
      for (const row of listeners.slice())
        if (!row.removed) {
          const result = row.fn.call(realm, event);
          if (result === false) event.preventDefault();
        }
    },
  };
}
test("native event constructor, brand and handler return strings survive", () => {
  const f = fixture();
  f.realm.onbeforeunload = (e) => {
    assert.equal(f.events.get(e).trusted, true);
    assert.ok(e instanceof f.realm.BeforeUnloadEvent);
    return "stay";
  };
  assert.equal(f.host.fire(), true);
  assert.equal(f.last().returnValue, "stay");
  for (const value of ["", false, 0, {}, null, undefined]) {
    f.realm.onbeforeunload = () => value;
    assert.equal(f.host.fire(), value !== null && value !== undefined);
  }
  f.realm.onbeforeunload = () => Symbol();
  assert.equal(f.host.fire(), false);
  assert.equal(f.failures.length, 1);
});
test("native stable handler slot keeps order across attribute writes", () => {
  const f = fixture(),
    seen = [];
  f.change(() => {
    seen.push("attribute");
    return "";
  });
  f.add((e) => {
    seen.push("later");
    f.events.get(e).stop = true;
  });
  assert.equal(f.host.fire(), true);
  assert.deepEqual(seen, ["attribute", "later"]);
  seen.length = 0;
  f.change(() => {
    seen.push("updated");
    return null;
  });
  assert.equal(f.host.fire(), false);
  assert.deepEqual(seen, ["updated", "later"]);
});
test("property override/removal and attribute removal do not replay", () => {
  const f = fixture();
  f.change(() => "attr");
  f.realm.onbeforeunload = () => null;
  assert.equal(f.host.fire(), false);
  f.realm.onbeforeunload = null;
  assert.equal(f.realm.onbeforeunload, null);
  assert.equal(f.host.fire(), false);
  f.change(null);
  assert.equal(f.host.fire(), false);
  f.change(() => "frameset", "FRAMESET");
  assert.equal(f.host.fire(), true);
  f.change(() => "not body", "DIV");
  assert.equal(f.host.fire(), false);
});
test("receiver brand and native clear reset stale callbacks", () => {
  const f = fixture(),
    slot = Object.getOwnPropertyDescriptor(f.realm, "onbeforeunload");
  assert.throws(() => slot.get.call({}), /Illegal/);
  assert.throws(() => slot.set.call({}, null), /Illegal/);
  assert.throws(() => slot.get.call(null), /Illegal/);
  assert.throws(() => slot.set.call(undefined, null), /Illegal/);
  const fn = () => "stay";
  f.realm.onbeforeunload = fn;
  assert.equal(f.realm.onbeforeunload, fn);
  f.clear();
  f.host.reset();
  assert.equal(f.realm.onbeforeunload, null);
  assert.equal(f.host.fire(), false);
  f.realm.onbeforeunload = () => "new";
  f.host.reset();
  assert.equal(f.host.fire(), true);
});
test("read compiles once, CSP null result clears pending and absent body stays safe", () => {
  const f = fixture();
  f.change(() => "compiled");
  assert.equal(typeof f.realm.onbeforeunload, "function");
  assert.equal(f.host.fire(), true);
  f.change(() => "blocked");
  f.setPrepare(() => {
    f.realm.onbeforeunload = null;
  });
  assert.equal(f.host.fire(), false);
  f.change(() => "missing");
  f.document.currentBody = null;
  assert.equal(f.realm.onbeforeunload, null);
  assert.equal(f.host.fire(), false);
});
test("returnValue and generic native handler semantics stay distinct", () => {
  const f = fixture();
  f.realm.onbeforeunload = (e) => {
    e.returnValue = "saved";
    return "next";
  };
  assert.equal(f.host.fire(), true);
  assert.equal(f.last().returnValue, "saved");
  f.realm.onbeforeunload = (e) => {
    e.preventDefault();
  };
  assert.equal(f.host.fire(), true);
  f.change(() => "pending");
  let nested = false;
  f.setPrepare(() => {
    if (!nested) {
      nested = true;
      f.realm.onbeforeunload;
    }
    f.realm.onbeforeunload = () => null;
  });
  assert.equal(f.host.fire(), false);
  // Unit adapter delivers a generic event through the same captured native slot.
  const generic = new f.realm.Event("beforeunload");
  generic.initEvent("beforeunload", false, true);
  // Capture callback via the producer slot adapter before the host accessor wraps it.
  f.realm.onbeforeunload = () => false;
  // A native generic event cannot pass the BeforeUnloadEvent returnValue brand.
  // Trigger through test-only dispatch stored by invoking the current wrapped slot below.
  f.generic(generic);
  assert.equal(generic.defaultPrevented, true);
  for (const observer of f.observers) observer.callback([]);
});

test("installer captures body compiler and syncs each real stream call", () => {
  const path = fileURLToPath(
    new URL("../../rust/crates/turbo-surf-render/src/before_unload_install.js", import.meta.url),
  );
  const calls = [];
  let allowed = true,
    other = false,
    prepare;
  class Target {
    addEventListener(...args) {
      calls.push(["add", this, ...args]);
    }
    removeEventListener(...args) {
      calls.push(["remove", this, ...args]);
    }
  }
  class Document {
    open() {
      calls.push("open");
      return other ? "other" : this;
    }
    write() {
      calls.push("write");
    }
    writeln() {
      calls.push("writeln");
    }
  }
  const fire = () => true,
    reset = () => {};
  const ops = {
    op_event_trust(...args) {
      calls.push(args);
    },
    op_dispatch_host_event(...args) {
      calls.push(args);
    },
    op_set_host_capabilities(v) {
      assert.equal(v.beforeUnload, fire);
      assert.equal(v.resetBeforeUnload, reset);
    },
    op_before_unload_document_allowed() {
      return allowed;
    },
    op_before_unload_reset() {
      calls.push("reset");
    },
  };
  const c = vm.createContext({
    EventTarget: Target,
    Document,
    ops,
    __G: { makeNativeFunction: (fn) => fn },
    __createBeforeUnloadHost(realm, make, trust, dispatch, p) {
      trust("event");
      dispatch("event", "window");
      prepare = p;
      return { fire, reset, initialize() {} };
    },
  });
  new vm.Script(readFileSync(path, "utf8"), { filename: path }).runInContext(c);
  assert.deepEqual(calls.splice(0), [
    ["event", -1],
    ["event", "window"],
  ]);
  prepare({});
  const a = calls.shift(),
    b = calls.shift();
  assert.equal(a[0], "add");
  assert.equal(b[0], "remove");
  assert.equal(a[3], b[3]);
  a[3]();
  const d = new Document();
  assert.equal(d.open(), d);
  d.write();
  d.writeln();
  assert.deepEqual(calls.splice(0), ["open", "reset", "write", "reset", "writeln", "reset"]);
  other = true;
  assert.equal(d.open(), "other");
  assert.deepEqual(calls.splice(0), ["open"]);
  allowed = false;
  assert.equal(d.open(), d);
  assert.equal(d.write(), undefined);
  assert.equal(d.writeln(), undefined);
  assert.deepEqual(calls, []);
});

test("host initializes parser-owned attributes before guest listeners without compiling", () => {
  const f = fixture();
  f.host.initialize();
  f.document.currentBody.attribute = "source";
  f.setPrepare(() => {
    f.realm.onbeforeunload = () => "initial";
  });
  f.host.initialize();
  f.add((e) => {
    f.events.get(e).stop = true;
  });
  assert.equal(f.host.fire(), true);
  f.host.initialize();
  assert.equal(f.host.fire(), true);
  f.clear();
  f.document.currentBody = null;
  f.host.initialize();
  assert.equal(f.host.fire(), false);
});

test("host returnValue brand rejects symbols and preserves legacy native events", () => {
  const f = fixture();
  f.realm.onbeforeunload = (e) => {
    assert.throws(() => {
      e.returnValue = Symbol();
    }, /Symbol/);
    e.returnValue = "saved";
  };
  assert.equal(f.host.fire(), true);
  const legacy = f.document.createEvent("BeforeUnloadEvent");
  legacy.returnValue = "legacy";
  assert.equal(legacy.returnValue, "legacy");
  const getter = Object.getOwnPropertyDescriptor(
    f.realm.BeforeUnloadEvent.prototype,
    "returnValue",
  ).get;
  assert.throws(() => getter.call({}), /Illegal/);
  const object = {
    handleEvent() {
      throw Error("not callable");
    },
  };
  f.realm.onbeforeunload = object;
  assert.equal(f.realm.onbeforeunload, object);
  assert.equal(f.host.fire(), false);
});

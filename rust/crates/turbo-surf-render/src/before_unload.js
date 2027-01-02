// Keep the producer's native Event, handler slot, body aliases and stream reset.
function __createBeforeUnloadHost(realm, make, trust, dispatch, prepareInline) {
  "use strict";
  const descriptor = Object.getOwnPropertyDescriptor;
  const apply = Reflect.apply;
  const nativeHandler = descriptor(realm, "onbeforeunload");
  const EventCtor = realm.Event;
  const beforePrototype = realm.BeforeUnloadEvent.prototype;
  const setPrototype = Object.setPrototypeOf;
  const define = Object.defineProperty;
  const Weak = WeakMap,
    weakGet = WeakMap.prototype.get,
    weakSet = WeakMap.prototype.set;
  const hostEvents = new Weak();
  const prevent = realm.Event.prototype.preventDefault;
  const canceled = descriptor(realm.Event.prototype, "defaultPrevented").get;
  const returned = descriptor(realm.BeforeUnloadEvent.prototype, "returnValue");
  const bodyGet = descriptor(realm.Document.prototype, "body").get;
  const tagGet = descriptor(realm.Element.prototype, "tagName").get;
  const getAttribute = realm.Element.prototype.getAttribute;
  const targetGet = descriptor(realm.MutationRecord.prototype, "target").get;
  const document = realm.document;
  const Observer = realm.MutationObserver;
  const take = Observer.prototype.takeRecords;
  const text = String;
  const Failure = TypeError;
  const privateState = (event) => apply(weakGet, hostEvents, [event]);
  // Ordinary legacy events retain the producer's brand and behavior. Trusted host
  // events avoid producer legacy WeakMap methods that guest code can overwrite.
  const readReturn = make(
    function () {
      const state = privateState(this);
      return state ? state.value : apply(returned.get, this, []);
    },
    "get returnValue",
    0,
  );
  const writeReturn = make(
    function (value) {
      const state = privateState(this);
      if (!state) return apply(returned.set, this, [value]);
      if (typeof value === "symbol") throw new Failure("Cannot convert a Symbol to a string");
      state.value = text(value);
    },
    "set returnValue",
    1,
  );
  define(beforePrototype, "returnValue", {
    get: readReturn,
    set: writeReturn,
    enumerable: returned.enumerable,
    configurable: returned.configurable,
  });
  let callback = null,
    pendingInline = false,
    refreshing = false;
  // The native setter called by record_set_phase runs after the tree mutation.
  // Its mutation record lets us distinguish it from a later property assignment.
  const observer = new Observer(() => {});
  apply(Observer.prototype.observe, observer, [
    document,
    {
      __proto__: null,
      attributes: true,
      subtree: true,
      attributeFilter: ["onbeforeunload"],
    },
  ]);
  const changedBody = () => {
    const records = apply(take, observer, []);
    let body = null;
    for (let at = 0; at < records.length; at++) {
      const target = apply(targetGet, records[at], []);
      const tag = apply(tagGet, target, []);
      if (tag === "BODY" || tag === "FRAMESET") body = target;
    }
    return body;
  };
  const sync = () => {
    if (apply(nativeHandler.get, realm, []) !== listener) {
      callback = null;
      pendingInline = false;
    }
  };
  const refresh = () => {
    if (!pendingInline || refreshing) return;
    const body = apply(bodyGet, document, []);
    if (!body) return;
    refreshing = true;
    try {
      prepareInline(body);
    } finally {
      refreshing = false;
    }
  };
  const listener = make(
    function (event) {
      refresh();
      const fn = callback;
      if (typeof fn !== "function") return;
      const value = apply(fn, this, [event]);
      if (value === null || value === undefined) return;
      if (typeof value === "symbol") throw new Failure("Cannot convert a Symbol to a string");
      const converted = text(value);
      let old;
      try {
        old = apply(readReturn, event, []);
      } catch {
        return value;
      } // A generic Event keeps the native handler rules.
      apply(prevent, event, []);
      if (old === "") apply(writeReturn, event, [converted]);
    },
    "onbeforeunload",
    1,
  );
  Object.defineProperty(realm, "onbeforeunload", {
    get: make(
      function () {
        apply(nativeHandler.get, this, []); // Native Window receiver check.
        sync();
        refresh();
        return callback;
      },
      "get onbeforeunload",
      0,
    ),
    set: make(
      function (value) {
        apply(nativeHandler.get, this, []);
        const body = changedBody();
        if (body && !refreshing) {
          callback = null;
          pendingInline = apply(getAttribute, body, ["onbeforeunload"]) !== null;
        } else {
          callback =
            value !== null && (typeof value === "function" || typeof value === "object")
              ? value
              : null;
          pendingInline = false;
        }
        apply(nativeHandler.set, realm, [pendingInline || callback ? listener : null]);
      },
      "set onbeforeunload",
      1,
    ),
    enumerable: nativeHandler.enumerable,
    configurable: nativeHandler.configurable,
  });
  return {
    __proto__: null,
    fire() {
      sync();
      refresh();
      const event = new EventCtor("beforeunload", { __proto__: null, cancelable: true });
      setPrototype(event, beforePrototype);
      const state = { __proto__: null, value: "" };
      apply(weakSet, hostEvents, [event, state]);
      trust(event);
      dispatch(event, realm);
      return apply(canceled, event, []) || state.value !== "";
    },
    reset() {
      sync();
    },
    initialize() {
      sync();
      const body = apply(bodyGet, document, []);
      if (!callback && body && apply(getAttribute, body, ["onbeforeunload"]) !== null) {
        pendingInline = true;
        apply(nativeHandler.set, realm, [listener]);
      }
    },
  };
}

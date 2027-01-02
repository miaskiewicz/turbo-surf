// Host-only fixed storage bridge. Install before authored page code.
(() => {
  const owner = globalThis;
  if (ops.op_storage_bridge_ready(owner, false)) return;
  const apply = Reflect.apply,
    ownKeys = Reflect.ownKeys;
  const descriptor = Object.getOwnPropertyDescriptor,
    prototype = Object.getPrototypeOf,
    hasOwn = Object.hasOwn;
  const define = Object.defineProperty,
    setPrototype = Object.setPrototypeOf;
  const parse = JSON.parse,
    stringify = JSON.stringify,
    isArray = Array.isArray;
  const finite = Number.isFinite,
    abs = Math.abs,
    charCode = String.prototype.charCodeAt;
  const objectPrototype = Object.prototype,
    arrayPrototype = Array.prototype;
  const PromiseType = Promise,
    ErrorType = Error;
  const seen = new WeakSet(),
    seenHas = WeakSet.prototype.has;
  const seenAdd = WeakSet.prototype.add,
    seenDelete = WeakSet.prototype.delete;
  const tagTransaction = __G.tagStorageBridgeTransaction;
  const factory = indexedDB,
    open = IDBFactory.prototype.open;
  const transaction = IDBDatabase.prototype.transaction,
    close = IDBDatabase.prototype.close;
  const objectStore = IDBTransaction.prototype.objectStore,
    abort = IDBTransaction.prototype.abort;
  const getKey = IDBObjectStore.prototype.getKey;
  const get = IDBObjectStore.prototype.get,
    put = IDBObjectStore.prototype.put,
    clear = IDBObjectStore.prototype.clear;
  const requestResult = descriptor(IDBRequest.prototype, "result").get;
  const requestError = descriptor(IDBRequest.prototype, "error").get;
  const requestTransaction = descriptor(IDBRequest.prototype, "transaction").get;
  const transactionError = descriptor(IDBTransaction.prototype, "error").get;
  const exceptionName = descriptor(DOMException.prototype, "name").get;
  const exceptionMessage = descriptor(DOMException.prototype, "message").get;
  const add = EventTarget.prototype.addEventListener,
    remove = EventTarget.prototype.removeEventListener;
  let pending = null;
  const append = (array, value) =>
    define(array, array.length, { __proto__: null, value, writable: true, configurable: true });
  const call = (fn, receiver, args) => apply(fn, receiver, args);
  const fail = (message) => {
    throw new ErrorType(message);
  };
  function text(value) {
    for (let i = 0; i < value.length; i++) {
      const unit = call(charCode, value, [i]);
      if (unit >= 0xd800 && unit <= 0xdbff) {
        const next = call(charCode, value, [++i]);
        if (!(next >= 0xdc00 && next <= 0xdfff))
          fail("IndexedDB JSON contains an isolated UTF-16 surrogate");
      } else if (unit >= 0xdc00 && unit <= 0xdfff)
        fail("IndexedDB JSON contains an isolated UTF-16 surrogate");
    }
    return stringify(value);
  }
  function data(value, key) {
    const item = descriptor(value, key);
    if (!item || !hasOwn(item, "value"))
      fail("IndexedDB JSON contains an accessor or sparse array");
    return item.value;
  }
  function encode(value, key, state, depth = 0) {
    if (++state.nodes > 4096 || depth > 32) fail("IndexedDB JSON exceeds depth/node limits");
    if (typeof value === "string") return text(value);
    if (typeof value === "number") {
      if (!finite(value) || abs(value) > 9007199254740991)
        fail("IndexedDB JSON number is outside the safe finite range");
      return stringify(value);
    }
    if (!key && (value === null || typeof value === "boolean")) return stringify(value);
    if (!ops.op_storage_data_object(value))
      fail("Stored IndexedDB value is outside the supported JSON subset");
    if (call(seenHas, seen, [value])) fail("Stored IndexedDB JSON contains a cycle");
    call(seenAdd, seen, [value]);
    try {
      return composite(value, key, state, depth);
    } finally {
      call(seenDelete, seen, [value]);
    }
  }
  function composite(value, key, state, depth) {
    const array = isArray(value),
      parent = prototype(value);
    if (!array && (key || (parent !== null && parent !== objectPrototype)))
      fail("Stored IndexedDB value is not a plain JSON object");
    if (array && parent !== null && parent !== arrayPrototype)
      fail("Stored IndexedDB array has an unsupported prototype");
    const keys = ownKeys(value);
    return array
      ? encodeArray(value, keys, key, state, depth)
      : encodeObject(value, keys, state, depth);
  }
  function encodeArray(value, keys, key, state, depth) {
    let result = "[";
    const length = data(value, "length");
    if (length > 4096 || keys.length !== length + 1)
      fail("Stored IndexedDB array is sparse or has extra properties");
    for (let i = 0; i < length; i++)
      result += (i ? "," : "") + encode(data(value, i), key, state, depth + 1);

    return result + "]";
  }
  function encodeObject(value, keys, state, depth) {
    let result = "{";
    for (let i = 0; i < keys.length; i++) {
      const name = keys[i];
      if (typeof name !== "string") fail("Stored IndexedDB JSON contains a symbol property");
      const item = descriptor(value, name);
      if (!item.enumerable) fail("Stored IndexedDB JSON contains a non-enumerable property");
      result +=
        (i ? "," : "") + text(name) + ":" + encode(data(value, name), false, state, depth + 1);
    }
    return result + "}";
  }

  function errorText(error) {
    try {
      return call(exceptionName, error, []) + ": " + call(exceptionMessage, error, []);
    } catch {
      const message =
        error !== null && typeof error === "object" ? descriptor(error, "message") : null;
      return message && hasOwn(message, "value") && typeof message.value === "string"
        ? message.value
        : "IndexedDB storage operation failed";
    }
  }
  const errorOutput = (error) => '{"storage_error":' + text(errorText(error)) + "}";
  function listen(state, target, type, callback) {
    call(add, target, [type, callback]);
    append(state.listeners, [target, type, callback]);
  }
  function unlisten(state) {
    for (let i = 0; i < state.listeners.length; i++) {
      const item = state.listeners[i];
      call(remove, item[0], [item[1], item[2]]);
    }
    state.listeners.length = 0;
  }
  function closeOwned(state) {
    if (state.db) {
      try {
        call(close, state.db, []);
      } catch {}
      state.db = null;
    }
  }
  function finish(state, output) {
    if (state.finished) return;
    state.finished = true;
    if (!state.opening) unlisten(state);
    closeOwned(state);
    if (pending === state) pending = null;
    state.resolve(output);
  }
  function reject(state, error) {
    finish(state, errorOutput(error));
  }
  function cancel() {
    const state = pending;
    if (!state) return;
    state.cancelled = true;
    if (state.tx) {
      try {
        call(abort, state.tx, []);
      } catch {}
    }
    reject(
      state,
      new ErrorType("Storage operation canceled; an already completed commit cannot be undone"),
    );
  }
  function response(state, request) {
    const value = call(requestResult, request, []);
    let result =
      '{"origin":' +
      text(state.origin) +
      ',"database":' +
      text(state.command.database) +
      ',"store":' +
      text(state.command.store);
    if (state.command.op === "indexeddb_get") {
      if (typeof state.found !== "boolean") fail("IndexedDB key existence result is not ready");
      result += ',"found":' + (state.found ? "true" : "false");
      if (state.found) result += ',"value":' + encode(value, false, { __proto__: null, nodes: 0 });
    } else {
      result += ',"committed":true';
      if (state.command.op === "indexeddb_set")
        result += ',"key":' + encode(value, true, { __proto__: null, nodes: 0 });
    }
    return ops.op_storage_output(result + "}", state.command.max_bytes);
  }
  function readRequest(state, store) {
    // Same-transaction request FIFO delivers existence before the value result.
    const keyRequest = call(getKey, store, [state.command.key]);
    listen(state, keyRequest, "success", () => {
      state.found = call(requestResult, keyRequest, []) !== undefined;
    });
    listen(state, keyRequest, "error", () => {
      state.failure = call(requestError, keyRequest, []);
    });
    return call(get, store, [state.command.key]);
  }
  function startTransaction(state) {
    try {
      state.tx = call(transaction, state.db, [
        state.command.store,
        state.command.op === "indexeddb_get" ? "readonly" : "readwrite",
      ]);
      tagTransaction(state.tx, state.token);
      listen(state, state.tx, "complete", () => finish(state, state.output));
      listen(state, state.tx, "abort", () =>
        reject(
          state,
          state.failure ||
            call(transactionError, state.tx, []) ||
            new ErrorType("IndexedDB transaction aborted"),
        ),
      );
      const store = call(objectStore, state.tx, [state.command.store]);
      let request;
      if (state.command.op === "indexeddb_get") request = readRequest(state, store);
      else if (state.command.op === "indexeddb_clear") request = call(clear, store, []);
      else
        request = call(
          put,
          store,
          "key" in state.command ? [state.command.value, state.command.key] : [state.command.value],
        );
      listen(state, request, "success", () => {
        try {
          state.output = response(state, request);
        } catch (error) {
          state.failure = error;
          try {
            call(abort, state.tx, []);
          } catch {
            reject(state, error);
          }
        }
      });
      listen(state, request, "error", () => {
        state.failure = call(requestError, request, []);
      });
    } catch (error) {
      if (state.tx) {
        state.failure = error;
        try {
          call(abort, state.tx, []);
          return;
        } catch {}
      }
      reject(state, error);
    }
  }
  function indexed(command, token) {
    if (pending) fail("Another storage operation is pending");
    return new PromiseType((resolve) => {
      const state = {
        __proto__: null,
        command,
        token,
        resolve,
        listeners: [],
        opening: true,
        finished: false,
        cancelled: false,
        db: null,
        tx: null,
        failure: null,
        output: null,
        found: null,
      };
      pending = state;
      try {
        state.origin = ops.op_storage_origin(owner);
        const request = call(open, factory, [command.database]);
        listen(state, request, "upgradeneeded", () => {
          state.failure = new ErrorType(
            "IndexedDB database does not exist; schema creation is unsupported",
          );
          const tx = call(requestTransaction, request, []);
          if (tx) call(abort, tx, []);
        });
        listen(state, request, "error", () => {
          state.opening = false;
          if (state.finished) unlisten(state);
          else reject(state, state.failure || call(requestError, request, []));
        });
        listen(state, request, "success", () => {
          state.opening = false;
          state.db = call(requestResult, request, []);
          if (state.cancelled) {
            unlisten(state);
            closeOwned(state);
            return;
          }
          startTransaction(state);
        });
      } catch (error) {
        state.opening = false;
        reject(state, error);
      }
    });
  }
  __G.storageBridge = (source, token) => {
    try {
      const command = parse(source, (_key, value) =>
        value !== null && typeof value === "object" ? setPrototype(value, null) : value,
      );
      if (
        command.op === "storage_get" ||
        command.op === "storage_set" ||
        command.op === "storage_clear" ||
        command.op === "storage_export" ||
        command.op === "storage_import"
      )
        return ops.op_storage_host(owner, source, token);
      return indexed(command, token);
    } catch (error) {
      return errorOutput(error);
    }
  };
  __G.cancelStorageBridge = cancel;
  ops.op_storage_bridge_ready(owner, true);
})();

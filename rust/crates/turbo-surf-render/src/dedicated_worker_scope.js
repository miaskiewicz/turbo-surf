(hostCore, id, workerURL, workerName, moduleWorker) => {
  "use strict";
  const apply = Reflect.apply,
    define = Object.defineProperty;
  const keys = Reflect.ownKeys,
    descriptor = Object.getOwnPropertyDescriptor;
  const create = Object.create,
    freeze = Object.freeze,
    NativeFunction = Function,
    StringValue = String,
    setPrototype = Object.setPrototypeOf;
  const parse = JSON.parse,
    stringify = JSON.stringify;
  const PromiseType = Promise,
    TypeErrorType = TypeError,
    BytesType = Uint8Array;
  const hostOps = hostCore.ops;
  const errors = Object.assign(create(null), {
    Error,
    TypeError,
    RangeError,
    SyntaxError,
    ReferenceError,
    URIError,
    EvalError,
  });
  const error = (value) => {
    const kind = hostOps.op_worker_foreign_error(globalThis, value);
    if (!kind) return value;
    try {
      const message = StringValue(value.message);
      const Constructor = errors[kind];
      return Constructor
        ? new Constructor(message)
        : new DOMException(message, StringValue(value.name));
    } catch {
      return new TypeErrorType("Worker host operation failed");
    }
  };
  // Deno's declared op table contains functions; missing names stay undefined.
  const ops = create(null);
  for (const name of keys(hostOps)) {
    const operation = hostOps[name];
    ops[name] = (...args) => {
      try {
        return apply(operation, hostOps, args);
      } catch (value) {
        throw error(value);
      }
    };
  }
  const callHost = (name, args) => ops.op_worker_host(id, name, args);
  if (!ops.op_shared_memory_allowed()) delete globalThis.SharedArrayBuffer;
  let closed = false;
  const timers = new Set();
  const reportError = (value) => event.reportException(value);
  const invoke = (callback) => {
    try {
      callback();
    } catch (value) {
      reportError(value);
    }
  };
  const addTimer = (repeat, callback, delay = 0, args) => {
    if (closed) return 0;
    if (typeof callback !== "function") callback = NativeFunction(String(callback));
    const handle = callHost("timer", [
      () => {
        if (!closed) invoke(() => apply(callback, globalThis, args));
      },
      +delay,
      repeat,
    ]);
    timers.add(handle);
    return handle;
  };
  globalThis.setTimeout = (callback, delay, ...args) => addTimer(false, callback, delay, args);
  globalThis.setInterval = (callback, delay, ...args) => addTimer(true, callback, delay, args);
  globalThis.clearTimeout = globalThis.clearInterval = (handle) => {
    timers.delete(handle);
    callHost("clear", [handle]);
  };
  globalThis.queueMicrotask = (callback) => {
    if (typeof callback !== "function") throw new TypeErrorType("A callback is required");
    PromiseType.resolve().then(() => {
      if (!closed) invoke(callback);
    });
  };
  // Capture this realm's intrinsics before a worker can change its prototypes.
  const primordial = create(null);
  const capitalize = (name) => name[0].toUpperCase() + name.slice(1);
  const capture = (prefix, target, prototype) => {
    for (const key of keys(target)) {
      const suffix =
        typeof key === "symbol" ? "Symbol" + capitalize(key.description.slice(7)) : capitalize(key);
      const entry = descriptor(target, key);
      if (entry.get)
        primordial[prefix + "Get" + suffix] = (receiver) => apply(entry.get, receiver, []);
      if (!("value" in entry)) continue;
      primordial[prefix + suffix] =
        typeof entry.value !== "function"
          ? entry.value
          : prototype
            ? (receiver, ...args) => apply(entry.value, receiver, args)
            : (...args) => apply(entry.value, target, args);
    }
  };
  for (const name of [
    "Object",
    "Function",
    "Array",
    "ArrayBuffer",
    "SharedArrayBuffer",
    "DataView",
    "Boolean",
    "Number",
    "BigInt",
    "String",
    "Symbol",
    "Date",
    "RegExp",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "WeakRef",
    "FinalizationRegistry",
    "Promise",
    "Error",
    "TypeError",
    "RangeError",
    "AggregateError",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
    "Math",
    "JSON",
    "Reflect",
  ]) {
    const value = globalThis[name];
    if (value === undefined) continue;
    primordial[name] = value;
    capture(name, value, false);
    if (value.prototype) {
      primordial[name + "Prototype"] = value.prototype;
      capture(name + "Prototype", value.prototype, true);
    }
  }
  primordial.TypedArray = Object.getPrototypeOf(Uint8Array);
  primordial.TypedArrayPrototype = primordial.TypedArray.prototype;
  capture("TypedArrayPrototype", primordial.TypedArrayPrototype, true);
  primordial.ArrayIteratorPrototype = Object.getPrototypeOf([][Symbol.iterator]());
  primordial.AsyncGeneratorPrototype = Object.getPrototypeOf(
    Object.getPrototypeOf((async function* () {})()),
  );
  primordial.indirectEval = eval;
  primordial.queueMicrotask = queueMicrotask;
  for (const name of [
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "WeakRef",
    "FinalizationRegistry",
    "RegExp",
  ]) {
    const Base = primordial[name];
    const Safe = class extends Base {};
    Object.defineProperties(Safe.prototype, Object.getOwnPropertyDescriptors(Base.prototype));
    freeze(Safe.prototype);
    primordial["Safe" + name] = Safe;
  }
  const safeIterator = (source) =>
    class {
      #iterator;
      #next;
      constructor(value) {
        this.#iterator = source(value);
        this.#next = this.#iterator.next;
      }
      next() {
        return apply(this.#next, this.#iterator, []);
      }
      [Symbol.iterator]() {
        return this;
      }
    };
  const arrayValues = Array.prototype.values,
    setValues = Set.prototype.values;
  primordial.SafeArrayIterator = safeIterator((value) => apply(arrayValues, value, []));
  primordial.SafeSetIterator = safeIterator((value) => apply(setValues, value, []));
  primordial.SafePromiseAll = (values) => PromiseType.all(values);
  // Deno registers platform resources eagerly; Surf native clone owns delivery.
  const modules = new Map(),
    cloneResources = new Map(),
    transferableResources = new Map();
  const core = Object.assign(create(null), hostCore, {
    ops,
    destructureError(value) {
      return parse(ops.op_worker_error_details(value));
    },
    encode(value) {
      return new BytesType(hostCore.encode(value));
    },
    hostObjectBrand: Symbol("Worker platform object"),
    registerCloneableResource(name, factory) {
      cloneResources.set(name, factory);
    },
    registerTransferableResource(name, factory) {
      transferableResources.set(name, factory);
    },
    reportUnhandledException(value) {
      callHost("error", [core.destructureError(value).exceptionMessage]);
    },
    loadExtScript(specifier) {
      if (modules.has(specifier)) return modules.get(specifier);
      const result = ops.op_worker_platform(globalThis, specifier)(bootstrap);
      modules.set(specifier, result);
      return result;
    },
  });
  const bootstrap = { core, primordials: freeze(primordial), internals: create(null) };
  const event = core.loadExtScript("ext:deno_web/02_event.js");
  const { DOMException } = core.loadExtScript("ext:deno_web/01_dom_exception.js");
  for (const key of ["Event", "EventTarget", "MessageEvent", "ErrorEvent", "PromiseRejectionEvent"])
    globalThis[key] = event[key];
  globalThis.DOMException = DOMException;
  class WorkerGlobalScope extends EventTarget {
    constructor() {
      throw new TypeErrorType("Illegal constructor");
    }
  }
  class DedicatedWorkerGlobalScope extends WorkerGlobalScope {}
  define(WorkerGlobalScope.prototype, Symbol.toStringTag, {
    value: "WorkerGlobalScope",
    configurable: true,
  });
  define(DedicatedWorkerGlobalScope.prototype, Symbol.toStringTag, {
    value: "DedicatedWorkerGlobalScope",
    configurable: true,
  });
  Object.setPrototypeOf(globalThis, DedicatedWorkerGlobalScope.prototype);
  for (const name of ["addEventListener", "removeEventListener", "dispatchEvent"])
    globalThis[name] = (...args) => apply(EventTarget.prototype[name], globalThis, args);
  const webidl = core.loadExtScript("ext:deno_webidl/00_webidl.js");
  globalThis[webidl.brand] = webidl.brand;
  event.setEventTargetData(globalThis);
  // Deno's host hook routes internal exception events without exposing a trusted dispatcher.
  event.saveGlobalThisReference({
    dispatchEvent(failure) {
      event.setIsTrusted(failure, true);
      return apply(EventTarget.prototype.dispatchEvent, globalThis, [failure]);
    },
  });
  globalThis.WorkerGlobalScope = WorkerGlobalScope;
  globalThis.DedicatedWorkerGlobalScope = DedicatedWorkerGlobalScope;
  define(globalThis, "self", { get: () => globalThis, configurable: true, enumerable: true });
  define(globalThis, "name", { get: () => workerName, configurable: true, enumerable: true });
  for (const name of ["message", "messageerror", "unhandledrejection", "rejectionhandled"])
    event.defineEventHandler(globalThis, name);
  let errorHandler = null;
  define(globalThis, "onerror", {
    get: () => errorHandler,
    set(value) {
      errorHandler = typeof value === "function" ? value : null;
    },
    enumerable: true,
    configurable: true,
  });
  addEventListener("error", (failure) => {
    if (
      errorHandler &&
      apply(errorHandler, globalThis, [
        failure.message,
        failure.filename,
        failure.lineno,
        failure.colno,
        failure.error,
      ]) === true
    )
      failure.preventDefault();
  });
  const dispatch = EventTarget.prototype.dispatchEvent;
  const transferList = (options) => {
    if (options == null) return undefined;
    if (typeof options[Symbol.iterator] === "function") return Array.from(options);
    const transfer = options.transfer;
    return transfer === undefined ? undefined : Array.from(transfer);
  };
  globalThis.postMessage = function postMessage(value, options) {
    if (!arguments.length) throw new TypeErrorType("A message is required");
    if (ops.op_worker_post(id, value, transferList(options), true)) callHost("outgoing", []);
  };
  globalThis.close = () => {
    if (closed) return;
    closed = true;
    callHost("closed", []);
    for (const handle of timers) callHost("clear", [handle]);
    timers.clear();
  };
  globalThis.importScripts = (...urls) => {
    if (moduleWorker) throw new TypeErrorType("Module scripts do not support importScripts()");
    for (const url of urls) {
      const response = ops.op_fetch_sync(
        new URL(String(url), workerURL).href,
        stringify({
          ...fetchOptions(),
          mode: "no-cors",
          credentials: "same-origin",
          destination: "script",
        }),
      );
      if (!response.ok || !ops.op_worker_script_type(response.content_type))
        throw new DOMException(
          "The script could not be loaded: " +
            stringify({
              status: response.status,
              url: response.final_url,
              policy: response.policy_blocked,
              host: response.host_policy_blocked,
            }),
          "NetworkError",
        );
      ops.op_worker_classic(id, response.body, response.final_url);
    }
  };
  // Older bindings need the Deno codec fallback.
  if (
    typeof globalThis.TextEncoder === "undefined" ||
    typeof globalThis.TextDecoder === "undefined"
  ) {
    const encoding = core.loadExtScript("ext:deno_web/08_text_encoding.js");
    if (typeof globalThis.TextEncoder === "undefined")
      globalThis.TextEncoder = encoding.TextEncoder;
    if (typeof globalThis.TextDecoder === "undefined")
      globalThis.TextDecoder = encoding.TextDecoder;
  }
  const portStates = new WeakMap();
  class MessagePort extends EventTarget {
    constructor() {
      throw new TypeErrorType("Illegal constructor");
    }
    postMessage(value, options) {
      if (!portStates.has(this)) throw new TypeErrorType("Illegal invocation");
      if (!arguments.length) throw new TypeErrorType("A message is required");
      ops.op_port_post_message(this, value, transferList(options), false, true);
    }
    start() {
      ops.op_port_start(this);
    }
    close() {
      ops.op_port_close(this);
    }
  }
  const makePort = () => {
    const port = new EventTarget();
    setPrototype(port, MessagePort.prototype);
    portStates.set(port, create(null));
    return port;
  };
  for (const kind of ["message", "messageerror"]) {
    define(MessagePort.prototype, "on" + kind, {
      get() {
        if (!portStates.has(this)) throw new TypeErrorType("Illegal invocation");
        return portStates.get(this)[kind]?.handler ?? null;
      },
      set(value) {
        const state = portStates.get(this);
        if (!state) throw new TypeErrorType("Illegal invocation");
        if (state[kind]) this.removeEventListener(kind, state[kind].listener);
        if (typeof value !== "function") {
          delete state[kind];
          return;
        }
        const listener = (event) => apply(value, this, [event]);
        state[kind] = { handler: value, listener };
        this.addEventListener(kind, listener);
        if (kind === "message") ops.op_port_start(this);
      },
      enumerable: true,
      configurable: true,
    });
  }
  define(MessagePort.prototype, Symbol.toStringTag, { value: "MessagePort", configurable: true });
  const channels = new WeakMap();
  class MessageChannel {
    constructor() {
      channels.set(this, ops.op_port_new_channel(globalThis));
    }
    get port1() {
      if (!channels.has(this)) throw new TypeErrorType("Illegal invocation");
      return channels.get(this)[0];
    }
    get port2() {
      if (!channels.has(this)) throw new TypeErrorType("Illegal invocation");
      return channels.get(this)[1];
    }
  }
  define(MessageChannel.prototype, Symbol.toStringTag, {
    value: "MessageChannel",
    configurable: true,
  });
  globalThis.MessagePort = MessagePort;
  globalThis.MessageChannel = MessageChannel;
  core.loadExtScript("ext:deno_web/13_message_port.js").MessagePortPrototype =
    MessagePort.prototype;
  ops.op_port_install_adapter(
    makePort,
    (port, data, ports, failed) => {
      const message = new MessageEvent(failed ? "messageerror" : "message", { data, ports });
      event.setIsTrusted(message, true);
      apply(dispatch, port, [message]);
    },
    (port) => setTimeout(() => ops.op_port_deliver(port), 0),
  );
  if (typeof globalThis.URL === "undefined" || typeof globalThis.URLSearchParams === "undefined") {
    const urls = core.loadExtScript("ext:deno_web/00_url.js");
    if (typeof globalThis.URL === "undefined") globalThis.URL = urls.URL;
    if (typeof globalThis.URLSearchParams === "undefined")
      globalThis.URLSearchParams = urls.URLSearchParams;
  }
  const locationURL = new URL(workerURL);
  class WorkerLocation {
    constructor() {
      throw new TypeErrorType("Illegal constructor");
    }
    toString() {
      return locationURL.href;
    }
  }
  for (const key of [
    "href",
    "origin",
    "protocol",
    "host",
    "hostname",
    "port",
    "pathname",
    "search",
    "hash",
  ])
    define(WorkerLocation.prototype, key, {
      get: () => locationURL[key],
      enumerable: true,
      configurable: true,
    });
  define(WorkerLocation.prototype, Symbol.toStringTag, {
    value: "WorkerLocation",
    configurable: true,
  });
  globalThis.WorkerLocation = WorkerLocation;
  define(globalThis, "location", { get: () => workerLocation, enumerable: true });
  const workerLocation = create(WorkerLocation.prototype);
  const facts = parse(ops.op_worker_facts(globalThis));
  if (!facts.crossOriginIsolated) delete globalThis.SharedArrayBuffer;
  for (const name of ["origin", "isSecureContext", "crossOriginIsolated"])
    define(globalThis, name, { get: () => facts[name], enumerable: true, configurable: true });
  globalThis.console = Object.fromEntries(
    ["log", "info", "warn", "error", "debug"].map((name) => [
      name,
      (...args) => hostCore.print(args.map(String).join(" ") + "\n", true),
    ]),
  );
  globalThis.structuredClone = function structuredClone(value, options) {
    if (!arguments.length) throw new TypeErrorType("A value is required");
    return ops.op_surf_structured_clone(
      value,
      globalThis,
      transferList(options),
      "Failed to execute 'structuredClone': ",
    );
  };
  core.loadExtScript("turbo-surf:worker-platform")(core, ops, facts.isSecureContext);
  const buffers = core.loadExtScript("ext:deno_web/05_base64.js");
  globalThis.atob = buffers.atob;
  globalThis.btoa = buffers.btoa;
  const fetchOptions = () => ({
    source: ops.op_worker_request_source(globalThis),
    baseURL: workerURL,
    referrer_source: workerURL,
    csp: ops.op_csp_context(globalThis),
    blob_key: ops.op_blob_url_key(globalThis),
    opaque_origin: ops.op_window_opaque(globalThis),
    ...ops.op_document_cookie_site(globalThis),
  });
  core.loadExtScript("turbo-surf:worker-streams")(core, ops);
  const readBlobBytes = core.loadExtScript("turbo-surf:worker-blob")(ops);
  core.loadExtScript("turbo-surf:worker-fetch")(ops, fetchOptions, readBlobBytes);
  if (facts.isSecureContext) core.loadExtScript("turbo-surf:worker-web-transport")(core, ops);
  ops.op_set_host_capabilities({
    pendingWork: () => "0",
    pendingNativeTimeouts: () => "0",
    workerFunction(fn, name, length) {
      define(fn, "name", { value: name, configurable: true });
      define(fn, "length", { value: length, configurable: true });
      return fn;
    },
    workerURL(url) {
      workerURL = url;
      locationURL.href = url;
    },
    workerImport: (url) => import(url),
    workerError: reportError,
    workerMessage(data, ports, failed) {
      // The creator queue and native delivery gate retire incoming messages.
      const message = new MessageEvent(failed ? "messageerror" : "message", { data, ports });
      event.setIsTrusted(message, true);
      apply(dispatch, globalThis, [message]);
    },
  });
};

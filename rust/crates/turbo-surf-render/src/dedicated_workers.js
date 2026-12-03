{
  const records = new WeakMap();
  const BaseWorker = globalThis.Worker;
  const schedule = setTimeout,
    interval = setInterval,
    clear = clearTimeout;
  const construct = Reflect.construct;
  const define = Object.defineProperty,
    resolveURL = URL;
  const transferList = (options) => {
    if (options == null) return undefined;
    if (typeof options[Symbol.iterator] === "function") return Array.from(options);
    const transfer = options.transfer;
    return transfer === undefined ? undefined : Array.from(transfer);
  };
  const record = (receiver) => {
    const state = records.get(receiver);
    if (!state) throw new TypeError("Illegal invocation");
    return state;
  };
  const Worker = function Worker(url, options = {}) {
    // The native constructor bridge requires new before entering this delegate.
    if (!arguments.length) throw new TypeError("A worker script URL is required");
    const resolved = new resolveURL(String(url), __baseApply(__baseURI, __document, [])).href;
    const type = String(options?.type ?? "classic");
    if (type !== "classic" && type !== "module") throw new TypeError("Invalid worker type");
    const credentials = String(options?.credentials ?? "same-origin");
    if (!["omit", "same-origin", "include"].includes(credentials))
      throw new TypeError("Invalid worker credentials");
    const requestCredentials = type === "module" ? credentials : "same-origin";
    const object = construct(BaseWorker, [resolved, options], new.target);
    const state = {
      id: 0,
      loaded: false,
      closed: false,
      terminated: false,
      retired: false,
      pending: 0,
      cancel: null,
      timers: new Set(),
    };
    records.set(object, state);
    const send = () =>
      schedule(() => {
        if (!state.closed) ops.op_worker_deliver(state.id, false);
      }, 0);
    const callbacks = {
      message(data, ports, failed) {
        __dispatchTrusted(
          object,
          __hostPortMessage(failed ? "messageerror" : "message", data, ports),
        );
      },
      error(message) {
        __dispatchTrusted(object, new ErrorEvent("error", { message }));
      },
      timer(callback, delay, repeat) {
        const handle = (repeat ? interval : schedule)(() => {
          if (!state.closed) callback();
        }, delay);
        state.timers.add(handle);
        return handle;
      },
      clear(handle) {
        state.timers.delete(handle);
        clear(handle);
      },
      closed() {
        state.closed = true;
        if (state.cancel !== null) ops.op_fetch_abort(state.cancel);
        for (const handle of state.timers) clear(handle);
        state.timers.clear();
        schedule(() => ops.op_worker_close(state.id), 0);
      },
      retired() {
        state.retired = true;
        state.closed = true;
        state.terminated = true;
      },
      outgoing() {
        schedule(() => {
          if (!state.terminated) ops.op_worker_deliver(state.id, true);
        }, 0);
      },
    };
    if (!ops.op_csp_request(__document, resolved, "worker-src", "")) {
      state.closed = true;
      schedule(() => __dispatchTrusted(object, new Event("error")), 0);
      return object;
    }
    state.id = ops.op_worker_create(
      callbacks,
      resolved,
      String(options?.name ?? ""),
      type === "module",
      requestCredentials,
    );
    const start = async () => {
      state.cancel = ops.op_fetch_prepare(__document);
      try {
        const response = await ops.op_fetch(
          resolved,
          JSON.stringify({
            cancel_id: state.cancel,
            source: ops.op_document_request_url(),
            mode: resolved.startsWith("data:") ? "no-cors" : "same-origin",
            credentials: requestCredentials,
            destination: "worker",
            blob_key: ops.op_blob_url_key(__document),
            ...ops.op_document_cookie_site(__document),
            opaque_origin: ops.op_window_opaque(globalThis),
            csp: ops.op_csp_context(globalThis),
          }),
        );
        if (state.closed) return;
        if (!response.ok || !ops.op_worker_script_type(response.content_type)) {
          __dispatchTrusted(object, new Event("error"));
          callbacks.closed();
          return;
        }
        await ops.op_worker_start(state.id, response.body, response.final_url, response.headers);
        state.loaded = true;
        for (let index = 0; index < state.pending; index++) send();
        state.pending = 0;
      } catch (error) {
        if (!state.closed)
          callbacks.error(JSON.parse(ops.op_worker_error_details(error)).exceptionMessage);
        callbacks.closed();
        ops.op_worker_close(state.id);
      } finally {
        ops.op_fetch_cancel(state.cancel);
        state.cancel = null;
      }
    };
    start();
    state.send = send;
    return object;
  };
  Worker.prototype = BaseWorker.prototype;
  define(Worker.prototype, "constructor", { value: Worker, writable: true, configurable: true });
  define(Worker.prototype, "postMessage", {
    value: function postMessage(value, options) {
      const state = record(this);
      if (state.retired) return;
      if (!arguments.length) throw new TypeError("A message is required");
      const transfer = transferList(options);
      if (state.closed) {
        ops.op_surf_structured_clone(
          value,
          __document,
          transfer,
          "Failed to execute 'postMessage': ",
        );
        return;
      }
      if (!ops.op_worker_post(state.id, value, transfer, false)) return;
      if (state.loaded) state.send();
      else state.pending++;
    },
    writable: true,
    configurable: true,
    enumerable: true,
  });
  define(Worker.prototype, "terminate", {
    value: function terminate() {
      const state = record(this);
      state.closed = true;
      if (state.cancel !== null) ops.op_fetch_abort(state.cancel);
      state.terminated = true;
      for (const handle of state.timers) clear(handle);
      state.timers.clear();
      if (state.id) ops.op_worker_close(state.id);
    },
    writable: true,
    configurable: true,
    enumerable: true,
  });
  for (const name of ["onmessage", "onmessageerror", "onerror"])
    __defineEventHandler(Worker.prototype, name, record);
  globalThis.Worker = Worker;
  const BaseSharedWorker = globalThis.SharedWorker;
  if (typeof BaseSharedWorker === "function") {
    const SharedWorker = function SharedWorker(url, _options) {
      if (!new.target) throw new TypeError("SharedWorker requires 'new'");
      if (!arguments.length) throw new TypeError("A worker script URL is required");
      const resolved = new resolveURL(String(url), __baseApply(__baseURI, __document, [])).href;
      if (!ops.op_csp_request(__document, resolved, "worker-src", ""))
        throw new DOMException("SharedWorker blocked by Content Security Policy", "SecurityError");
      throw new TypeError("Unsupported capability: SharedWorker execution");
    };
    SharedWorker.prototype = BaseSharedWorker.prototype;
    define(SharedWorker.prototype, "constructor", {
      value: SharedWorker,
      writable: true,
      configurable: true,
    });
    globalThis.SharedWorker = SharedWorker;
  }
  if (navigator.serviceWorker) {
    define(navigator.serviceWorker, "register", {
      value: function register() {
        return Promise.reject(
          new TypeError("Unsupported capability: ServiceWorker registration and interception"),
        );
      },
      configurable: true,
      writable: true,
    });
  }
}

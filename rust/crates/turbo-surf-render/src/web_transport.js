// Native HTTP/3 WebTransport sessions with document-owned QUIC resources.
(() => {
  "use strict";
  const apply = Reflect.apply,
    make = __G.makeNativeFunction,
    define = Object.defineProperty;
  const ErrorType = __exceptionTypeError,
    Exception = DOMException,
    LocationURL = globalThis.URL,
    PromiseType = Promise,
    then = Promise.prototype.then,
    StringValue = String;
  const Readable = ReadableStream,
    Writable = WritableStream,
    Bytes = Uint8Array;
  const unref = __core.unrefOpPromise;
  const encoder = new TextEncoder(),
    encode = TextEncoder.prototype.encode;
  const unreferenced = (promise) => {
    apply(unref, undefined, [promise]);
    return promise;
  };
  const states = new WeakMap(),
    errors = new WeakMap(),
    stateGet = WeakMap.prototype.get,
    stateSet = WeakMap.prototype.set;
  const lookup = (map, receiver) => {
    const value =
      receiver !== null && typeof receiver === "object"
        ? apply(stateGet, map, [receiver])
        : undefined;
    if (!value) throw new ErrorType("Illegal invocation");
    return value;
  };
  const getters = (prototype, map, names) => {
    for (const [name, read] of names)
      define(prototype, name, {
        __proto__: null,
        get: make(
          function () {
            return read(lookup(map, this));
          },
          "get " + name,
          0,
        ),
        enumerable: true,
        configurable: true,
      });
  };
  const methods = (prototype, names) => {
    for (const [name, length, body] of names)
      define(prototype, name, {
        __proto__: null,
        value: make(body, name, length),
        writable: true,
        enumerable: true,
        configurable: true,
      });
  };

  const WebTransportError = __defineInterface(
    "WebTransportError",
    0,
    DOMException,
    function (message = "", options = undefined) {
      const source = options?.source === undefined ? "stream" : StringValue(options.source);
      if (source !== "stream" && source !== "session")
        throw new ErrorType(
          `Failed to construct 'WebTransportError': Failed to read the 'source' property from 'WebTransportErrorOptions': The provided value '${source}' is not a valid enum value of type WebTransportErrorSource.`,
        );
      const code = options?.streamErrorCode ?? null;
      const error = Reflect.construct(
        Exception,
        [StringValue(message), "WebTransportError"],
        new.target,
      );
      apply(stateSet, errors, [
        error,
        { source, streamErrorCode: code === null ? null : +code >>> 0 },
      ]);
      return error;
    },
  );
  getters(WebTransportError.prototype, errors, [
    ["source", (info) => info.source],
    ["streamErrorCode", (info) => info.streamErrorCode],
  ]);

  const handshakeFailure = () =>
    new WebTransportError("Opening handshake failed.", { source: "session" });
  const pending = () => {
    let resolve, reject;
    const promise = new PromiseType((ok, fail) => {
      resolve = ok;
      reject = fail;
    });
    apply(then, promise, [undefined, () => {}]);
    return { promise, resolve, reject };
  };
  const streamFailure = (message, code = null) =>
    new WebTransportError(message, { source: "stream", streamErrorCode: code });
  const nativeCall = async (call, source = "session") => {
    try {
      return await call();
    } catch (error) {
      throw new WebTransportError(StringValue(error.message), { source });
    }
  };
  const streamCode = (reason) =>
    reason instanceof WebTransportError ? (reason.streamErrorCode ?? 0) : 0;
  const readable = (record, id) => {
    let cancelled = false;
    return new Readable({
      async pull(controller) {
        try {
          const result = await nativeCall(
            () => unreferenced(ops.op_wt_read(record.id, id)),
            "stream",
          );
          if (cancelled) return;
          if (result.code !== null)
            controller.error(streamFailure("The peer reset the stream.", result.code));
          else if (result.bytes === null) controller.close();
          else controller.enqueue(new Bytes(result.bytes));
        } catch (error) {
          if (!cancelled) controller.error(error);
        }
      },
      cancel(reason) {
        cancelled = true;
        ops.op_wt_stop(record.id, id, false, streamCode(reason));
      },
    });
  };
  const copyBytes = (value) => {
    if (ArrayBuffer.isView(value))
      return new Bytes(value.buffer, value.byteOffset, value.byteLength).slice();
    if (value instanceof ArrayBuffer) return new Bytes(value).slice();
    throw new ErrorType("WebTransport streams accept BufferSource values only.");
  };
  const writable = (record, id) =>
    new Writable({
      start(controller) {
        controller.signal.addEventListener(
          "abort",
          () => {
            ops.op_wt_stop(record.id, id, true, streamCode(controller.signal.reason));
          },
          { once: true },
        );
      },
      async write(chunk) {
        const bytes = copyBytes(chunk);
        for (let offset = 0; offset < bytes.length; offset += 65536) {
          const { code } = await nativeCall(
            () => ops.op_wt_write(record.id, id, bytes.subarray(offset, offset + 65536)),
            "stream",
          );
          if (code !== null) throw streamFailure("The peer stopped the stream.", code);
        }
      },
      close() {
        return nativeCall(() => ops.op_wt_finish(record.id, id), "stream");
      },
      abort(reason) {
        ops.op_wt_stop(record.id, id, true, streamCode(reason));
      },
    });
  const duplexes = new WeakMap();
  const Bidirectional = __defineInterface("WebTransportBidirectionalStream", 0, null, function () {
    throw new ErrorType("Illegal constructor");
  });
  getters(Bidirectional.prototype, duplexes, [
    ["readable", (value) => value.readable],
    ["writable", (value) => value.writable],
  ]);
  const bidirectional = (record, id) => {
    const value = Object.create(Bidirectional.prototype);
    apply(stateSet, duplexes, [
      value,
      { readable: readable(record, id), writable: writable(record, id) },
    ]);
    return value;
  };
  const incoming = (record, kind) =>
    new Readable(
      {
        async pull(controller) {
          try {
            await record.ready;
            if (record.done) {
              controller.close();
              return;
            }
            const id = await nativeCall(() => unreferenced(ops.op_wt_stream(record.id, kind)));
            controller.enqueue(kind === 2 ? bidirectional(record, id) : readable(record, id));
          } catch (error) {
            if (record.clean) controller.close();
            else controller.error(error);
          }
        },
      },
      { highWaterMark: 0 },
    );
  const datagramStates = new WeakMap();
  const now = Date.now;
  const Datagram = __defineInterface("WebTransportDatagramDuplexStream", 0, null, function () {
    throw new ErrorType("Illegal constructor");
  });
  getters(Datagram.prototype, datagramStates, [
    ["readable", (value) => value.readable],
    ["writable", (value) => value.writable],
    ["maxDatagramSize", (value) => value.record.maximum],
  ]);
  const queueLimit = (value) => Math.min(1024, value);
  const ageValue = (value, name) => {
    value = +value;
    if (value < 0 || Number.isNaN(value))
      throw new RangeError(`${name} must be non-negative and not NaN`);
    return value === 0 ? null : value;
  };
  for (const [name, field, convert] of [
    ["incomingMaxAge", "incomingAge", (value) => ageValue(value, "incomingMaxAge")],
    ["outgoingMaxAge", "outgoingAge", (value) => ageValue(value, "outgoingMaxAge")],
    ["incomingMaxBufferedDatagrams", "incomingLimit", (value) => Math.max(1, +value >>> 0)],
    ["outgoingMaxBufferedDatagrams", "outgoingLimit", (value) => Math.max(1, +value >>> 0)],
    [
      "incomingHighWaterMark",
      "incomingLimit",
      (value) => (Number.isFinite(+value) ? Math.max(1, Math.floor(+value)) : 1),
    ],
    [
      "outgoingHighWaterMark",
      "outgoingLimit",
      (value) => (Number.isFinite(+value) ? Math.max(1, Math.floor(+value)) : 1),
    ],
  ])
    define(Datagram.prototype, name, {
      __proto__: null,
      enumerable: true,
      configurable: true,
      get: make(
        function () {
          return lookup(datagramStates, this)[field];
        },
        "get " + name,
        0,
      ),
      set: make(
        function (value) {
          const state = lookup(datagramStates, this);
          state[field] = convert(value);
          trimDatagrams(state);
        },
        "set " + name,
        1,
      ),
    });
  const expired = (time, age) => age !== null && now() - time > age;
  const trimDatagrams = (state) => {
    while (state.queue.length > queueLimit(state.incomingLimit)) state.queue.shift();
    while (state.queue.length && expired(state.queue[0].time, state.incomingAge))
      state.queue.shift();
  };
  const drainDatagrams = (state) => {
    trimDatagrams(state);
    if (state.demand && state.queue.length) {
      state.demand.controller.enqueue(state.queue.shift().bytes);
      state.demand.done();
      state.demand = null;
    }
  };
  const endDatagrams = (state, error) => {
    state.ended = true;
    state.error = error;
    if (!state.demand) return;
    if (error) state.demand.controller.error(error);
    else state.demand.controller.close();
    state.demand.done();
    state.demand = null;
  };
  const receiveDatagrams = async (state) => {
    try {
      await state.record.ready;
      while (!state.cancelled) {
        const bytes = await nativeCall(() =>
          unreferenced(ops.op_wt_datagram_read(state.record.id)),
        );
        state.queue.push({ __proto__: null, bytes: new Bytes(bytes), time: now() });
        drainDatagrams(state);
      }
    } catch (error) {
      await state.record.closed.then(
        () => endDatagrams(state, null),
        () => endDatagrams(state, error),
      );
    }
  };
  const datagramReadable = (state) =>
    new Readable(
      {
        pull(controller) {
          if (state.ended) {
            if (state.error) controller.error(state.error);
            else controller.close();
            return;
          }
          return new PromiseType((done) => {
            state.demand = { __proto__: null, controller, done };
            drainDatagrams(state);
          });
        },
        cancel() {
          state.cancelled = true;
          state.queue.length = 0;
          state.demand?.done();
          state.demand = null;
        },
      },
      { highWaterMark: 0 },
    );
  const datagramWritable = (state) =>
    new Writable(
      {
        async write(chunk) {
          const queued = state.outgoing[0];
          try {
            const bytes = copyBytes(chunk);
            await state.record.ready;
            if (
              queued.dropped ||
              expired(queued.time, state.outgoingAge) ||
              bytes.length > state.record.maximum
            )
              return;
            await nativeCall(() => ops.op_wt_datagram_write(state.record.id, bytes));
          } finally {
            state.outgoing.shift();
          }
        },
      },
      {
        highWaterMark: 1,
        size() {
          const queued = { __proto__: null, time: now(), dropped: false };
          state.outgoing.push(queued);
          const discard = state.outgoing.length - queueLimit(state.outgoingLimit) - 1;
          if (discard >= 0) state.outgoing[discard].dropped = true;
          return 1;
        },
      },
    );
  const datagrams = (record) => {
    const value = Object.create(Datagram.prototype);
    const state = {
      __proto__: null,
      record,
      queue: [],
      outgoing: [],
      demand: null,
      ended: false,
      error: null,
      cancelled: false,
      incomingLimit: 1,
      outgoingLimit: 1,
      incomingAge: null,
      outgoingAge: null,
    };
    state.readable = datagramReadable(state);
    state.writable = datagramWritable(state);
    apply(stateSet, datagramStates, [value, state]);
    void receiveDatagrams(state);
    return value;
  };
  const certificateHashes = (options) => {
    const requested = Array.from(options?.serverCertificateHashes ?? []);
    if (!requested.length) return null;
    return requested
      .map((hash) => {
        const algorithm = StringValue(hash.algorithm).toLowerCase();
        const bytes = copyBytes(hash.value);
        return algorithm === "sha-256" && bytes.length === 32 ? Array.from(bytes) : null;
      })
      .filter((hash) => hash !== null);
  };
  const protocols = (options) => {
    const values = Array.from(options?.protocols ?? [], StringValue);
    const seen = new Set();
    for (const value of values) {
      if (!value)
        throw new Exception(
          "Failed to construct 'WebTransport': Protocol name cannot be empty.",
          "SyntaxError",
        );
      if (!/^[\x20-\x7e]+$/.test(value))
        throw new Exception(
          "Failed to construct 'WebTransport': Protocol name contains invalid characters.",
          "SyntaxError",
        );
      if (seen.has(value))
        throw new Exception(
          "Failed to construct 'WebTransport': Duplicate protocols are not allowed.",
          "SyntaxError",
        );
      seen.add(value);
    }
    return values;
  };
  const connect = async (record, parsed, options, ready, closed) => {
    try {
      if (!ops.op_connect_allowed(__document, parsed.href)) throw handshakeFailure();
      record.id = ops.op_wt_start(__document, options);
      const result = await unreferenced(ops.op_wt_ready(record.id));
      record.maximum = result.maximum;
      record.connected = true;
      record.protocol = result.protocol;
      ready.resolve();
      const close = await unreferenced(ops.op_wt_closed(record.id));
      record.done = record.clean = true;
      closed.resolve({ closeCode: close.code, reason: close.reason });
    } catch (error) {
      record.done = true;
      const failure = !record.connected
        ? handshakeFailure()
        : new WebTransportError(StringValue(error.message), { source: "session" });
      ready.reject(failure);
      closed.reject(failure);
    }
  };
  const WebTransport = __defineInterface(
    "WebTransport",
    1,
    null,
    function (url, options = undefined) {
      const context = "Failed to construct 'WebTransport'";
      if (!arguments.length)
        throw new ErrorType(`${context}: 1 argument required, but only 0 present.`);
      url = StringValue(url);
      let parsed;
      try {
        parsed = new LocationURL(url);
      } catch {
        throw new Exception(`${context}: The URL '${url}' is invalid.`, "SyntaxError");
      }
      if (parsed.protocol !== "https:")
        throw new Exception(
          `${context}: The URL's scheme must be 'https'. '${parsed.protocol.slice(0, -1)}' is not allowed.`,
          "SyntaxError",
        );
      if (parsed.hash || url.includes("#"))
        throw new Exception(
          `${context}: The URL contains a fragment identifier ('${parsed.hash.slice(1)}'). Fragment identifiers are not allowed in WebTransport URLs.`,
          "SyntaxError",
        );
      const hashes = certificateHashes(options),
        requestedProtocols = protocols(options);
      const transport = Object.create(new.target.prototype);
      const ready = pending(),
        closed = pending();
      const record = {
        __proto__: null,
        id: 0,
        ready: ready.promise,
        closed: closed.promise,
        done: false,
        clean: false,
        maximum: 1024,
        connected: false,
        protocol: "",
      };
      record.datagrams = datagrams(record);
      record.incomingBi = incoming(record, 2);
      record.incomingUni = incoming(record, 3);
      apply(stateSet, states, [transport, record]);
      void connect(
        record,
        parsed,
        { url: parsed.href, hashes, protocols: requestedProtocols },
        ready,
        closed,
      );
      return transport;
    },
  );
  const P = WebTransport.prototype;
  getters(P, states, [
    ["ready", (record) => record.ready],
    ["closed", (record) => record.closed],
    ["protocol", (record) => record.protocol],
    ["datagrams", (record) => record.datagrams],
    ["incomingBidirectionalStreams", (record) => record.incomingBi],
    ["incomingUnidirectionalStreams", (record) => record.incomingUni],
  ]);
  const createStream = (kind) =>
    async function () {
      const record = lookup(states, this);
      if (!record.connected || record.done)
        throw new Exception("WebTransport is not connected.", "InvalidStateError");
      const id = await nativeCall(() => ops.op_wt_stream(record.id, kind));
      return kind === 0 ? bidirectional(record, id) : writable(record, id);
    };
  methods(P, [
    [
      "close",
      0,
      function (info = undefined) {
        const record = lookup(states, this);
        const code = +(info?.closeCode ?? 0) >>> 0;
        let reason = StringValue(info?.reason ?? "").slice(0, 1024);
        while (apply(encode, encoder, [reason]).length > 1024) reason = reason.slice(0, -1);
        if (!record.done) ops.op_wt_close(record.id, code, reason);
      },
    ],
    ["createBidirectionalStream", 0, createStream(0)],
    ["createUnidirectionalStream", 0, createStream(1)],
  ]);
})();

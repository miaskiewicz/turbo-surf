(function (core, ops) {
  "use strict";
  const streams = core.loadExtScript("ext:deno_web/06_streams.js");
  const abort = core.loadExtScript("ext:deno_web/03_abort_signal.js");
  const apply = Reflect.apply,
    define = Object.defineProperty;
  const then = Promise.prototype.then;
  for (const name of [
    "ReadableStream",
    "ReadableStreamDefaultReader",
    "ReadableStreamBYOBReader",
    "ReadableStreamDefaultController",
    "ReadableByteStreamController",
    "ReadableStreamBYOBRequest",
    "WritableStream",
    "WritableStreamDefaultWriter",
    "WritableStreamDefaultController",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
  ])
    globalThis[name] = streams[name];
  globalThis.AbortController = abort.AbortController;
  globalThis.AbortSignal = abort.AbortSignal;
  const readable = Object.getOwnPropertyDescriptor(ReadableStream.prototype, "locked").get;
  const writable = Object.getOwnPropertyDescriptor(WritableStream.prototype, "locked").get;
  const transform = Object.getOwnPropertyDescriptors(TransformStream.prototype);
  const restored = new WeakMap();
  const state = (value) => {
    // Native clone admission passes a V8 Object, never a primitive.
    if (restored.has(value)) return restored.get(value);
    try {
      apply(readable, value, []);
      return { kind: 1, raw: value };
    } catch {}
    try {
      apply(writable, value, []);
      return { kind: 2, raw: value };
    } catch {}
    try {
      return {
        kind: 3,
        readable: apply(transform.readable.get, value, []),
        writable: apply(transform.writable.get, value, []),
      };
    } catch {}
    return undefined;
  };
  const portPost = MessagePort.prototype.postMessage;
  const portClose = MessagePort.prototype.close;
  const portStart = MessagePort.prototype.start;
  const listen = EventTarget.prototype.addEventListener;
  const bridge = core.loadExtScript("turbo-surf:stream-transfers")({
    Readable: ReadableStream,
    Writable: WritableStream,
    ReadableController: ReadableStreamDefaultController,
    WritableController: WritableStreamDefaultController,
    state,
    wrap: (value) => value,
    observe(promise, yes, no) {
      apply(then, promise, [yes, no]);
    },
    channel() {
      const pair = new MessageChannel();
      return [pair.port1, pair.port2];
    },
    post(port, value) {
      apply(portPost, port, [value]);
    },
    close(port) {
      apply(portClose, port, []);
    },
    listen(port, receive, error) {
      apply(listen, port, ["message", (event) => receive(event.data)]);
      apply(listen, port, [
        "messageerror",
        () => error(new DOMException("Stream chunk could not be cloned", "DataCloneError")),
      ]);
      apply(portStart, port, []);
    },
    transform(readable, writable) {
      const value = Object.create(TransformStream.prototype);
      define(value, "readable", { get: () => readable, configurable: true });
      define(value, "writable", { get: () => writable, configurable: true });
      restored.set(value, { kind: 3, readable, writable });
      return value;
    },
  });
  const operations = [bridge.validate, bridge.prepare, bridge.commit, bridge.restore];
  ops.op_stream_transfer_install((mode, ...args) => apply(operations[mode], bridge, args));
});

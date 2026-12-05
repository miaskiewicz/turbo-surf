(function (ops, installTextStream) {
  "use strict";
  const Bytes = Uint8Array,
    BufferType = ArrayBuffer,
    view = ArrayBuffer.isView;
  const apply = Reflect.apply,
    define = Object.defineProperty,
    create = Object.create;
  const own = Object.hasOwn,
    descriptor = Object.getOwnPropertyDescriptor;
  const StringType = String,
    NumberType = Number,
    TypeErrorType = TypeError;
  const wellFormed = String.prototype.toWellFormed,
    lower = String.prototype.toLowerCase;
  const replace = String.prototype.replace,
    set = Bytes.prototype.set,
    slice = Bytes.prototype.slice;
  const encode = TextEncoder.prototype.encode,
    decode = TextDecoder.prototype.decode;
  const Encoder = TextEncoder,
    Decoder = TextDecoder,
    Stream = ReadableStream;
  const trunc = Math.trunc,
    min = Math.min,
    max = Math.max,
    now = Date.now;
  const BigIntType = BigInt,
    int64 = BigInt.asIntN,
    DateType = Date;
  const typed = Object.getPrototypeOf(Bytes.prototype);
  const getter = (target, key) => descriptor(target, key).get;
  const lengthOf = getter(typed, "length"),
    bufferOf = getter(typed, "buffer");
  const offsetOf = getter(typed, "byteOffset"),
    sizeOf = getter(typed, "byteLength");
  const dataBuffer = getter(DataView.prototype, "buffer"),
    dataOffset = getter(DataView.prototype, "byteOffset"),
    dataSize = getter(DataView.prototype, "byteLength");
  const viewBytes = (part) => {
    try {
      return new Bytes(
        apply(bufferOf, part, []),
        apply(offsetOf, part, []),
        apply(sizeOf, part, []),
      );
    } catch {
      return new Bytes(
        apply(dataBuffer, part, []),
        apply(dataOffset, part, []),
        apply(dataSize, part, []),
      );
    }
  };
  const iterator = Symbol.iterator,
    tag = Symbol.toStringTag;
  const usv = (value) => {
    if (typeof value === "symbol") throw new TypeErrorType("Cannot convert a Symbol to a string");
    return apply(wellFormed, StringType(value), []);
  };
  const map = (brand) => ({
    get(value) {
      if (value === null || (typeof value !== "object" && typeof value !== "function"))
        return undefined;
      const record = ops.op_interface_record_get(value);
      return record && own(record, "runtime") ? record.runtime[brand] : undefined;
    },
    set(value, state) {
      let record = ops.op_interface_record_get(value);
      if (!record) {
        record = create(null);
        record.kind = "runtime";
        ops.op_interface_record_set(value, record);
      }
      if (!own(record, "runtime")) define(record, "runtime", { value: create(null) });
      record.runtime[brand] = state;
    },
  });
  const blobs = map("Blob"),
    files = map("File");
  const read = (object) => {
    const state = blobs.get(object);
    if (!state) throw new TypeErrorType("Illegal invocation");
    return state;
  };
  const readFile = (object) => {
    const state = files.get(object);
    if (!state) throw new TypeErrorType("Illegal invocation");
    return state;
  };
  const mediaType = (value) => {
    const type = value === undefined ? "" : usv(value);
    return /[^\x20-\x7e]/.test(type) ? "" : apply(lower, type, []);
  };
  const partBytes = (part, native) => {
    const blob = blobs.get(part);
    if (blob) return blob.bytes;
    if (part instanceof BufferType) return new Bytes(part);
    if (view(part)) return viewBytes(part);
    let text = usv(part);
    if (native) text = apply(replace, text, [/\r\n|\r/g, "\n"]);
    return apply(encode, new Encoder(), [text]);
  };
  const collect = (parts, options) => {
    const method = parts?.[iterator];
    if (typeof method !== "function") throw new TypeErrorType("Blob parts must be iterable");
    options = options ?? {};
    const optionEndings = options.endings;
    const endings = optionEndings === undefined ? "transparent" : usv(optionEndings);
    if (endings !== "transparent" && endings !== "native")
      throw new TypeErrorType("Invalid Blob endings");
    const chunks = [];
    let size = 0;
    const iterable = { [iterator]: () => apply(method, parts, []) };
    for (const part of iterable) {
      const chunk = partBytes(part, endings === "native");
      chunks[chunks.length] = chunk;
      size += apply(lengthOf, chunk, []);
    }
    const bytes = new Bytes(size);
    let offset = 0;
    for (let index = 0; index < chunks.length; index++) {
      const chunk = chunks[index];
      apply(set, bytes, [chunk, offset]);
      offset += apply(lengthOf, chunk, []);
    }
    return { bytes, type: mediaType(options.type) };
  };
  const index = (value, size) => {
    const number = +value || 0;
    return number < 0 ? max(size + number, 0) : min(number, size);
  };
  class Blob {
    constructor(parts = [], options = {}) {
      blobs.set(this, collect(parts, options));
    }
    get size() {
      return apply(lengthOf, read(this).bytes, []);
    }
    get type() {
      return read(this).type;
    }
    async arrayBuffer() {
      return apply(bufferOf, apply(slice, read(this).bytes, []), []);
    }
    async bytes() {
      return apply(slice, read(this).bytes, []);
    }
    async text() {
      return apply(decode, new Decoder(), [read(this).bytes]);
    }
    slice(start = 0, end = undefined, type = "") {
      const state = read(this),
        size = apply(lengthOf, state.bytes, []);
      start = index(start, size);
      end = end === undefined ? size : index(end, size);
      return new Blob([apply(slice, state.bytes, [start, max(start, end)])], { type });
    }
    stream() {
      const bytes = apply(slice, read(this).bytes, []);
      return new Stream({
        type: "bytes",
        start(controller) {
          if (apply(lengthOf, bytes, [])) controller.enqueue(bytes);
          controller.close();
        },
      });
    }
  }
  class File extends Blob {
    constructor(parts, name, options = {}) {
      if (arguments.length < 2) throw new TypeErrorType("File requires two arguments");
      name = usv(name);
      options = options ?? {};
      const value = options.lastModified,
        number = value === undefined ? now() : +value;
      const lastModified =
        number !== number || number === Infinity || number === -Infinity
          ? 0
          : NumberType(int64(64, BigIntType(trunc(number))));
      super(parts, options);
      files.set(this, { name, lastModified });
    }
    get name() {
      return readFile(this).name;
    }
    get lastModified() {
      return readFile(this).lastModified;
    }
    get lastModifiedDate() {
      return new DateType(readFile(this).lastModified);
    }
    get webkitRelativePath() {
      readFile(this);
      return "";
    }
  }
  for (const [Constructor, names] of [
    [Blob, ["size", "type", "arrayBuffer", "slice", "stream", "text", "bytes"]],
    [File, ["name", "lastModified", "lastModifiedDate", "webkitRelativePath"]],
  ]) {
    for (const name of names) {
      const entry = descriptor(Constructor.prototype, name);
      delete Constructor.prototype[name];
      define(Constructor.prototype, name, { ...entry, enumerable: true });
    }
    const constructor = descriptor(Constructor.prototype, "constructor");
    delete Constructor.prototype.constructor;
    define(Constructor.prototype, "constructor", constructor);
    define(Constructor.prototype, tag, { value: Constructor.name, configurable: true });
  }
  ops.op_set_host_capabilities({
    restoreBlob: (bytes, type, name, lastModified) =>
      name === null ? new Blob([bytes], { type }) : new File([bytes], name, { type, lastModified }),
  });
  define(globalThis, "Blob", { value: Blob, writable: true, configurable: true });
  define(globalThis, "File", { value: File, writable: true, configurable: true });
  installTextStream(blobs, { makeNativeFunction: (value) => value });
  URL.createObjectURL = function createObjectURL(blob) {
    if (!arguments.length) throw new TypeErrorType("A Blob is required");
    const state = read(blob);
    return ops.op_blob_url_create(globalThis, state.bytes, state.type);
  };
  URL.revokeObjectURL = function revokeObjectURL(url) {
    if (!arguments.length) throw new TypeErrorType("A URL is required");
    ops.op_blob_url_revoke(globalThis, usv(url));
  };
  return (value) => {
    const blob = blobs.get(value);
    return blob ? apply(slice, blob.bytes, []) : undefined;
  };
});

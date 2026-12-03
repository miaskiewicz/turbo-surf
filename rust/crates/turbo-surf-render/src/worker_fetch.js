(function (ops, options, readBlobBytes) {
  "use strict";
  const Bytes = Uint8Array,
    Stream = ReadableStream;
  const BlobType = Blob,
    blobType = Object.getOwnPropertyDescriptor(Blob.prototype, "type").get;
  const viewCheck = ArrayBuffer.isView,
    typedPrototype = Object.getPrototypeOf(Uint8Array.prototype),
    typedBuffer = Object.getOwnPropertyDescriptor(typedPrototype, "buffer").get,
    typedOffset = Object.getOwnPropertyDescriptor(typedPrototype, "byteOffset").get,
    typedLength = Object.getOwnPropertyDescriptor(typedPrototype, "byteLength").get,
    viewBuffer = Object.getOwnPropertyDescriptor(DataView.prototype, "buffer").get,
    viewOffset = Object.getOwnPropertyDescriptor(DataView.prototype, "byteOffset").get,
    viewLength = Object.getOwnPropertyDescriptor(DataView.prototype, "byteLength").get;
  const encode = TextEncoder.prototype.encode,
    decode = TextDecoder.prototype.decode;
  const apply = Reflect.apply,
    stringify = JSON.stringify,
    parse = JSON.parse;
  const states = new WeakMap(),
    headerStates = new WeakMap();
  const immutableHeaders = new WeakSet();
  const bytes = (value) => {
    if (value == null) return new Bytes();
    const blob = readBlobBytes(value);
    if (blob !== undefined) return blob;
    if (viewCheck(value)) {
      let buffer, offset, length;
      try {
        buffer = apply(typedBuffer, value, []);
        offset = apply(typedOffset, value, []);
        length = apply(typedLength, value, []);
      } catch {
        buffer = apply(viewBuffer, value, []);
        offset = apply(viewOffset, value, []);
        length = apply(viewLength, value, []);
      }
      return new Bytes(buffer, offset, length).slice();
    }
    if (value instanceof ArrayBuffer) return new Bytes(value).slice();
    return apply(encode, new TextEncoder(), [String(value)]);
  };
  const normalize = (name) => {
    name = String(name).toLowerCase();
    if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/.test(name)) throw new TypeError("Invalid header name");
    return name;
  };
  const writableHeaders = (owner) => {
    const state = headerStates.get(owner);
    if (!state) throw new TypeError("Illegal invocation");
    if (immutableHeaders.has(owner)) throw new TypeError("Headers are immutable");
    return state;
  };
  const headerValue = (value) => {
    value = String(value).trim();
    if (/[\r\n]/.test(value) || value.includes("\0")) throw new TypeError("Invalid header value");
    return value;
  };
  class Headers {
    constructor(init = []) {
      headerStates.set(this, new Map());
      const entries =
        init instanceof Headers
          ? init.entries()
          : typeof init[Symbol.iterator] === "function"
            ? init
            : Object.entries(init);
      for (const [name, value] of entries) this.append(name, value);
    }
    append(name, value) {
      name = normalize(name);
      value = headerValue(value);
      const values = writableHeaders(this);
      values.set(name, values.has(name) ? values.get(name) + ", " + value : value);
    }
    set(name, value) {
      name = normalize(name);
      value = headerValue(value);
      writableHeaders(this).set(name, value);
    }
    get(name) {
      return headerStates.get(this).get(normalize(name)) ?? null;
    }
    has(name) {
      return headerStates.get(this).has(normalize(name));
    }
    delete(name) {
      writableHeaders(this).delete(normalize(name));
    }
    *entries() {
      yield* Array.from(headerStates.get(this).entries()).sort(([a], [b]) => a.localeCompare(b));
    }
    *keys() {
      for (const [name] of this.entries()) yield name;
    }
    *values() {
      for (const [, value] of this.entries()) yield value;
    }
    forEach(callback, receiver) {
      for (const [name, value] of this.entries()) apply(callback, receiver, [value, name, this]);
    }
    [Symbol.iterator]() {
      return this.entries();
    }
  }
  const consume = (response) => {
    const state = states.get(response);
    if (!state) throw new TypeError("Illegal invocation");
    if (state.used) throw new TypeError("Body has already been consumed");
    if (state.nullBody) return new Bytes();
    state.used = true;
    return state.bytes.slice();
  };
  class Response {
    constructor(body = null, init = {}) {
      const status = Number(init.status ?? 200);
      if (status < 200 || status > 599) throw new RangeError("Invalid response status");
      if (body != null && [204, 205, 304].includes(status))
        throw new TypeError("This status cannot have a response body");
      const headers = new Headers(init.headers);
      if (readBlobBytes(body) !== undefined && !headers.has("content-type")) {
        const type = apply(blobType, body, []);
        if (type) headers.set("content-type", type);
      }
      states.set(this, {
        nullBody: body == null,
        type: "default",
        bytes: bytes(body),
        used: false,
        status,
        statusText: String(init.statusText ?? ""),
        headers,
        url: "",
        redirected: false,
      });
    }
    get status() {
      return states.get(this).status;
    }
    get statusText() {
      return states.get(this).statusText;
    }
    get ok() {
      return this.status >= 200 && this.status < 300;
    }
    get headers() {
      return states.get(this).headers;
    }
    get url() {
      return states.get(this).url;
    }
    get redirected() {
      return states.get(this).redirected;
    }
    get type() {
      return states.get(this).type;
    }
    get bodyUsed() {
      return states.get(this).used;
    }
    async text() {
      return apply(decode, new TextDecoder(), [consume(this)]);
    }
    async json() {
      return parse(await this.text());
    }
    async arrayBuffer() {
      return consume(this).buffer;
    }
    async bytes() {
      return consume(this);
    }
    async blob() {
      return new BlobType([consume(this)], { type: this.headers.get("content-type") || "" });
    }
    clone() {
      const state = states.get(this);
      if (state.used) throw new TypeError("Body has already been consumed");
      const result = new Response(state.nullBody ? null : state.bytes, state);
      Object.assign(states.get(result), {
        type: state.type,
        url: state.url,
        redirected: state.redirected,
      });
      if (immutableHeaders.has(state.headers)) immutableHeaders.add(result.headers);
      return result;
    }
  }
  const requestStates = new WeakMap();
  const requestState = (request) => {
    const state = requestStates.get(request);
    if (!state) throw new TypeError("Illegal invocation");
    return state;
  };
  const requestMethods = new Set(["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"]);
  const methodOf = (value) => {
    const method = String(value);
    if (
      !/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(method) ||
      ["CONNECT", "TRACE", "TRACK"].includes(method.toUpperCase())
    )
      throw new TypeError("Invalid request method");
    const upper = method.toUpperCase();
    return requestMethods.has(upper) ? upper : method;
  };
  const option = (value, valid) => {
    value = String(value);
    if (!valid.includes(value)) throw new TypeError("Invalid request option");
    return value;
  };
  const requestSignal = (source) => {
    const controller = new AbortController();
    if (source != null) {
      if (!(source instanceof AbortSignal)) throw new TypeError("Invalid request signal");
      if (source.aborted) controller.abort(source.reason);
      else source.addEventListener("abort", () => controller.abort(source.reason), { once: true });
    }
    return controller.signal;
  };
  class Request {
    constructor(input, init = {}) {
      if (!arguments.length) throw new TypeError("A URL is required");
      if (init == null) init = {};
      const original = requestStates.get(input);
      const config = options();
      const url = original ? original.url : new URL(String(input), config.baseURL).href;
      const method = methodOf(init.method ?? original?.method ?? "GET");
      const mode = option(init.mode ?? original?.mode ?? "cors", [
        "cors",
        "no-cors",
        "same-origin",
      ]);
      const credentials = option(init.credentials ?? original?.credentials ?? "same-origin", [
        "omit",
        "same-origin",
        "include",
      ]);
      const redirect = option(init.redirect ?? original?.redirect ?? "follow", [
        "follow",
        "error",
        "manual",
      ]);
      const headers = new Headers(init.headers ?? original?.headers);
      const supplied = init.body != null;
      const inherited = !supplied && original && !original.nullBody;
      if (inherited && (original.used || original.stream?.locked))
        throw new TypeError("Body has already been consumed");
      if ((method === "GET" || method === "HEAD") && (supplied || inherited))
        throw new TypeError("GET/HEAD requests cannot have a body");
      if (supplied && init.body instanceof Stream)
        throw new TypeError("Streaming request bodies are unsupported");
      if (
        supplied &&
        (init.body instanceof URLSearchParams ||
          (typeof FormData !== "undefined" && init.body instanceof FormData))
      )
        throw new TypeError("FormData and URLSearchParams request bodies are unsupported");
      const body = supplied ? bytes(init.body) : inherited ? original.bytes.slice() : new Bytes();
      if (supplied && !headers.has("content-type")) {
        if (typeof init.body === "string") headers.set("content-type", "text/plain;charset=UTF-8");
        else if (readBlobBytes(init.body) !== undefined) {
          const type = apply(blobType, init.body, []);
          if (type) headers.set("content-type", type);
        }
      }
      const signal = requestSignal(init.signal ?? original?.signal);
      requestStates.set(this, {
        url,
        method,
        mode,
        credentials,
        redirect,
        headers,
        signal,
        bytes: body,
        nullBody: !supplied && !inherited,
        used: false,
        stream: null,
        referrer: init.referrer ?? original?.referrer ?? "about:client",
        referrerPolicy: init.referrerPolicy ?? original?.referrerPolicy ?? "",
        cache: init.cache ?? original?.cache ?? "default",
        integrity: init.integrity ?? original?.integrity ?? "",
        keepalive: Boolean(init.keepalive ?? original?.keepalive ?? false),
      });
      if (inherited) original.used = true;
    }
    get url() {
      return requestState(this).url;
    }
    get method() {
      return requestState(this).method;
    }
    get headers() {
      return requestState(this).headers;
    }
    get signal() {
      return requestState(this).signal;
    }
    get mode() {
      return requestState(this).mode;
    }
    get credentials() {
      return requestState(this).credentials;
    }
    get redirect() {
      return requestState(this).redirect;
    }
    get referrer() {
      return requestState(this).referrer;
    }
    get referrerPolicy() {
      return requestState(this).referrerPolicy;
    }
    get cache() {
      return requestState(this).cache;
    }
    get integrity() {
      return requestState(this).integrity;
    }
    get keepalive() {
      return requestState(this).keepalive;
    }
    get destination() {
      requestState(this);
      return "";
    }
    get duplex() {
      requestState(this);
      return "half";
    }
    get bodyUsed() {
      return requestState(this).used;
    }
    get body() {
      const state = requestState(this);
      if (state.nullBody) return null;
      if (!state.stream) {
        state.stream = new Stream(
          {
            pull(controller) {
              if (state.used) {
                controller.error(new TypeError("Body has already been consumed"));
                return;
              }
              state.used = true;
              controller.enqueue(state.bytes.slice());
              controller.close();
            },
            cancel() {
              state.used = true;
            },
          },
          { highWaterMark: 0 },
        );
      }
      return state.stream;
    }
    async text() {
      return apply(decode, new TextDecoder(), [consumeRequest(this)]);
    }
    async json() {
      return parse(await this.text());
    }
    async arrayBuffer() {
      return consumeRequest(this).buffer;
    }
    async bytes() {
      return consumeRequest(this);
    }
    async blob() {
      return new BlobType([consumeRequest(this)], { type: this.headers.get("content-type") || "" });
    }
    clone() {
      const state = requestState(this);
      if (state.used || state.stream?.locked) throw new TypeError("Body has already been consumed");
      const result = Object.create(Request.prototype);
      requestStates.set(result, {
        ...state,
        headers: new Headers(state.headers),
        bytes: state.bytes.slice(),
        signal: requestSignal(state.signal),
        stream: null,
      });
      return result;
    }
  }
  const consumeRequest = (request) => {
    const state = requestState(request);
    if (state.used || state.stream?.locked) throw new TypeError("Body has already been consumed");
    if (state.nullBody) return new Bytes();
    state.used = true;
    return state.bytes.slice();
  };
  Object.defineProperty(Request.prototype, Symbol.toStringTag, {
    value: "Request",
    configurable: true,
  });
  globalThis.Headers = Headers;
  globalThis.Response = Response;
  globalThis.Request = Request;
  const prepareRequest = (input, init) => {
    const instance = new Request(input, init);
    const state = requestState(instance);
    const request = {
      ...options(),
      method: state.method,
      mode: state.mode,
      credentials: state.credentials,
      redirect: state.redirect,
      headers: Object.fromEntries(state.headers),
    };
    if (!state.nullBody) request.body_bytes = Array.from(consumeRequest(instance));
    return { url: state.url, request, signal: state.signal };
  };
  const sendRequest = async (url, request, init) => {
    const cancel = ops.op_fetch_prepare(globalThis);
    request.cancel_id = cancel;
    const abort = () => ops.op_fetch_abort(cancel);
    if (init.signal) init.signal.addEventListener("abort", abort, { once: true });
    let result;
    try {
      result = await ops.op_fetch(url, stringify(request));
    } finally {
      if (init.signal) init.signal.removeEventListener("abort", abort);
      ops.op_fetch_cancel(cancel);
    }
    if (init.signal?.aborted) throw init.signal.reason;
    return result;
  };
  const networkResponse = (result, request) => {
    if (!result.status) throw new TypeError("Failed to fetch");
    const opaqueRedirect =
      request.redirect === "manual" && [301, 302, 303, 307, 308].includes(result.status);
    const opaque = result.cross_origin && request.mode === "no-cors";
    if (opaque || opaqueRedirect) {
      const response = new Response();
      Object.assign(states.get(response), {
        status: 0,
        type: opaqueRedirect ? "opaqueredirect" : "opaque",
      });
      immutableHeaders.add(response.headers);
      return response;
    }
    const responseHeaders = result.headers.filter(
      ([name]) => !["set-cookie", "set-cookie2"].includes(name.toLowerCase()),
    );
    const response = new Response(
      [204, 205, 304].includes(result.status) || request.method === "HEAD"
        ? null
        : new Bytes(result.body_bytes),
      { status: result.status, statusText: result.status_text, headers: responseHeaders },
    );
    Object.assign(states.get(response), {
      type: result.cross_origin ? "cors" : "basic",
      url: result.final_url,
      redirected: result.redirected,
    });
    immutableHeaders.add(response.headers);
    return response;
  };
  globalThis.fetch = async function fetch(input, init = {}) {
    if (!arguments.length) throw new TypeError("A URL is required");
    if (init.signal?.aborted) throw init.signal.reason;
    const { url, request, signal } = prepareRequest(input, init);
    if (signal.aborted) throw signal.reason;
    return networkResponse(await sendRequest(url, request, { signal }), request);
  };
});

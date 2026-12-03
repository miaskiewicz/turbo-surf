(function (ops, options, readBlobBytes) {
  "use strict";
  const Bytes = Uint8Array;
  const BlobType = Blob,
    blobType = Object.getOwnPropertyDescriptor(Blob.prototype, "type").get;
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
    if (ArrayBuffer.isView(value))
      return new Bytes(value.buffer, value.byteOffset, value.byteLength).slice();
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
  globalThis.Headers = Headers;
  globalThis.Response = Response;
  const prepareRequest = (input, init) => {
    const config = options();
    const url = new URL(String(input), config.baseURL).href;
    const method = String(init.method ?? "GET").toUpperCase();
    if ((method === "GET" || method === "HEAD") && init.body != null)
      throw new TypeError("GET/HEAD requests cannot have a body");
    const headers = new Headers(init.headers);
    const request = {
      ...config,
      method,
      mode: init.mode ?? "cors",
      credentials: init.credentials ?? "same-origin",
      redirect: init.redirect ?? "follow",
      headers: Object.fromEntries(headers),
    };
    if (init.body != null) request.body_bytes = Array.from(bytes(init.body));
    return { url, request };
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
    const { url, request } = prepareRequest(input, init);
    return networkResponse(await sendRequest(url, request, init), request);
  };
});

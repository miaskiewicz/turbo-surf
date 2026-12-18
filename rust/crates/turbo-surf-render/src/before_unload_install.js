const __beforeUnloadAdd = EventTarget.prototype.addEventListener;
const __beforeUnloadRemove = EventTarget.prototype.removeEventListener;
const __beforeUnloadApply = Reflect.apply;
const __beforeUnloadNoop = () => {};
const __beforeUnloadNativeOpen = Document.prototype.open;
const __beforeUnloadHost = __createBeforeUnloadHost(
  globalThis,
  __G.makeNativeFunction,
  (event) => ops.op_event_trust(event, -1),
  (event, target) => ops.op_dispatch_host_event(event, target),
  (body) => {
    // Native listener admission compiles this content attribute with its existing
    // owner-realm scope and CSP checks; no Function/eval fallback bypasses policy.
    __beforeUnloadApply(__beforeUnloadAdd, body, ["beforeunload", __beforeUnloadNoop]);
    __beforeUnloadApply(__beforeUnloadRemove, body, ["beforeunload", __beforeUnloadNoop]);
  },
);
__beforeUnloadHost.initialize();
ops.op_set_host_capabilities({
  beforeUnload: __beforeUnloadHost.fire,
  resetBeforeUnload: __beforeUnloadHost.reset,
  initializeBeforeUnload: __beforeUnloadHost.initialize,
});
// document.open clears Window listeners; keep the host slot in the same lifecycle.
for (const name of ["open", "write", "writeln"]) {
  const descriptor = Object.getOwnPropertyDescriptor(Document.prototype, name);
  const native = descriptor.value;
  descriptor.value = __G.makeNativeFunction(
    function (...args) {
      if (!ops.op_before_unload_document_allowed(this)) return name === "open" ? this : undefined;
      const result = __beforeUnloadApply(native, this, args);
      if (name !== "open" || result === this) ops.op_before_unload_reset(this);
      return result;
    },
    name,
    native.length,
  );
  Object.defineProperty(Document.prototype, name, descriptor);
}

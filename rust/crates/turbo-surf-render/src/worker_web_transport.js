(function (core, hostOps, install) {
  // Private worker bindings for the shared transport source. No DOM is created.
  const apply = Reflect.apply,
    define = Object.defineProperty;
  const Bytes = Uint8Array,
    PromiseType = Promise;
  const resolve = Promise.resolve,
    then = Promise.prototype.then;
  const mapGet = WeakMap.prototype.get,
    mapSet = WeakMap.prototype.set;
  const constructValue = Reflect.construct;
  const rawPromises = new WeakMap();
  const converters = Object.assign(Object.create(null), {
    op_wt_read: (result) => ({
      bytes: result.bytes === null ? null : new Bytes(result.bytes),
      code: result.code,
    }),
    op_wt_datagram_read: (result) => new Bytes(result),
  });
  const ops = new Proxy(hostOps, {
    get(target, name) {
      const operation = target[name],
        convert = converters[name];
      if (!convert) return operation;
      return (...args) => {
        const raw = apply(operation, target, args);
        const wrapped = apply(then, apply(resolve, PromiseType, [raw]), [convert]);
        apply(mapSet, rawPromises, [wrapped, raw]);
        return wrapped;
      };
    },
  });
  const runtime = {
    unrefOpPromise(promise) {
      core.unrefOpPromise(apply(mapGet, rawPromises, [promise]) ?? promise);
    },
  };
  const make = (body, name, length, construct = false) => {
    const fn = construct
      ? function (...args) {
          if (!new.target) throw new TypeError("Constructor requires 'new'");
          return constructValue(body, args, new.target);
        }
      : {
          [name](...args) {
            return apply(body, this, args);
          },
        }[name];
    define(fn, "name", { value: name, configurable: true });
    define(fn, "length", { value: length, configurable: true });
    return fn;
  };
  const defineInterface = (name, length, parent, construct) => {
    const constructor = make(construct, name, length, true);
    if (parent) {
      Object.setPrototypeOf(constructor.prototype, parent.prototype);
      Object.setPrototypeOf(constructor, parent);
    }
    define(constructor.prototype, Symbol.toStringTag, { value: name, configurable: true });
    define(constructor, "prototype", { writable: false });
    define(globalThis, name, { value: constructor, writable: true, configurable: true });
    return constructor;
  };

  install(globalThis, TypeError, runtime, { makeNativeFunction: make }, defineInterface, ops);
});

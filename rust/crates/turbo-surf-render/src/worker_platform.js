(function (core, ops, secure) {
  "use strict";
  const define = Object.defineProperty,
    create = Object.create,
    freeze = Object.freeze,
    keys = Object.keys,
    StringValue = String,
    NumberValue = Number,
    TypeErrorType = TypeError,
    apply = Reflect.apply,
    construct = Reflect.construct;
  const global = globalThis;
  const expose = (name, value) =>
    define(global, name, { value, writable: true, configurable: true });
  const globalValue = (name, value) =>
    define(global, name, {
      get() {
        if (this !== global) throw new TypeErrorType("Illegal invocation");
        return value;
      },
      enumerable: true,
      configurable: true,
    });
  const webidl = core.loadExtScript("ext:deno_webidl/00_webidl.js");
  const convertHints = webidl.converters["sequence<DOMString>"];
  const identity = () => {
    const fp = JSON.parse(ops.op_fingerprint());
    const ua = fp.userAgent ?? ops.op_user_agent();
    const major = StringValue(fp.chromeMajor ?? /Chrome\/(\d+)/.exec(ua)?.[1] ?? fp.defaultMajor);
    const languages = freeze([...(fp.languages ?? ["en-US", "en"])]);
    const data = {
      appCodeName: "Mozilla",
      appName: "Netscape",
      appVersion: ua.replace(/^Mozilla\//, ""),
      platform: fp.platform ?? "MacIntel",
      product: "Gecko",
      userAgent: ua,
      language: languages[0] || "en-US",
      languages,
      onLine: true,
      hardwareConcurrency: fp.hardwareConcurrency ?? 8,
    };
    return { fp, major, data };
  };
  const { fp, major, data } = identity();
  const platformObject = (value) => {
    const record = create(null);
    record.kind = "worker-platform";
    ops.op_interface_record_set(value, record);
    return value;
  };
  const branded = new WeakMap();
  const instance = (prototype) => {
    const value = create(prototype);
    branded.set(value, prototype);
    return platformObject(value);
  };
  const brand = (owner, prototype) => {
    if (branded.get(owner) !== prototype) throw new TypeErrorType("Illegal invocation");
  };
  const getter = (prototype, name, value) =>
    define(prototype, name, {
      get() {
        brand(this, prototype);
        return value;
      },
      enumerable: true,
      configurable: true,
    });
  class WorkerNavigator {
    constructor() {
      throw new TypeErrorType("Illegal constructor");
    }
  }
  define(WorkerNavigator.prototype, Symbol.toStringTag, {
    value: "WorkerNavigator",
    configurable: true,
  });
  for (const key of keys(data)) getter(WorkerNavigator.prototype, key, data[key]);
  if (secure) {
    const brands = JSON.parse(ops.op_browser_brands(NumberValue(major), major, false));
    const high = {
      architecture: fp.architecture,
      bitness: "64",
      model: "",
      platformVersion: fp.platformVersion,
      uaFullVersion: fp.fullVersion,
      fullVersionList: JSON.parse(ops.op_browser_brands(NumberValue(major), fp.fullVersion, true)),
      wow64: false,
      formFactors: ["Desktop"],
    };
    const low = { brands, mobile: false, platform: fp.uaPlatform ?? "macOS" };
    const clone = globalThis.structuredClone;
    class NavigatorUAData {
      constructor() {
        throw new TypeErrorType("Illegal constructor");
      }
      async getHighEntropyValues(hints) {
        brand(this, NavigatorUAData.prototype);
        if (!arguments.length) throw new TypeErrorType("Hints are required");
        const result = clone(low);
        for (const hint of convertHints(hints)) {
          const key = StringValue(hint);
          if (Object.hasOwn(high, key)) result[key] = clone(high[key]);
        }
        return result;
      }
      toJSON() {
        brand(this, NavigatorUAData.prototype);
        return clone(low);
      }
    }
    define(NavigatorUAData.prototype, Symbol.toStringTag, {
      value: "NavigatorUAData",
      configurable: true,
    });
    for (const key of keys(low)) {
      const value = low[key];
      getter(
        NavigatorUAData.prototype,
        key,
        typeof value === "object" ? freeze(value.map(freeze)) : value,
      );
    }
    expose("NavigatorUAData", NavigatorUAData);
    getter(WorkerNavigator.prototype, "userAgentData", instance(NavigatorUAData.prototype));
    getter(
      WorkerNavigator.prototype,
      "deviceMemory",
      fp.deviceMemory ?? ops.op_browser_device_memory(NumberValue(major)),
    );
  }
  expose("WorkerNavigator", WorkerNavigator);
  const navigator = instance(WorkerNavigator.prototype);
  globalValue("navigator", navigator);

  const Words = Uint32Array,
    floor = Math.floor,
    now = ops.op_now_perf,
    start = now(),
    epoch = ops.op_now_epoch();
  const writeTime = (buffer, milliseconds) => {
    const words = new Words(buffer.buffer, buffer.byteOffset, 2);
    words[0] = floor(milliseconds / 1000);
    words[1] = floor((milliseconds % 1000) * 1e6);
  };
  // Each worker owns a clock origin; Deno's default clock starts with the actor.
  ops.op_now = (buffer) => writeTime(buffer, now() - start);
  ops.op_time_origin = (buffer) => writeTime(buffer, epoch);
  core.loadExtScript("ext:deno_web/02_structured_clone.js").structuredClone =
    globalThis.structuredClone;
  const timeline = core.loadExtScript("ext:deno_web/15_performance.js");
  timeline.setTimeOrigin();
  for (const key of [
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PerformanceObserverEntryList",
  ])
    expose(key, timeline[key]);
  for (const name of ["mark", "measure"]) {
    const original = timeline.Performance.prototype[name];
    const wrapped = {
      [name](...args) {
        return platformObject(apply(original, this, args));
      },
    }[name];
    define(wrapped, "length", { value: original.length, configurable: true });
    define(timeline.Performance.prototype, name, {
      value: wrapped,
      writable: true,
      enumerable: true,
      configurable: true,
    });
  }
  const constructor = (name, prepare) => {
    const Original = timeline[name];
    const wrapped = new Proxy(Original, {
      construct(target, args, newTarget) {
        return platformObject(construct(target, prepare(args), newTarget));
      },
    });
    define(Original.prototype, "constructor", {
      value: wrapped,
      writable: true,
      configurable: true,
    });
    expose(name, wrapped);
  };
  constructor("PerformanceMark", (args) => args);
  constructor("PerformanceObserver", (args) => {
    const callback = webidl.converters.Function(args[0]);
    return [
      function (list, observer) {
        return apply(callback, this, [platformObject(list), observer]);
      },
    ];
  });
  globalValue("performance", platformObject(timeline.performance));
});

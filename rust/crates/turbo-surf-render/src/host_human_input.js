// Private bootstrap lexical binding. No page code can obtain this planner.
// eslint-disable-next-line no-unused-vars -- Called after source concatenation.
const createHostHumanInput = (query, bounds) => {
  const apply = Reflect.apply,
    descriptor = Object.getOwnPropertyDescriptor;
  const define = Object.defineProperty,
    keys = Object.keys;
  const string = String,
    round = Math.round,
    max = Math.max,
    isFinite = Number.isFinite;
  const codePointAt = String.prototype.codePointAt,
    fromCodePoint = String.fromCodePoint;
  const plans = createHumanInputPlans();
  const InputError = Error;
  const append = (array, value) =>
    define(array, array.length, {
      __proto__: null,
      value,
      writable: true,
      configurable: true,
      enumerable: true,
    });
  const own = (source) => {
    const result = { __proto__: null },
      names = keys(source);
    for (let i = 0; i < names.length; i++) result[names[i]] = descriptor(source, names[i]).value;
    return result;
  };
  function plan(raw, opts) {
    const planned = [];
    const wait = (ms) => {
      if (ms > 0) append(planned, { __proto__: null, wait: ms });
    };
    const mouse = (command) => {
      if (command.kind === "move" && (!isFinite(command.x) || !isFinite(command.y)))
        throw new InputError("Human pointer coordinates must be finite");
      command.steps = 1;
      command.button = "left";
      command.click_count = 1;
      command.delay_ms = 0;
      append(planned, { __proto__: null, mouse: command });
    };
    opts = own(opts);
    const target = (value) => {
      if (typeof value !== "string" || !value)
        throw new InputError("Native human input requires a CSS selector for this step");
      return value;
    };
    let x = opts.startX || 0,
      y = opts.startY || 0;
    wait(
      plans.delay(
        opts.startDelay === null || opts.startDelay === undefined ? 300 : opts.startDelay,
        opts.startJitter === null || opts.startJitter === undefined ? 500 : opts.startJitter,
      ),
    );
    mouse({ __proto__: null, kind: "move", x, y });
    for (let index = 0; index < raw.length; index++) {
      const step = own(raw[index]);
      if (step.move) {
        step.move = own(step.move);
        let rect = null;
        if (step.move.selector) {
          const el = query(step.move.selector);
          if (!el) throw new InputError("No element for human move: " + step.move.selector);
          rect = bounds(el);
        }
        const tx =
          step.move.toX === null || step.move.toX === undefined
            ? rect
              ? round(rect.left + rect.width / 2)
              : 0
            : step.move.toX;
        const ty =
          step.move.toY === null || step.move.toY === undefined
            ? rect
              ? round(rect.top + rect.height / 2)
              : 0
            : step.move.toY;
        if (!isFinite(tx) || !isFinite(ty))
          throw new InputError("Human pointer coordinates must be finite");
        let last = 0;
        const points = plans.path(x, y, tx, ty, "human");
        for (let pointIndex = 0; pointIndex < points.length; pointIndex++) {
          const point = points[pointIndex];
          wait(point.t - last);
          mouse({ __proto__: null, kind: "move", x: point.x, y: point.y });
          last = point.t;
        }
        x = tx;
        y = ty;
      } else if (step.click !== undefined) {
        if (step.click !== true) {
          const selector = target(step.click),
            el = query(selector);
          if (!el) throw new InputError("No element for human click: " + selector);
          const rect = bounds(el);
          x = round(rect.left + rect.width / 2);
          y = round(rect.top + rect.height / 2);
          mouse({ __proto__: null, kind: "move", x, y });
        }
        wait(plans.delay(60, 120));
        mouse({ __proto__: null, kind: "down" });
        wait(plans.delay(60, 80));
        mouse({ __proto__: null, kind: "up" });
      } else if (step.focus !== undefined) {
        append(planned, { __proto__: null, focus: target(step.focus) });
        wait(plans.delay(20, 60));
      } else if (step.type !== null && step.type !== undefined) {
        wait(plans.delay(120, 180));
        const text = string(step.type),
          typing = plans.typePlan(text, 0),
          timing = [];
        let previous = 0,
          offset = 0;
        for (let textIndex = 0; textIndex < text.length; ) {
          const code = apply(codePointAt, text, [textIndex]);
          const char = fromCodePoint(code);
          textIndex += char.length;
          const down = typing.events[offset * 5].ts;
          offset += char.length;
          const up = typing.events[offset * 5 - 1].ts;
          append(timing, { __proto__: null, delay: max(0, down - previous), dwell: up - down });
          previous = up;
        }
        append(planned, { __proto__: null, inputGuard: { __proto__: null, begin: text } });
        append(planned, { __proto__: null, type: text, keyTiming: timing });
      } else if (step.press !== null && step.press !== undefined) {
        const key = string(step.press),
          pressing = plans.pressPlan(key, 0),
          down = pressing.events[0].ts;
        wait(down);
        append(planned, {
          __proto__: null,
          press: key,
          keyDwell: pressing.end - down,
          keyInfo: pressing.events[0].props,
        });
      } else if (step.blur) {
        append(planned, { __proto__: null, blur: true });
        wait(plans.delay(10, 40));
      } else if (step.wait !== null && step.wait !== undefined) {
        wait(step.wait);
      } else {
        throw new InputError("Unsupported native human input step");
      }
    }
    append(planned, { __proto__: null, blur: true });
    return planned;
  }
  return plan;
};

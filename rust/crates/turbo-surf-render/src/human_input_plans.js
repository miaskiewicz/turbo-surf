const humanBezier = (p0, p1, p2, p3, t) => {
  const m = 1 - t;
  return m * m * m * p0 + 3 * m * m * t * p1 + 3 * m * t * t * p2 + t * t * t * p3;
};
// Pure motion plans. Both installers call this before dispatch.
// eslint-disable-next-line no-unused-vars -- Called after source concatenation.
const createHumanInputPlans = () => {
  const { random: rand, sqrt, log, cos, hypot, pow, max, round, PI } = Math;
  const apply = Reflect.apply,
    define = Object.defineProperty,
    string = String;
  const toUpperCase = String.prototype.toUpperCase,
    charCodeAt = String.prototype.charCodeAt;
  const exec = RegExp.prototype.exec;
  const upper = (value) => apply(toUpperCase, value, []);
  const codeAt = (value) => apply(charCodeAt, value, [0]);
  const matches = (expression, value) => apply(exec, expression, [value]) !== null;
  const append = (array, value) =>
    define(array, array.length, {
      __proto__: null,
      value,
      writable: true,
      configurable: true,
      enumerable: true,
    });
  // Gaussian noise (Box–Muller) — real cursor coordinates jitter, they don't lie on an ideal curve.
  const gauss = (sd) => {
    let u = 0,
      v = 0;
    while (!u) u = rand();
    while (!v) v = rand();
    return sd * sqrt(-2 * log(u)) * cos(2 * PI * v);
  };
  const ease = (u) => (u < 0.5 ? 2 * u * u : 1 - pow(-2 * u + 2, 2) / 2); // ease-in-out (velocity)

  // Generate an ordered [{x,y,t}] path from A to B. Sampled the way a real browser samples a
  // pointer GESTURE: NOT one event per pixel/ms, but a coordinate read every ~12ms (± a few ms
  // stddev) along the trajectory — so inter-event Δt clusters near the ~10–15ms sampling rate and
  // SPEED shows up as distance-per-sample (small near the ends, large mid-flight), not as Δt.
  // `t` is an origin-relative ms offset from gesture start. mode: "straight" | "human".
  function path(ax, ay, bx, by, mode) {
    const dist = hypot(bx - ax, by - ay) || 1;
    // Gesture duration scales with distance (a longer throw takes longer), human range.
    const dur = mode === "human" ? 120 + dist * (0.7 + rand() * 0.6) : max(50, dist * 0.5);
    let c1x, c1y, c2x, c2y;
    if (mode === "human") {
      const nx = -(by - ay) / dist,
        ny = (bx - ax) / dist; // unit normal to A→B
      const bow = (rand() * 0.5 + 0.15) * dist * (rand() < 0.5 ? -1 : 1); // arc height, either side
      c1x = ax + (bx - ax) / 3 + nx * bow * 0.7;
      c1y = ay + (by - ay) / 3 + ny * bow * 0.7;
      c2x = ax + (2 * (bx - ax)) / 3 + nx * bow;
      c2y = ay + (2 * (by - ay)) / 3 + ny * bow;
    } else {
      c1x = ax + (bx - ax) / 3;
      c1y = ay + (by - ay) / 3;
      c2x = ax + (2 * (bx - ax)) / 3;
      c2y = ay + (2 * (by - ay)) / 3;
    }
    const pts = [];
    let t = 0;
    while (t < dur) {
      const u = t / dur;
      const e = mode === "human" ? ease(u) : u; // ease → varying speed
      let x = humanBezier(ax, c1x, c2x, bx, e),
        y = humanBezier(ay, c1y, c2y, by, e);
      if (mode === "human" && t > 0) {
        x += gauss(1.2);
        y += gauss(1.2);
      }
      append(pts, { x: round(x), y: round(y), t: round(t * 10) / 10 });
      // Browser pointer sampling interval: ~12ms with a few ms of stddev, floored so it never
      // degenerates to a per-ms firehose.
      t += max(6, 12 + gauss(2.5));
    }
    // Final sample lands on B. Its timestamp must be STRICTLY greater than the last loop
    // sample's: the loop's last point sits just under `dur`, and rounding both to 0.1ms can
    // collide (dur - t_last < 0.05 → equal rounded t → a duplicate/non-increasing timestamp).
    // Clamp to last + 0.1ms so pointer timestamps are always strictly monotonic.
    const lastTime = pts.length ? pts[pts.length - 1].t : 0;
    append(pts, { x: bx, y: by, t: max(round(dur * 10) / 10, lastTime + 0.1) });
    if (mode === "human" && rand() < 0.6) {
      // overshoot + settle
      let tt = dur + max(6, 12 + gauss(2.5));
      append(pts, { x: round(bx + gauss(3)), y: round(by + gauss(3)), t: round(tt * 10) / 10 });
      tt += 16 + rand() * 12;
      append(pts, { x: bx, y: by, t: round(tt * 10) / 10 });
    }
    return pts;
  }

  // A jittered programmatic delay: base ms plus a random offset in [0, jitter]. Humans don't
  // react instantly (bots fire at t=0) — used as the START delay before an interaction, and as
  // the reaction gap between move-end and click.
  const delay = (base, jitter) => max(0, (base || 0) + rand() * (jitter || 0));

  // Human keyboard timeline: for each character emit keydown → keypress → input → keyup, spaced
  // by a realistic inter-key gap (dwell + flight). Gap ~90–170ms, +extra after space/punctuation,
  // with an occasional "think" pause; each key is held ~40–90ms (keydown→keyup). `base` is the
  // origin-relative ms at which typing starts. Returns { events:[{name,type,props,ts}], end }.
  // Realistic KeyboardEvent init for a character or named key. Real Chrome events carry
  // key/code/keyCode/which (plus location) — a `{key}`-only event is a tell (BotGuard reads
  // keyCode/code). `code` is the physical key ("KeyR"/"Digit1"/"Enter"/"Space"); keyCode/which
  // are the legacy numeric codes (kept equal, as Chrome does).
  function keyInfo(ch) {
    const NAMED = {
      __proto__: null,
      Enter: { code: "Enter", keyCode: 13 },
      Tab: { code: "Tab", keyCode: 9 },
      Backspace: { code: "Backspace", keyCode: 8 },
      Escape: { code: "Escape", keyCode: 27 },
      " ": { code: "Space", keyCode: 32 },
    };
    if (NAMED[ch])
      return {
        key: ch === " " ? " " : ch,
        code: NAMED[ch].code,
        keyCode: NAMED[ch].keyCode,
        which: NAMED[ch].keyCode,
      };
    let code;
    if (matches(/[a-z]/i, ch)) code = "Key" + upper(ch);
    else if (matches(/[0-9]/, ch)) code = "Digit" + ch;
    else code = "";
    const kc = ch.length === 1 ? codeAt(upper(ch)) : 0;
    return { key: ch, code, keyCode: kc, which: kc };
  }

  function typePlan(text, base) {
    const events = [];
    let t = base || 0;
    const s = string(text);
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      let gap = 90 + rand() * 80; // base inter-key flight
      if (i > 0 && (s[i - 1] === " " || matches(/[.,!?;:]/, s[i - 1]))) gap += 60 + rand() * 90;
      if (rand() < 0.06) gap += 250 + rand() * 450; // occasional hesitation
      t += gap;
      const hold = 40 + rand() * 50; // key dwell time
      const k = keyInfo(ch);
      // Full per-character sequence a browser fires for a printable key: keydown → keypress →
      // beforeinput → input → keyup, each with the real key identifiers.
      append(events, { name: "KeyboardEvent", type: "keydown", props: k, ts: round(t * 10) / 10 });
      append(events, {
        name: "KeyboardEvent",
        type: "keypress",
        props: { key: k.key, code: k.code, keyCode: k.which, which: k.which, charCode: k.which },
        ts: round((t + 1) * 10) / 10,
      });
      append(events, {
        name: "InputEvent",
        type: "beforeinput",
        props: { data: ch, inputType: "insertText" },
        ts: round((t + 1.5) * 10) / 10,
      });
      append(events, {
        name: "InputEvent",
        type: "input",
        props: { data: ch, inputType: "insertText" },
        ts: round((t + 2) * 10) / 10,
      });
      append(events, {
        name: "KeyboardEvent",
        type: "keyup",
        props: k,
        ts: round((t + hold) * 10) / 10,
      });
    }
    return { events, end: t };
  }

  // A single named-key press (e.g. "Enter") — keydown → keypress (for keys that produce one) →
  // keyup, with the real key identifiers. Returns { events, end } like typePlan.
  function pressPlan(keyName, base) {
    const t = (base || 0) + 30 + rand() * 40; // reaction before the press
    const k = keyInfo(keyName);
    const hold = 40 + rand() * 50;
    const events = [{ name: "KeyboardEvent", type: "keydown", props: k, ts: round(t * 10) / 10 }];
    // keypress fires for Enter + printable keys (not for Tab/Escape/arrows).
    if (keyName === "Enter" || k.key.length === 1) {
      append(events, {
        name: "KeyboardEvent",
        type: "keypress",
        props: {
          key: k.key,
          code: k.code,
          keyCode: k.which,
          which: k.which,
          charCode: keyName === "Enter" ? 13 : k.which,
        },
        ts: round((t + 1) * 10) / 10,
      });
    }
    append(events, {
      name: "KeyboardEvent",
      type: "keyup",
      props: k,
      ts: round((t + hold) * 10) / 10,
    });
    return { events, end: t + hold };
  }

  return { __proto__: null, path, typePlan, pressPlan, keyInfo, delay };
};

const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const source = fs.readFileSync(
  process.env.CANVAS_HOST_SOURCE ||
    require("node:path").join(
      __dirname,
      "../rust/crates/turbo-surf-render/src/canvas_capture_host.js",
    ),
  "utf8",
);
const context = vm.createContext({});
vm.runInContext(source, context);
const create = context.__createCanvasCapturePump;
class Reference {
  static entries = [];
  constructor(value) {
    this.value = value;
    Reference.entries.push(this);
  }
  deref() {
    return this.value;
  }
}
function realm() {
  const pending = [],
    pulls = [],
    shown = [],
    closed = [],
    errors = [];
  const host = {
    selectedCanvasTrack: (video) => video.track,
    isCanvasVideoActive: (video) => video.playing || !video.presented,
    takeCanvasFrame(track, time) {
      pulls.push([track, time]);
      return track.frame;
    },
    presentCanvasFrame(video, track, frame, time) {
      shown.push([video, track, frame, time]);
      if (video.fail) throw new Error("sink failed");
      if (!video.reject) video.presented = true;
      return !video.reject;
    },
  };
  host.surfCapturePump = create(
    host,
    (track) => track.source,
    (fn) => pending.push(fn),
    (frame) => {
      closed.push(frame);
      if (frame.failClose) throw new Error("close failed");
    },
    Reference,
    (error) => errors.push(error),
    () => 77.5,
  );
  return {
    host,
    pending,
    pulls,
    shown,
    closed,
    errors,
    run(time = 1.25) {
      const fn = pending.shift();
      assert.ok(fn);
      fn(time);
    },
  };
}
test("one source frame fans out across sink documents and closes once", () => {
  const a = realm(),
    b = realm(),
    c = realm();
  const track = { source: a.host, frame: {} };
  const one = { track },
    two = { track };
  b.host.surfCapturePump.notify("video", one);
  c.host.surfCapturePump.notify("video", two);
  b.host.surfCapturePump.notify("video", one);
  assert.equal(a.pending.length, 1);
  a.run();
  assert.deepEqual(a.pulls, [[track, 1250]]);
  assert.equal(b.shown.length, 1);
  assert.equal(c.shown.length, 1);
  assert.equal(b.shown[0][2], c.shown[0][2]);
  assert.equal(b.shown[0][3], 77.5);
  assert.deepEqual(a.closed, [track.frame]);
  assert.equal(a.pending.length, 0);
});
test("play ticks; paused, detached and source switches stop", () => {
  const a = realm(),
    b = realm();
  const t = { source: a.host, frame: {} },
    t2 = { source: b.host, frame: {} };
  const v = { track: t, playing: true },
    w = { track: t2 };
  a.host.surfCapturePump.notify("track", t);
  assert.equal(a.pending.length, 0);
  a.host.surfCapturePump.notify("video", v);
  a.run();
  assert.equal(a.pending.length, 1);
  v.playing = false;
  a.run();
  assert.equal(a.pending.length, 0);
  a.host.surfCapturePump.notify("stop", t);
  a.run();
  v.track = t2;
  v.presented = false;
  a.host.surfCapturePump.notify("video", v);
  b.host.surfCapturePump.notify("video", w);
  a.run();
  assert.equal(a.pending.length, 0);
  b.run();
  assert.equal(b.shown.length, 1);
  assert.equal(a.shown.at(-1)[1], t2);
  v.track = null;
  w.track = null;
  b.host.surfCapturePump.notify("video", w);
  b.run();
  assert.equal(b.pending.length, 0);
});
test("clones keep separate frame state and unavailable frames never present", () => {
  const a = realm(),
    t = { source: a.host, frame: {} },
    clone = { source: a.host, frame: null };
  a.host.surfCapturePump.notify("video", { track: t });
  a.host.surfCapturePump.notify("video", { track: clone });
  a.run();
  assert.equal(a.pulls.length, 2);
  assert.equal(a.shown.length, 1);
  assert.equal(a.closed.length, 1);
});
test("retire cancels queued steps and all later registration", () => {
  const a = realm(),
    t = { source: a.host, frame: {} };
  a.host.surfCapturePump.notify("video", { track: t });
  a.host.surfCapturePump.notify("retire");
  a.run();
  assert.equal(a.pulls.length, 0);
  a.host.surfCapturePump.notify("video", { track: t });
  a.host.surfCapturePump.register({}, {});
  assert.equal(a.pending.length, 0);
});
test("dead weak sink and owner entries are pruned and may register again", () => {
  const a = realm(),
    t = { source: a.host, frame: {} },
    video = { track: t };
  let start = Reference.entries.length;
  a.host.surfCapturePump.notify("video", video);
  Reference.entries[start + 1].value = undefined;
  a.run();
  assert.equal(a.pulls.length, 0);
  a.host.surfCapturePump.notify("video", video);
  a.run();
  assert.equal(a.pulls.length, 1);
  start = Reference.entries.length;
  a.host.surfCapturePump.notify("video", { track: t });
  Reference.entries[start].value = undefined;
  a.run();
  assert.equal(a.pulls.length, 1);
});
test("bad first sink never poisons good cross-document sink or its clock", () => {
  const a = realm(),
    b = realm(),
    c = realm(),
    t = { source: a.host, frame: {} };
  b.host.surfCapturePump.notify("video", { track: t, fail: true });
  const good = { track: t, playing: true };
  c.host.surfCapturePump.notify("video", good);
  a.run();
  assert.equal(a.pulls.length, 1);
  assert.equal(c.shown.length, 1);
  assert.equal(a.closed.length, 1);
  assert.equal(a.errors.length, 1);
  a.run();
  assert.equal(c.shown.length, 2);
  good.playing = false;
  a.run();
  assert.equal(a.pending.length, 0);
});
test("explicit rejection and close failure report once and do not wedge other tracks", () => {
  const a = realm(),
    t = { source: a.host, frame: { failClose: true } },
    u = { source: a.host, frame: {} };
  a.host.surfCapturePump.notify("video", { track: t, reject: true });
  a.host.surfCapturePump.notify("video", { track: u });
  a.run();
  assert.equal(a.closed.length, 2);
  assert.equal(a.errors.length, 2);
  assert.equal(a.pending.length, 0);
});
const mediaSource = fs.readFileSync(
  process.env.CANVAS_MEDIA_SOURCE ||
    require("node:path").join(
      __dirname,
      "../rust/crates/turbo-surf-render/src/canvas_media_stubs.js",
    ),
  "utf8",
);
test("PiP preserves native methods and rejects without a platform window", async () => {
  const absent = vm.createContext({});
  vm.runInContext(mediaSource, absent);
  const native = () => "native",
    owner = { requestPictureInPicture: native };
  const nativeContext = vm.createContext({ HTMLVideoElement: { prototype: owner } });
  vm.runInContext(mediaSource, nativeContext);
  assert.equal(owner.requestPictureInPicture, native);
  const installed = vm.createContext({ HTMLVideoElement: { prototype: {} }, DOMException });
  vm.runInContext(mediaSource, installed);
  await assert.rejects(installed.HTMLVideoElement.prototype.requestPictureInPicture(), {
    name: "InvalidStateError",
  });
  const descriptor = Object.getOwnPropertyDescriptor(
    installed.HTMLVideoElement.prototype,
    "requestPictureInPicture",
  );
  assert.equal(descriptor.enumerable, true);
  assert.equal(descriptor.configurable, true);
  assert.equal(descriptor.writable, true);
  if (process.env.CANVAS_MEDIA_COVERAGE_OUT)
    fs.writeFileSync(
      process.env.CANVAS_MEDIA_COVERAGE_OUT,
      JSON.stringify([absent.__coverage__, nativeContext.__coverage__, installed.__coverage__]),
    );
});
const imageContext = vm.createContext({});
const imageSource = fs.readFileSync(
  process.env.CANVAS_IMAGE_SOURCE ||
    require("node:path").join(
      __dirname,
      "../rust/crates/turbo-surf-render/src/canvas_image_host.js",
    ),
  "utf8",
);
vm.runInContext(imageSource, imageContext);
test("image pixels decode only on genuine current source demand", () => {
  const image = {},
    calls = [],
    states = new WeakMap();
  const rgba = { width: 1, height: 1, rgba: [255, 0, 0, 255] };
  let networkResult = rgba,
    dataResult = rgba;
  const resolve = imageContext.__createCanvasImageResolver(
    (image) => states.get(image),
    (...args) => {
      calls.push(args);
      return networkResult;
    },
    (source) => {
      calls.push(source);
      return dataResult;
    },
    Uint8Array,
  );
  assert.equal(calls.length, 0);
  assert.equal(resolve(image, "/pixel"), null);
  states.set(image, { currentSrc: "/pixel", dataSource: null, assetToken: 7 });
  assert.equal(resolve(image, "/old"), null);
  assert.equal(calls.length, 0);
  const result = resolve(image, "/pixel");
  assert.deepEqual(Array.from(result.rgba), [255, 0, 0, 255]);
  assert.equal(result.width, 1);
  assert.equal(result.height, 1);
  assert.equal(Object.getPrototypeOf(result), null);
  assert.deepEqual(calls, [[image, 7, "/pixel"]]);
  networkResult = null;
  assert.equal(resolve(image, "/pixel"), null);
  states.set(image, { currentSrc: "data:pixel", dataSource: "data:pixel", assetToken: 0 });
  assert.deepEqual(Array.from(resolve(image, "data:pixel").rgba), [255, 0, 0, 255]);
  assert.equal(calls.at(-1), "data:pixel");
  dataResult = null;
  assert.equal(resolve(image, "data:pixel"), null);
});
if (process.env.CANVAS_IMAGE_COVERAGE_OUT)
  process.on("exit", () =>
    fs.writeFileSync(
      process.env.CANVAS_IMAGE_COVERAGE_OUT,
      JSON.stringify(imageContext.__coverage__),
    ),
  );
if (process.env.CANVAS_COVERAGE_OUT)
  process.on("exit", () =>
    fs.writeFileSync(process.env.CANVAS_COVERAGE_OUT, JSON.stringify(context.__coverage__)),
  );

test("paused first-frame notification cannot duplicate a sink", () => {
  const a = realm(),
    track = { source: a.host, frame: {} },
    video = { track };
  const present = a.host.presentCanvasFrame;
  let previous,
    attempts = 0;
  a.host.presentCanvasFrame = (sink, source, frame, time) => {
    attempts++;
    if (previous === frame) return false;
    const first = !sink.presented;
    const accepted = present(sink, source, frame, time);
    previous = frame;
    if (first && !sink.playing) a.host.surfCapturePump.notify("video", sink);
    return accepted;
  };
  a.host.surfCapturePump.notify("video", video);
  a.run();
  while (a.pending.length) a.run();
  const before = attempts;
  track.frame = {};
  video.playing = true;
  a.host.surfCapturePump.notify("video", video);
  a.run();
  assert.equal(attempts - before, 1);
  assert.equal(a.errors.length, 0);
});
test("reentrant same-document source change keeps one future registration", () => {
  const a = realm(),
    old = { source: a.host, frame: {} },
    next = { source: a.host, frame: {} };
  const video = { track: old, playing: true },
    present = a.host.presentCanvasFrame;
  let switched = false;
  a.host.presentCanvasFrame = (...args) => {
    if (!switched) {
      switched = true;
      video.track = next;
      a.host.surfCapturePump.notify("video", video);
      return false;
    }
    return present(...args);
  };
  a.host.surfCapturePump.notify("video", video);
  a.run();
  assert.equal(a.shown.length, 0);
  assert.equal(a.pending.length, 1);
  a.run();
  assert.equal(a.shown.length, 1);
  assert.equal(a.shown[0][1], next);
});
test("new sinks registered during presentation wait for the next render batch", () => {
  const a = realm(),
    track = { source: a.host, frame: {} };
  const first = { track, playing: true },
    second = { track, playing: true };
  const present = a.host.presentCanvasFrame;
  let registered = false;
  a.host.presentCanvasFrame = (...args) => {
    if (!registered) {
      registered = true;
      a.host.surfCapturePump.notify("video", second);
    }
    return present(...args);
  };
  a.host.surfCapturePump.notify("video", first);
  a.run();
  assert.equal(a.shown.length, 1);
  a.run();
  assert.equal(a.shown.length, 3);
});
test("retirement during presentation cannot resurrect or visit remaining sinks", () => {
  const a = realm(),
    track = { source: a.host, frame: {} };
  const first = { track, playing: true },
    second = { track, playing: true };
  const present = a.host.presentCanvasFrame;
  a.host.presentCanvasFrame = (...args) => {
    a.host.surfCapturePump.notify("retire");
    return present(...args);
  };
  a.host.surfCapturePump.notify("video", first);
  a.host.surfCapturePump.notify("video", second);
  a.run();
  assert.equal(a.shown.length, 1);
  assert.equal(a.closed.length, 1);
  assert.equal(a.pending.length, 0);
  a.host.surfCapturePump.notify("video", first);
  assert.equal(a.pending.length, 0);
});

test("stream mutation reroutes a playing sink to the newly selected source document", () => {
  const a = realm(),
    b = realm(),
    c = realm();
  const old = { source: a.host, frame: {} },
    next = { source: c.host, frame: {} };
  const stream = { tracks: [old] },
    video = { stream, playing: true };
  b.host.selectedCanvasTrack = (sink) => sink.stream.tracks[0] || null;
  b.host.surfCapturePump.notify("video", video);
  a.run();
  assert.equal(b.shown.length, 1);
  stream.tracks.splice(0, 1, next);
  // The producer's MediaStream add/remove operation emits stream, not video.
  a.host.surfCapturePump.notify("stream", stream);
  a.run();
  assert.equal(a.pending.length, 0);
  assert.equal(c.pulls.length, 0);
  assert.equal(c.pending.length, 1);
  c.run();
  assert.equal(c.pulls[0][0], next);
  assert.equal(b.shown.length, 2);
  assert.equal(b.shown[1][1], next);
});
test("source handoff drops unavailable, foreign-uninstalled and retired hosts", () => {
  const retired = realm();
  retired.host.surfCapturePump.notify("retire");
  for (const source of [null, {}, retired.host]) {
    const a = realm(),
      b = realm(),
      old = { source: a.host, frame: {} };
    const video = { track: old, playing: true };
    b.host.surfCapturePump.notify("video", video);
    a.run();
    video.track = { source, frame: {} };
    a.host.surfCapturePump.notify("stream", {});
    a.run();
    assert.equal(b.shown.length, 1);
    assert.equal(a.pending.length, 0);
    assert.equal(b.pending.length, 0);
    assert.equal(a.errors.length, 0);
  }
  assert.equal(retired.pending.length, 0);
});

test("native image byte arrays ignore guest Array iterators", () => {
  const sandbox = vm.createContext({});
  vm.runInContext(imageSource, sandbox);
  vm.runInContext(
    `
    const state = {currentSrc:'/red',dataSource:null,assetToken:1};
    const resolve = __createCanvasImageResolver(
      () => state,
      () => ({width:1,height:1,rgba:[255,0,0,255]}),
      () => null,
      Uint8Array,
    );
    globalThis.iteratorCalls=0;
    Array.prototype[Symbol.iterator]=function*(){
      iteratorCalls++;yield 0;yield 0;yield 255;yield 255;
    };
    globalThis.result=resolve({},'/red');
  `,
    sandbox,
  );
  assert.deepEqual(Array.from(sandbox.result.rgba), [255, 0, 0, 255]);
  assert.equal(sandbox.iteratorCalls, 0);
});

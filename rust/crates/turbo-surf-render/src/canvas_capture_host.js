// Each source document owns its render clock and weak sink registrations.
function __createCanvasCapturePump(
  host,
  sourceHost,
  schedule,
  closeFrame,
  WeakReference,
  reportError,
  sinkNow,
) {
  const deref = WeakReference.prototype.deref;
  const apply = Reflect.apply,
    floor = Math.floor;
  const known = new WeakMap(),
    get = WeakMap.prototype.get,
    set = WeakMap.prototype.set;
  const FrameMap = Map,
    frameGet = Map.prototype.get,
    frameSet = Map.prototype.set,
    frameHas = Map.prototype.has;
  const route = { __proto__: null, host, sourceHost, sinkNow };
  let sinks = [],
    queued = false,
    retired = false,
    ticking = false;
  function read(reference) {
    return apply(deref, reference, []);
  }
  function request() {
    if (retired || queued || (!sinks.length && !ticking)) return;
    queued = true;
    schedule(tick);
  }
  function register(owner, video) {
    if (retired) return;
    let entry = apply(get, known, [video]);
    if (!entry) {
      entry = {
        __proto__: null,
        video: new WeakReference(video),
        owner: null,
        active: false,
        listed: false,
      };
      apply(set, known, [video, entry]);
    }
    entry.owner = new WeakReference(owner);
    // Presentation may synchronously register this same sink again.
    entry.active = true;
    if (!entry.listed) {
      entry.listed = true;
      sinks[sinks.length] = entry;
    }
    request();
  }
  function visit(entry, now, byTrack, frames) {
    entry.active = false;
    const video = read(entry.video),
      owner = read(entry.owner);
    if (!video || !owner) return false;
    const track = owner.host.selectedCanvasTrack(video);
    if (!track) return false;
    const source = owner.sourceHost(track);
    if (source !== host) {
      const next = source && source.surfCapturePump;
      if (next) next.register(owner, video);
      return false;
    }
    if (!owner.host.isCanvasVideoActive(video)) {
      entry.active = true;
      return false;
    }
    let frame;
    if (apply(frameHas, byTrack, [track])) frame = apply(frameGet, byTrack, [track]);
    else {
      apply(frameSet, byTrack, [track, null]);
      frame = host.takeCanvasFrame(track, floor(now * 1000));
      apply(frameSet, byTrack, [track, frame]);
      frames[frames.length] = frame;
    }
    if (frame && !owner.host.presentCanvasFrame(video, track, frame, owner.sinkNow())) {
      reportError("Canvas frame presentation rejected");
      return false;
    }
    const playing = owner.host.isCanvasVideoActive(video);
    entry.active = true;
    return playing;
  }
  function tick(now) {
    queued = false;
    if (retired) return;
    ticking = true;
    // New sinks wait for the next render batch.
    const current = sinks;
    sinks = [];
    const live = [],
      byTrack = new FrameMap(),
      frames = [];
    let playing = false;
    try {
      for (let i = 0; i < current.length && !retired; i++) {
        const entry = current[i];
        try {
          if (visit(entry, now, byTrack, frames)) playing = true;
        } catch (error) {
          reportError(error);
        }
        if (entry.active) live[live.length] = entry;
        else entry.listed = false;
      }
    } finally {
      ticking = false;
      for (let i = 0; i < frames.length; i++) {
        if (!frames[i]) continue;
        try {
          closeFrame(frames[i]);
        } catch (error) {
          reportError(error);
        }
      }
    }
    if (retired) return;
    for (let i = 0; i < sinks.length; i++) live[live.length] = sinks[i];
    sinks = live;
    if (playing) request();
  }
  function notify(kind, value) {
    if (kind === "retire") {
      retired = true;
      sinks = [];
      return;
    }
    if (retired) return;
    if (kind === "video") {
      const track = host.selectedCanvasTrack(value);
      const source = track && sourceHost(track);
      if (source) source.surfCapturePump.register(route, value);
    }
    request();
  }
  return { __proto__: null, notify, register };
}

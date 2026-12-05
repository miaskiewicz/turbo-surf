// Diagnostic only. Frozen identity-diff results and gates stay exact.
import { isDeepStrictEqual } from "node:util";
import { createHash } from "node:crypto";

const weightValid = (weight) => Number.isInteger(weight) && weight >= 1 && weight <= 256;
const streamValid = (id) => Number.isInteger(id) && id > 0 && id < 2 ** 31 && id % 2 === 1;

function statesValid(snapshot) {
  if (!Array.isArray(snapshot.streams)) return false;
  const ids = new Set();
  return snapshot.streams.every((stream) => {
    const valid =
      stream.connection === snapshot.connection &&
      streamValid(stream.streamId) &&
      stream.streamId < snapshot.streamId &&
      !ids.has(stream.streamId) &&
      weightValid(stream.weight) &&
      typeof stream.closed === "boolean";
    ids.add(stream.streamId);
    return valid;
  });
}

function snapshotValid(snapshot) {
  return (
    typeof snapshot.connection === "string" &&
    snapshot.connection.length > 0 &&
    streamValid(snapshot.streamId) &&
    weightValid(snapshot.weight) &&
    Number.isInteger(snapshot.dependency) &&
    snapshot.dependency >= 0 &&
    snapshot.dependency < 2 ** 31 &&
    statesValid(snapshot)
  );
}

function expectedParent(snapshot) {
  let parent = { streamId: 0, weight: 257 };
  for (const stream of snapshot.streams) {
    if (stream.closed || stream.weight < snapshot.weight) continue;
    if (
      stream.weight < parent.weight ||
      (stream.weight === parent.weight && stream.streamId > parent.streamId)
    )
      parent = stream;
  }
  return parent.streamId;
}

/** A mutex-held/client-receive snapshot, never a server EOS-write inference. */
export function checkPriorityDispatch(snapshot, expected) {
  if (!snapshotValid(snapshot)) return { issues: ["invalid-snapshot"] };
  const dependency = expectedParent(snapshot);
  const issues = [];
  if (snapshot.weight !== expected.weight) issues.push("weight");
  if (snapshot.exclusive !== expected.exclusive) issues.push("exclusive");
  if (snapshot.dependency !== dependency) issues.push("dependency");
  return { issues, expectedDependency: dependency, observedDependency: snapshot.dependency };
}

const hashValid = (hash) => typeof hash === "string" && /^[a-f0-9]{64}$/.test(hash);

function pinsValid(pins) {
  return (
    pins != null &&
    hashValid(pins.producerSha256) &&
    hashValid(pins.artifactSha256) &&
    hashValid(pins.eventsSha256) &&
    typeof pins.identity === "string" &&
    pins.identity.length > 0 &&
    Object.keys(pins.collector ?? {}).length === 4 &&
    Object.values(pins.collector).every(hashValid)
  );
}

/** Raw artifact and producer hashes must also be verified by the capture reader. */
export function assessPriorityTrace(strict, trace, expectedPins) {
  const eventsSha256 = createHash("sha256").update(JSON.stringify(trace.events)).digest("hex");
  const sourceBound =
    pinsValid(expectedPins) &&
    isDeepStrictEqual(trace.pins, expectedPins) &&
    eventsSha256 === expectedPins.eventsSha256;
  const checked = sourceBound ? checkColdPagePriorityEvents(trace.events) : null;
  return {
    strict: structuredClone(strict),
    diagnostic: {
      equivalent: false,
      scope: "instrumented-cold-page-dispatches-only",
      sourceBound,
      failures: checked ? checked.issues.length : 1,
      dispatches: checked ? checked.dispatches : [],
    },
  };
}

// Authored cold-page actions and Chrome's independently measured priority bands.
export const COLD_PRIORITIES = Object.freeze({
  "nav#GET": 256,
  "style#GET": 256,
  "script#GET": 220,
  "module#GET": 220,
  "img#GET": 147,
  "iframe#GET": 256,
  "fetch#GET": 220,
  "font-style#GET": 256,
  "fetch-post#POST": 220,
  "font#GET": 256,
  "fetch-cors#GET": 220,
  "fetch-preflight#OPTIONS": 220,
  "fetch-preflight#PUT": 220,
  "xhr#GET": 220,
  "form-post#POST": 256,
  "click-nav#GET": 256,
});

function dispatchState(event, streams) {
  return {
    ...event,
    streams: [...streams.values()]
      .filter((stream) => stream.connection === event.connection)
      .map((stream) => ({ ...stream, closed: stream.localEnd && stream.remoteEnd })),
  };
}

function recordDispatch(event, streams) {
  const expected = {
    weight: Object.hasOwn(COLD_PRIORITIES, event.key) ? COLD_PRIORITIES[event.key] : 220,
    exclusive: true,
  };
  const row = { ...checkPriorityDispatch(dispatchState(event, streams), expected), key: event.key };
  if (!Object.hasOwn(COLD_PRIORITIES, event.key) && event.key !== "favicon#GET")
    row.issues.push("unexpected-request");
  if (typeof event.fin !== "boolean") row.issues.push("invalid-fin");
  streams.set(`${event.connection}:${event.streamId}`, {
    connection: event.connection,
    streamId: event.streamId,
    weight: event.weight,
    localEnd: event.fin,
    remoteEnd: false,
  });
  return row;
}

function recordEnd(event, streams) {
  const stream = streams.get(`${event.connection}:${event.streamId}`);
  if (!stream) return "unknown-stream";
  const fields = { "send-end": "localEnd", "recv-end": "remoteEnd" };
  if (["reset", "closed"].includes(event.type)) stream.localEnd = stream.remoteEnd = true;
  else if (Object.hasOwn(fields, event.type)) stream[fields[event.type]] = true;
  else return "unknown-event";
}

/** Reconstruct every scoped stream; callers cannot supply closed/live flags. */
export function checkColdPagePriorityEvents(events) {
  const streams = new Map();
  const counts = new Map();
  const issues = [];
  const dispatches = [];
  for (const event of events) {
    if (event.type === "dispatch") {
      const row = recordDispatch(event, streams);
      dispatches.push(row);
      counts.set(event.key, (counts.get(event.key) ?? 0) + 1);
      if (row.issues.length) issues.push({ key: event.key, issues: row.issues });
    } else {
      const issue = recordEnd(event, streams);
      if (issue) issues.push({ event, issues: [issue] });
    }
  }
  for (const key of Object.keys(COLD_PRIORITIES))
    if (counts.get(key) !== 1) issues.push({ key, issues: ["required-request-count"] });
  return { dispatches, issues };
}

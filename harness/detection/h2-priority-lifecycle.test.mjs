import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { collectorHashes } from "./chrome-identity-battery.mjs";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { test } from "node:test";
import {
  assessPriorityTrace,
  checkPriorityDispatch,
  checkColdPagePriorityEvents,
  COLD_PRIORITIES,
} from "./h2-priority-lifecycle.mjs";

const read = (file) => JSON.parse(readFileSync(new URL(file, import.meta.url)));
const state = (streamId, weight, closed = false, connection = "one") => ({
  connection,
  streamId,
  weight,
  closed,
});
const dispatch = (streams = [], dependency = 0) => ({
  connection: "one",
  streamId: 11,
  weight: 220,
  exclusive: true,
  dependency,
  streams,
});
const check = (row) => checkPriorityDispatch(row, { weight: 220, exclusive: true });

test("dispatch chooses newest stream in lowest eligible live band", () => {
  const streams = [state(1, 256), state(3, 220), state(5, 147), state(7, 220)];
  assert.deepEqual(check(dispatch(streams, 7)).issues, []);
  assert.deepEqual(check(dispatch(streams, 1)).issues, ["dependency"]);
  assert.deepEqual(check(dispatch(streams, 3)).issues, ["dependency"]);
  assert.deepEqual(check(dispatch(streams, 5)).issues, ["dependency"]);
  assert.deepEqual(check(dispatch(streams, 0)).issues, ["dependency"]);
});

test("closed streams leave the live graph; response receipt differs from server write", () => {
  assert.deepEqual(check(dispatch([state(3, 256, true)])).issues, []);
  assert.deepEqual(check(dispatch([state(3, 256, true)], 3)).issues, ["dependency"]);
  assert.deepEqual(check(dispatch([state(3, 256)], 3)).issues, []);
  assert.deepEqual(check(dispatch([state(3, 256)])).issues, ["dependency"]);
  assert.deepEqual(check(dispatch([state(3, 147)])).issues, []);
  assert.deepEqual(check(dispatch()).issues, []);
});

test("wrong weight and exclusivity cannot become timing variation", () => {
  assert.deepEqual(check({ ...dispatch(), weight: 219 }).issues, ["weight"]);
  assert.deepEqual(check({ ...dispatch(), exclusive: false }).issues, ["exclusive"]);
  assert.deepEqual(check({ ...dispatch(), dependency: 11 }).issues, ["dependency"]);
  assert.deepEqual(check({ ...dispatch(), dependency: 13 }).issues, ["dependency"]);
});

test("malformed or cross-connection snapshots prove no lifetime", () => {
  for (const row of [
    { ...dispatch(), streamId: 0 },
    { ...dispatch(), streamId: 2 },
    { ...dispatch(), dependency: -1 },
    { ...dispatch(), weight: 0 },
    { ...dispatch(), weight: 257 },
    { ...dispatch(), streams: null },
    dispatch([state(3, 256, false, "other")]),
    dispatch([state(3, 256), state(3, 256)]),
    dispatch([state(11, 256)]),
    dispatch([state(2, 256)]),
    dispatch([state(3, 0)]),
    dispatch([{ ...state(3, 256), closed: undefined }]),
  ])
    assert.deepEqual(check(row).issues, ["invalid-snapshot"]);
});

const lifecycle = read("./fixtures/h2-priority-lifetimes-chrome156.json");
const strict = { deltas: [{ type: "stream-priority", class: "tell" }], summary: { tell: 1 } };

test("source-bound client-event gate keeps every frozen strict delta and count", () => {
  const before = structuredClone(strict);
  for (const trace of Object.values(lifecycle.traces)) {
    const expectedPins = { ...trace.pins, collector: collectorHashes() };
    const report = assessPriorityTrace(strict, trace, expectedPins);
    assert.deepEqual(report.strict, before);
    assert.deepEqual(strict, before);
    assert.equal(report.diagnostic.equivalent, false);
    assert.equal(report.diagnostic.scope, "instrumented-cold-page-dispatches-only");
    assert.equal(report.diagnostic.sourceBound, true);
    assert.equal(report.diagnostic.failures, 0);
    assert.ok(report.diagnostic.dispatches.length >= Object.keys(COLD_PRIORITIES).length);
    for (const key of Object.keys(expectedPins)) {
      const mismatched = { ...expectedPins, [key]: "wrong" };
      const result = assessPriorityTrace(strict, trace, mismatched);
      assert.equal(result.diagnostic.sourceBound, false);
      assert.equal(result.diagnostic.failures, 1);
      assert.deepEqual(result.diagnostic.dispatches, []);
    }
  }
  assert.equal(lifecycle.browser.product, "Chrome/156.0.8078.80");
  assert.equal(lifecycle.browser.executableSha256, lifecycle.traces.chrome.pins.producerSha256);
  assert.equal(lifecycle.artifacts.chromeNetlogComplete, true);
});

test("empty pins, empty traces, missing requests and changed event artifacts fail", () => {
  const trace = lifecycle.traces.native;
  for (const pins of [
    {},
    null,
    { ...trace.pins, producerSha256: 1 },
    { ...trace.pins, artifactSha256: undefined },
    { ...trace.pins, eventsSha256: "" },
    { ...trace.pins, identity: undefined },
    { ...trace.pins, identity: "" },
    { ...trace.pins, collector: null },
    { ...trace.pins, collector: { ...trace.pins.collector, "identity-wire.mjs": "" } },
  ])
    assert.equal(
      assessPriorityTrace(strict, { ...trace, pins }, pins).diagnostic.sourceBound,
      false,
    );
  assert.ok(checkColdPagePriorityEvents([]).issues.length >= 16);
  const changed = structuredClone(trace);
  changed.events.pop();
  assert.equal(assessPriorityTrace(strict, changed, trace.pins).diagnostic.sourceBound, false);
  const empty = { ...trace, events: [] };
  empty.pins = { ...trace.pins, eventsSha256: createHash("sha256").update("[]").digest("hex") };
  assert.ok(assessPriorityTrace(strict, empty, empty.pins).diagnostic.failures >= 16);
});

test("client events reconstruct lifecycle and reject omitted streams or forged expectations", () => {
  const events = lifecycle.traces.native.events;
  const target = events.findIndex(
    (event) => event.type === "dispatch" && event.key === "fetch#GET",
  );
  const wrong = structuredClone(events);
  wrong[target].weight = 1;
  wrong[target].exclusive = false;
  wrong[target].expected = { weight: 1, exclusive: false };
  assert.ok(checkColdPagePriorityEvents(wrong).issues.some((row) => row.issues.includes("weight")));
  assert.ok(
    checkColdPagePriorityEvents(wrong).issues.some((row) => row.issues.includes("exclusive")),
  );
  const missing = structuredClone(events);
  const [removed] = missing.splice(target, 1);
  assert.ok(
    checkColdPagePriorityEvents(missing).issues.some((row) =>
      row.issues.includes("unknown-stream"),
    ),
  );
  const omitted = events.filter(
    (event) => event.connection !== removed.connection || event.streamId !== removed.streamId,
  );
  assert.ok(checkColdPagePriorityEvents(omitted).issues.some((row) => row.key === "fetch#GET"));
  assert.ok(
    checkColdPagePriorityEvents([
      ...events,
      { type: "send-end", connection: "absent", streamId: 1 },
    ]).issues.length,
  );
  assert.ok(
    checkColdPagePriorityEvents([
      ...events,
      { type: "unknown", connection: removed.connection, streamId: removed.streamId },
    ]).issues.length,
  );
  assert.ok(checkColdPagePriorityEvents([...events, removed]).issues.length);
  assert.ok(
    checkColdPagePriorityEvents([{ ...removed, key: "fake", fin: undefined }]).issues.length,
  );
});

test("body send END_STREAM and resets both affect live parent choice", () => {
  const first = {
    type: "dispatch",
    connection: "one",
    streamId: 1,
    key: "fetch-post#POST",
    weight: 220,
    exclusive: true,
    dependency: 0,
    fin: false,
  };
  const next = { ...first, streamId: 3, key: "fetch#GET", fin: true, dependency: 1 };
  const row = (events) => checkColdPagePriorityEvents(events).dispatches.at(-1);
  assert.deepEqual(
    row([first, { type: "recv-end", connection: "one", streamId: 1 }, next]).issues,
    [],
  );
  assert.deepEqual(
    row([
      first,
      { type: "recv-end", connection: "one", streamId: 1 },
      { type: "send-end", connection: "one", streamId: 1 },
      next,
    ]).issues,
    ["dependency"],
  );
  assert.deepEqual(
    row([first, { type: "reset", connection: "one", streamId: 1 }, { ...next, dependency: 0 }])
      .issues,
    [],
  );
});

test("priority bands stay independent of observed traces", () => {
  const frozen = read("./fixtures/chrome-identity-156.json");
  for (const [key, weight] of Object.entries(COLD_PRIORITIES)) {
    const [kind, method] = key.split("#");
    const request = frozen.requests.find((row) => row.kind === kind && row.method === method);
    assert.equal(request.streamPriority.weight, weight, key);
    assert.equal(request.streamPriority.exclusive, true, key);
  }
});

test("all held-stream Chrome controls obey the lifecycle rule", () => {
  const fixture = read("./fixtures/h2-priority-bands-chrome156.json");
  const rows = fixture.requests.filter((row) => /^\/(medium|high)/.test(row.path));
  const previous = [];
  for (const row of rows) {
    const snapshot = {
      connection: String(row.connection),
      streamId: row.streamId,
      ...row.priority,
      streams: structuredClone(previous),
    };
    assert.deepEqual(
      checkPriorityDispatch(snapshot, {
        weight: row.path.startsWith("/high") ? 256 : 220,
        exclusive: true,
      }).issues,
      [],
    );
    previous.push(state(row.streamId, row.priority.weight, false, String(row.connection)));
  }
});

test("captured native behavior is bound to the current native source and dependencies", () => {
  const root = new URL("../../", import.meta.url);
  const names = readdirSync(new URL("rust/", root), { recursive: true })
    .filter((name) => !name.split("/").includes("target"))
    .filter((name) => /\.(rs|js|mjs|toml)$|(^|\/)Cargo\.lock$/.test(name))
    .map((name) => `rust/${name}`)
    .filter((name) => statSync(new URL(name, root)).isFile());
  names.push("rust-toolchain.toml");
  names.sort();
  const body = names
    .map((name) => {
      const sha = createHash("sha256")
        .update(readFileSync(new URL(name, root)))
        .digest("hex");
      return `${name}\0${sha}\n`;
    })
    .join("");
  assert.equal(names.length, lifecycle.nativeSource.fileCount);
  assert.equal(createHash("sha256").update(body).digest("hex"), lifecycle.nativeSource.sha256);
});

test("prototype names are neither lifecycle events nor request classes", () => {
  const events = lifecycle.traces.native.events;
  const first = events.find((event) => event.type === "dispatch");
  for (const name of ["toString", "__proto__", "constructor"]) {
    const injected = [
      events[0],
      { type: name, connection: first.connection, streamId: first.streamId },
      ...events.slice(1),
    ];
    assert.ok(
      checkColdPagePriorityEvents(injected).issues.some((row) =>
        row.issues.includes("unknown-event"),
      ),
    );
    const wrong = [{ ...first, key: name, weight: 220 }];
    assert.ok(
      checkColdPagePriorityEvents(wrong).issues.some((row) =>
        row.issues.includes("unexpected-request"),
      ),
    );
  }
});

test("unchanged source-pinned Chrome shows GET and POST variation in the same request order", () => {
  const proof = read("./fixtures/h2-priority-timing-chrome156.json");
  assert.deepEqual(proof.collector, collectorHashes());
  assert.equal(proof.browser.executableSha256, lifecycle.browser.executableSha256);
  assert.equal(proof.samples.length, 13);
  assert.equal(
    proof.samples.reduce((sum, sample) => sum + sample.requestCount, 0),
    362,
  );
  for (const driver of proof.captureDrivers)
    assert.equal(createHash("sha256").update(driver.source).digest("hex"), driver.sha256);
  for (const sample of proof.samples) {
    assert.equal(sample.requests.length, sample.requestCount);
    assert.equal(sample.requests.filter((row) => row.protocol === "h2").length, sample.h2Count);
    assert.deepEqual([sample.errors, sample.missing, sample.pageErrors], [[], [], []]);
  }
  const signature = (sample, kind) => {
    const request = sample.requests.find((row) => row.kind === kind);
    return sample.requests
      .filter((row) => row.connection === request.connection && row.streamId <= request.streamId)
      .map((row) => [row.kind, row.method, row.streamId]);
  };
  for (const [left, right, kind] of [
    [8, 12, "fetch"],
    [0, 3, "fetch-post"],
  ]) {
    assert.deepEqual(signature(proof.samples[left], kind), signature(proof.samples[right], kind));
    const priority = (sample) => sample.requests.find((row) => row.kind === kind).streamPriority;
    assert.notEqual(
      priority(proof.samples[left]).dependency,
      priority(proof.samples[right]).dependency,
    );
    assert.equal(priority(proof.samples[left]).weight, priority(proof.samples[right]).weight);
    assert.equal(priority(proof.samples[left]).exclusive, priority(proof.samples[right]).exclusive);
  }
});

test("raw stream priority differences stay visible after the behavior gate", () => {
  const gaps = read("./chrome-identity-known-gaps.json");
  assert.equal(
    gaps.some((gap) => gap.id === "h2-stream-priority"),
    false,
  );
  assert.deepEqual(
    gaps.map((gap) => gap.id),
    ["favicon", "css-feature-support", "window-global-inventory"],
  );
  const trace = lifecycle.traces.native;
  const report = assessPriorityTrace(strict, trace, {
    ...trace.pins,
    collector: collectorHashes(),
  });
  assert.deepEqual(report.strict, strict);
  assert.equal(report.strict.deltas[0].class, "tell");
  assert.equal(report.strict.summary.tell, 1);
  assert.equal(report.diagnostic.failures, 0);
});

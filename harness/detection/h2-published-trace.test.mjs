import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { readPublishedH2Trace } from "./h2-published-trace.mjs";
import { checkColdPagePriorityEvents } from "./h2-priority-lifecycle.mjs";
const text = readFileSync(new URL("./fixtures/h2-published-client.jsonl", import.meta.url), "utf8");
const raw = JSON.parse(
  readFileSync(new URL("./fixtures/h2-published-client-wire.json", import.meta.url)),
);
const baseRows = text.trimEnd().split("\n").map(JSON.parse).slice(0, -1);
const encoded = (rows) =>
  [...rows, { complete: true, events: rows.length }].map(JSON.stringify).join("\n") + "\n";
const copy = () => structuredClone(baseRows);
const selected = (row) =>
  row.target === "http2::proto::streams::send" && row.fields.message.startsWith("send_headers;");
const wire = (row) =>
  row.target === "http2::codec::framed_write" &&
  row.fields.message === "send" &&
  row.fields.frame?.startsWith("Headers");
const closed = (row) =>
  row.fields.message?.includes("state=Closed(EndStream)") &&
  row.spans.some((span) => span.id === 253);
const parse = (rows, data = raw) => readPublishedH2Trace(encoded(rows), data);

test("published events bind exact selection time and committed state to cold wire rows", () => {
  const result = readPublishedH2Trace(text, raw);
  assert.equal(result.sourceEventCount, 2189);
  assert.equal(result.selectedHeaders, 23);
  assert.equal(result.scopedWireJoins, 16);
  assert.deepEqual(result.connectionMappings, [
    { epoch: 253, wire: 4 },
    { epoch: 554, wire: 5 },
  ]);
  assert.deepEqual(checkColdPagePriorityEvents(result.events).issues, []);
  const get = result.events.find((event) => event.type === "dispatch" && event.key === "fetch#GET");
  assert.equal(get.dependency, 11);
  const iframeClosed = result.events.find(
    (event) => event.type === "closed" && event.streamId === 11,
  );
  assert.ok(iframeClosed.sourceIndex > get.sourceIndex, "client commit, never server EOF write");
});

test("unsealed, incomplete or malformed raw traces fail", () => {
  for (const bad of [text.trimEnd(), "\n", "not json\n", encoded([])])
    assert.throws(() => readPublishedH2Trace(bad, raw));
  const terminal = text.trimEnd().split("\n");
  terminal[terminal.length - 1] = JSON.stringify({ complete: true, events: 0 });
  assert.throws(() => readPublishedH2Trace(terminal.join("\n") + "\n", raw), /terminal/);
  const rows = copy();
  delete rows[0].fields;
  assert.throws(() => parse(rows), /schema/);
  const data = structuredClone(raw);
  data.run.errors.push("error");
  assert.throws(() => parse(copy(), data), /incomplete/);
  for (const key of ["missing", "pageErrors"]) {
    const data = structuredClone(raw);
    data.run[key].push("missing");
    assert.throws(() => parse(copy(), data), /incomplete/);
  }
});

test("missing, duplicate, ambiguous or unidentified selections fail", () => {
  const changes = [
    (rows) => rows.splice(rows.findIndex(selected), 1),
    (rows) => {
      const i = rows.findIndex(selected);
      rows.splice(i, 0, structuredClone(rows[i]));
    },
    (rows) => rows.splice(rows.findIndex(wire), 1),
    (rows) => {
      rows.find(wire).spans = [];
    },
    (rows) => {
      const row = rows.find(wire);
      row.spans.push(structuredClone(row.spans[0]));
    },
    (rows) => {
      rows.find(selected).fields.message = "send_headers; invalid";
    },
    (rows) => {
      rows.find(selected).spans = [{ name: "Connection", id: 9999 }];
    },
  ];
  for (const change of changes) {
    const rows = copy();
    change(rows);
    assert.throws(() => parse(rows));
  }
});

test("raw wire connection and request joins are unique and complete", () => {
  const changes = [
    (data) => {
      data.clientFrames = [];
    },
    (data) => {
      const c = structuredClone(data.clientFrames.find((c) => c.id === 4));
      c.id = 99;
      data.clientFrames.push(c);
      data.requests.push({ ...data.requests.find((r) => r.connection === 4), connection: 99 });
    },
    (data) => {
      data.requests.push(
        structuredClone(data.requests.find((r) => r.tier === "render" && r.kind === "iframe")),
      );
    },
    (data) => {
      data.requests = data.requests.filter((r) => !(r.tier === "render" && r.kind === "iframe"));
    },
    (data) => {
      data.requests.find((r) => r.tier === "render" && r.kind === "iframe").kind = "unexpected";
    },
    (data) => {
      data.requests.find((r) => r.tier === "render" && r.kind === "iframe").streamPriority.weight =
        1;
    },
    (data) => {
      data.requests.push({
        tier: "render",
        kind: "fetch",
        method: "GET",
        connection: 999,
        streamId: 1,
      });
    },
  ];
  for (const change of changes) {
    const data = structuredClone(raw);
    change(data);
    assert.throws(() => parse(copy(), data));
  }
});

test("missing or inconsistent receive commit markers fail closed", () => {
  const changes = [
    (rows) => {
      const row = rows.find(
        (r) =>
          r.target === "http2::proto::connection" &&
          r.fields.message === "recv DATA" &&
          r.spans[0]?.id === 253,
      );
      row.fields.frame = "invalid";
    },
    (rows) => {
      const i = rows.findIndex(
        (r) =>
          r.target === "http2::proto::connection" &&
          r.fields.message === "recv DATA" &&
          r.spans[0]?.id === 253,
      );
      rows.splice(i, 0, structuredClone(rows[i]));
    },
    (rows) => {
      rows.find(closed).fields.message = "transition_after; invalid";
    },
    (rows) => {
      rows.find(closed).fields.message = rows
        .find(closed)
        .fields.message.replace("StreamId(1)", "StreamId(999)");
    },
    (rows) => {
      rows.find(closed).fields.message = rows
        .find(closed)
        .fields.message.replace("Closed(EndStream)", "Closed(Error)");
    },
    (rows) => {
      for (const row of rows)
        if (closed(row))
          row.fields.message = row.fields.message.replace(
            "Closed(EndStream)",
            "HalfClosedLocal(Streaming)",
          );
    },
  ];
  for (const change of changes) {
    const rows = copy();
    change(rows);
    assert.throws(() => parse(rows));
  }
});

test("unscoped closure cannot choose a live connection from repeated stream IDs", () => {
  const rows = copy();
  const target = rows.findIndex((row, index) => selected(row) && index > 500);
  rows.splice(target + 1, 0, {
    target: "http2::proto::streams::counts",
    fields: {
      message: "transition_after; stream=StreamId(1); state=Closed(EndStream); is_closed=true",
    },
    spans: [],
  });
  assert.throws(() => parse(rows), /ambiguous unscoped close/);
});

test("unique local end after committed remote EOS retains the local transition time", () => {
  const headers =
    "Headers { stream_id: StreamId(1), flags: (0x24: END_HEADERS | PRIORITY), stream_dep: StreamDependency { dependency_id: StreamId(0), weight: 219, is_exclusive: true } }";
  const scope = [{ id: 1, name: "Connection" }];
  const rows = [
    {
      target: "http2::proto::streams::send",
      fields: { message: `send_headers; frame=${headers}` },
      spans: [],
    },
    {
      target: "http2::codec::framed_write",
      fields: { message: "send", frame: headers },
      spans: scope,
    },
    {
      target: "http2::proto::connection",
      fields: {
        message: "recv HEADERS",
        frame: "Headers { stream_id: StreamId(1), flags: (0x5: END_HEADERS | END_STREAM) }",
      },
      spans: scope,
    },
    {
      target: "http2::proto::streams::counts",
      fields: {
        message: "transition_after; stream=StreamId(1); state=HalfClosedRemote(Streaming);",
      },
      spans: scope,
    },
    {
      target: "http2::proto::streams::counts",
      fields: { message: "transition_after; stream=StreamId(1); state=Closed(EndStream);" },
      spans: [],
    },
  ];
  const priority = { dependency: 0, weight: 220, exclusive: true };
  const data = {
    run: { errors: [], missing: [], pageErrors: [] },
    requests: [
      {
        tier: "render",
        protocol: "h2",
        kind: "fetch-post",
        method: "POST",
        path: "/t/render/k/fetch-post",
        connection: 1,
        streamId: 1,
        streamPriority: priority,
      },
    ],
    clientFrames: [{ id: 1, frames: [{ type: "HEADERS", streamId: 1, flags: 36, priority }] }],
  };
  const result = parse(rows, data);
  assert.equal(result.events.at(-1).type, "closed");
  assert.equal(result.events.at(-1).sourceIndex, 4);
  const broken = structuredClone(rows);
  broken[4].fields.message = broken[4].fields.message.replace("EndStream", "Error");
  assert.throws(() => parse(broken, data), /unscoped close/);
  const noEos = rows.filter((_, index) => index !== 2 && index !== 3);
  assert.throws(() => parse(noEos, data), /unscoped close/);
});

test("optional favicon preserves its wire identity without changing required cold count", () => {
  const rows = copy(),
    data = structuredClone(raw);
  const priority = { dependency: 0, weight: 220, exclusive: true };
  const headers =
    "Headers { stream_id: StreamId(27), flags: (0x25: END_HEADERS | END_STREAM | PRIORITY), stream_dep: StreamDependency { dependency_id: StreamId(0), weight: 219, is_exclusive: true } }";
  const scope = [{ id: 253, name: "Connection" }];
  rows.push(
    {
      target: "http2::proto::streams::send",
      fields: { message: `send_headers; frame=${headers}` },
      spans: [],
    },
    {
      target: "http2::codec::framed_write",
      fields: { message: "send", frame: headers },
      spans: scope,
    },
    {
      target: "http2::proto::connection",
      fields: {
        message: "recv HEADERS",
        frame: "Headers { stream_id: StreamId(27), flags: (0x5: END_HEADERS | END_STREAM) }",
      },
      spans: scope,
    },
    {
      target: "http2::proto::streams::counts",
      fields: { message: "transition_after; stream=StreamId(27); state=Closed(EndStream);" },
      spans: scope,
    },
  );
  data.requests.push({
    kind: null,
    method: "GET",
    path: "/favicon.ico",
    protocol: "h2",
    connection: 4,
    streamId: 27,
    streamPriority: priority,
  });
  data.clientFrames
    .find((connection) => connection.id === 4)
    .frames.push({ type: "HEADERS", streamId: 27, flags: 37, priority });
  const result = parse(rows, data);
  assert.equal(result.events.find((event) => event.streamId === 27).key, "favicon#GET");
  assert.deepEqual(checkColdPagePriorityEvents(result.events).issues, []);
});

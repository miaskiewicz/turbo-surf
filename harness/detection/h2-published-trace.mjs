// Read the published backend's events. Later writes bind identity, never time.
import { isDeepStrictEqual } from "node:util";
import { COLD_PRIORITIES } from "./h2-priority-lifecycle.mjs";

const requireValue = (condition, reason) => {
  if (!condition) throw new Error(`H2 client trace: ${reason}`);
};
const cold = (row) =>
  row.tier === "render" && Object.hasOwn(COLD_PRIORITIES, `${row.kind}#${row.method}`);
function connection(row) {
  const spans = row.spans.filter((span) => span.name === "Connection");
  requireValue(spans.length <= 1, "ambiguous connection scope");
  return spans[0]?.id;
}
function header(text) {
  const match =
    /Headers \{ stream_id: StreamId\((\d+)\), flags: \(0x([a-f0-9]+):[^)]*\), stream_dep: StreamDependency \{ dependency_id: StreamId\((\d+)\), weight: (\d+), is_exclusive: (true|false) \} \}/.exec(
      text,
    );
  requireValue(match, "unsupported HEADERS representation");
  return {
    streamId: Number(match[1]),
    flags: Number.parseInt(match[2], 16),
    dependency: Number(match[3]),
    weight: Number(match[4]) + 1,
    exclusive: match[5] === "true",
  };
}
const signature = (frame) => [
  frame.streamId,
  frame.flags,
  frame.dependency,
  frame.weight,
  frame.exclusive,
];
function rowsFromText(text) {
  requireValue(text.endsWith("\n"), "unsealed JSONL suffix");
  const rows = text
    .trimEnd()
    .split("\n")
    .map((line) => JSON.parse(line));
  const terminal = rows.pop();
  requireValue(
    terminal?.complete === true && terminal.events === rows.length,
    "missing or invalid terminal count",
  );
  requireValue(
    rows.every((row) => row.fields && Array.isArray(row.spans)),
    "invalid event schema",
  );
  return rows;
}
function selectionsFromRows(rows) {
  const pending = [],
    selections = [];
  for (const [sourceIndex, row] of rows.entries()) {
    const message = row.fields.message ?? "";
    if (row.target === "http2::proto::streams::send" && message.startsWith("send_headers;")) {
      const selected = { ...header(message), sourceIndex, connection: connection(row) };
      pending.push(selected);
      selections.push(selected);
    }
    if (
      row.target !== "http2::codec::framed_write" ||
      message !== "send" ||
      !row.fields.frame?.startsWith("Headers")
    )
      continue;
    const frame = header(row.fields.frame),
      owner = connection(row);
    requireValue(owner !== undefined, "wire HEADERS without connection epoch");
    const candidates = pending.filter(
      (candidate) =>
        isDeepStrictEqual(signature(candidate), signature(frame)) &&
        (candidate.connection === undefined || candidate.connection === owner),
    );
    requireValue(candidates.length === 1, "ambiguous or missing selected HEADERS");
    const selected = candidates[0];
    selected.connection = owner;
    selected.wireSourceIndex = sourceIndex;
    pending.splice(pending.indexOf(selected), 1);
  }
  requireValue(selections.length > 0 && pending.length === 0, "unmatched selected HEADERS");
  return selections;
}
function wireConnections(selections, raw) {
  const grouped = new Map();
  for (const selected of selections) {
    if (!grouped.has(selected.connection)) grouped.set(selected.connection, []);
    grouped.get(selected.connection).push(selected);
  }
  const mappings = new Map();
  for (const [epoch, selected] of grouped) {
    const expected = selected.map(signature);
    const candidates = raw.clientFrames.filter((connection) => {
      const actual = connection.frames
        .filter((frame) => frame.type === "HEADERS")
        .map((frame) =>
          signature({ streamId: frame.streamId, flags: frame.flags, ...frame.priority }),
        );
      return isDeepStrictEqual(actual, expected);
    });
    requireValue(candidates.length > 0, "client/wire connection mismatch");
    const scoped = candidates.filter((candidate) =>
      raw.requests.some((row) => row.connection === candidate.id && cold(row)),
    );
    if (!scoped.length) continue;
    requireValue(
      candidates.length === 1 && scoped.length === 1,
      "ambiguous cold-page wire connection",
    );
    mappings.set(epoch, scoped[0].id);
  }
  return mappings;
}
function wireRows(selections, mappings, raw) {
  const requests = new Map();
  for (const selected of selections) {
    if (!mappings.has(selected.connection)) continue;
    const wire = mappings.get(selected.connection);
    const candidates = raw.requests.filter(
      (row) => row.connection === wire && row.streamId === selected.streamId,
    );
    requireValue(candidates.length === 1, "ambiguous or missing wire request");
    const row = candidates[0];
    requireValue(cold(row) || row.path === "/favicon.ico", "unexpected cold connection request");
    requireValue(
      isDeepStrictEqual(row.streamPriority, {
        dependency: selected.dependency,
        weight: selected.weight,
        exclusive: selected.exclusive,
      }),
      "wire priority mismatch",
    );
    requests.set(selected.sourceIndex, row);
  }
  requireValue(
    [...requests.values()].filter(cold).length === raw.requests.filter(cold).length,
    "missing cold-page wire dispatch",
  );
  return requests;
}
function receiveState(row, owner, tracking) {
  const message = row.fields.message;
  if (
    !tracking.mappings.has(owner) ||
    row.target !== "http2::proto::connection" ||
    !["recv HEADERS", "recv DATA"].includes(message)
  )
    return;
  const sid = /stream_id: StreamId\((\d+)\)/.exec(row.fields.frame);
  const flags = /flags: \(0x([a-f0-9]+)/.exec(row.fields.frame);
  requireValue(sid, "receive without stream identity");
  requireValue(!tracking.pending.has(owner), "receive without prior state commit");
  tracking.pending.set(owner, {
    streamId: Number(sid[1]),
    end: Boolean(flags && Number.parseInt(flags[1], 16) & 1),
  });
}
function closeState(state, sourceIndex, tracking) {
  requireValue(state, "state commit for unknown stream");
  if (!state.closed)
    tracking.commits.set(sourceIndex, { connection: state.epoch, streamId: state.streamId });
  state.closed = true;
}
function unscopedClose(sid, state, sourceIndex, tracking) {
  const possible = [...tracking.states.values()].filter((item) => item.streamId === sid);
  const relevant = possible.filter((item) => tracking.mappings.has(item.epoch));
  if (relevant.every((item) => item.closed)) return;
  requireValue(
    possible.length === 1 &&
      state === "Closed(EndStream)" &&
      tracking.ends.has(`${possible[0].epoch}:${sid}`),
    "ambiguous unscoped close commit",
  );
  closeState(possible[0], sourceIndex, tracking);
}
function stateCommit(row, owner, sourceIndex, tracking) {
  const message = row.fields.message ?? "";
  if (row.target !== "http2::proto::streams::counts" || !message.startsWith("transition_after;"))
    return;
  const parsed = /stream=StreamId\((\d+)\); state=([^;]+);/.exec(message);
  requireValue(parsed, "unsupported state commit");
  const sid = Number(parsed[1]),
    key = `${owner}:${sid}`;
  const pending = tracking.pending.get(owner);
  if (pending) {
    requireValue(pending.streamId === sid, "receive state commit stream mismatch");
    if (pending.end) tracking.ends.add(key);
    tracking.pending.delete(owner);
  }
  if (!parsed[2].startsWith("Closed(")) return;
  if (owner === undefined) return unscopedClose(sid, parsed[2], sourceIndex, tracking);
  const state = tracking.states.get(key);
  if (!tracking.mappings.has(owner)) {
    if (state) state.closed = true;
    return;
  }
  requireValue(
    parsed[2] === "Closed(EndStream)" && tracking.ends.has(key),
    "unmatched receive-state commit",
  );
  closeState(state, sourceIndex, tracking);
}
function committedStates(rows, selections, mappings) {
  const tracking = {
    states: new Map(),
    commits: new Map(),
    ends: new Set(),
    pending: new Map(),
    mappings,
  };
  const byIndex = new Map(selections.map((selected) => [selected.sourceIndex, selected]));
  for (const [sourceIndex, row] of rows.entries()) {
    const selected = byIndex.get(sourceIndex);
    if (selected) {
      const key = `${selected.connection}:${selected.streamId}`;
      requireValue(!tracking.states.has(key), "reused stream in connection epoch");
      tracking.states.set(key, {
        epoch: selected.connection,
        streamId: selected.streamId,
        closed: false,
      });
    }
    const owner = connection(row);
    receiveState(row, owner, tracking);
    stateCommit(row, owner, sourceIndex, tracking);
  }
  requireValue(tracking.pending.size === 0, "missing receive-state commit");
  requireValue(
    [...tracking.states.values()].every((state) => !mappings.has(state.epoch) || state.closed),
    "cold stream never closed",
  );
  return tracking.commits;
}

/** Complete per-run source event/wire proof. Throws on ambiguity or missing data. */
export function readPublishedH2Trace(text, raw) {
  requireValue(
    raw.run.errors.length === 0 && raw.run.missing.length === 0 && raw.run.pageErrors.length === 0,
    "incomplete native capture",
  );
  const rows = rowsFromText(text),
    selections = selectionsFromRows(rows);
  const mappings = wireConnections(selections, raw),
    requests = wireRows(selections, mappings, raw);
  const commits = committedStates(rows, selections, mappings),
    events = [];
  for (const selected of selections) {
    const row = requests.get(selected.sourceIndex);
    if (!row) continue;
    events.push({
      type: "dispatch",
      connection: String(selected.connection),
      streamId: selected.streamId,
      key: row.path === "/favicon.ico" ? "favicon#GET" : `${row.kind}#${row.method}`,
      weight: selected.weight,
      exclusive: selected.exclusive,
      dependency: selected.dependency,
      fin: Boolean(selected.flags & 1),
      sourceIndex: selected.sourceIndex,
    });
  }
  for (const [sourceIndex, commit] of commits) {
    if (mappings.has(commit.connection))
      events.push({
        type: "closed",
        connection: String(commit.connection),
        streamId: commit.streamId,
        sourceIndex,
      });
  }
  events.sort((left, right) => left.sourceIndex - right.sourceIndex);
  return {
    events,
    sourceEventCount: rows.length,
    selectedHeaders: selections.length,
    scopedWireJoins: requests.size,
    connectionMappings: [...mappings].map(([epoch, wire]) => ({ epoch, wire })),
  };
}

// Per-run proof for the ordinary battery; frozen collector sources stay intact.
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  batteryRoute,
  collectorHashes,
  normalizeRequest,
  runNative,
} from "./chrome-identity-battery.mjs";
import { startIdentityServers } from "./identity-server.mjs";
import { artifactSha256, binarySha256, nativeSourceManifest } from "./h2-parity-gate.mjs";
import { verifyPublishedH2Backend } from "./h2-published-backend.mjs";
import { readPublishedH2Trace } from "./h2-published-trace.mjs";
const read = (path) => JSON.parse(readFileSync(path, "utf8"));
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const requireProof = (condition, reason) => {
  if (!condition) throw new Error(`H2 battery proof: ${reason}`);
};

function canonical(run, servers) {
  const requests = servers.requests
    .filter((entry) => run.tiers.includes(entry.tier) || entry.path === "/favicon.ico")
    .map((entry) => normalizeRequest(entry, servers.origins));
  const used = new Set(requests.map((entry) => entry.connection));
  const connections = servers
    .connectionRecords()
    .filter((record) => used.has(record.id) || record.origin === "W")
    .map(({ raw, ...record }) => ({
      ...record,
      hello: record.hello && { ...record.hello, rawBase64: raw },
    }));
  return {
    schemaVersion: 1,
    subject: "turbo-surf",
    build: run.build,
    binarySha256: run.binarySha256,
    nativeRun: run.details,
    collector: collectorHashes(),
    missing: run.missing,
    errors: run.errors,
    pageErrors: run.pageErrors,
    requests,
    connections,
    js: run.js,
  };
}

function beforeRun(root, binary) {
  return { source: nativeSourceManifest(root), binary: binarySha256(binary) };
}
export function untracedPriorities(raw) {
  return raw.requests
    .filter(
      (row) =>
        row.protocol === "h2" &&
        (row.tier === "render" || (row.origin === "A" && row.path === "/favicon.ico")),
    )
    .map((row) => {
      const priority = row.streamPriority;
      if (priority.dependency) {
        const parent = raw.requests.find(
          (item) => item.connection === row.connection && item.streamId === priority.dependency,
        );
        requireProof(
          parent &&
            parent.streamId < row.streamId &&
            parent.streamPriority.weight >= priority.weight,
          "untraced parent identity or band mismatch",
        );
      }
      return { type: "dispatch", key: `${row.kind ?? "favicon"}#${row.method}`, ...priority };
    });
}

/** Re-read both executions, source and raw trace; normalized evidence is not trusted. */
export async function readNativeH2Evidence(
  native,
  binary,
  descriptor,
  { root, cargoConfig, verifyBackend = verifyPublishedH2Backend },
) {
  const producer = await verifyBackend({ root, cargoConfig, binaryPath: binary });
  const source = nativeSourceManifest(root);
  const provenance = read(`${binary}.h2-build.json`);
  requireProof(
    provenance.cleanBuild === true &&
      provenance.binarySha256 === producer.binarySha256 &&
      provenance.source.sha256 === source.sha256 &&
      provenance.backendArchiveSha256 === producer.archiveSha256,
    "missing or stale clean-build provenance",
  );
  requireProof(
    native.build.nativeSourceSha256 === source.sha256,
    "stale or unattested executable source",
  );
  const traceText = readFileSync(descriptor.rawTracePath, "utf8");
  const raw = read(descriptor.rawWirePath),
    normal = read(descriptor.normalWirePath);
  for (const capture of [raw, normal]) {
    requireProof(
      capture.binaryBefore === producer.binarySha256 &&
        capture.run.binarySha256 === producer.binarySha256,
      "raw executable hash mismatch",
    );
    requireProof(
      capture.nativeSource.sha256 === source.sha256 &&
        capture.nativeSource.fileCount === source.fileCount,
      "capture source changed",
    );
  }
  requireProof(
    artifactSha256(normal.nativeArtifact) === artifactSha256(native),
    "raw measurement artifact mismatch",
  );
  requireProof(
    artifactSha256(raw.run.build) === artifactSha256(native.build),
    "control build differs from normal execution",
  );
  const parsed = readPublishedH2Trace(traceText, raw);
  const lifecycle = structuredClone(
    read(join(root, "harness/detection/fixtures/h2-priority-lifetimes-chrome156.json")),
  );
  lifecycle.nativeSource = source;
  lifecycle.nativeBuild = native.build;
  lifecycle.traces.native = {
    pins: {
      producerSha256: producer.binarySha256,
      artifactSha256: sha(traceText),
      eventsSha256: sha(JSON.stringify(parsed.events)),
      identity: `turbo-surf/${native.build.crate}`,
      collector: collectorHashes(),
    },
    events: parsed.events,
  };
  return {
    ...descriptor,
    producer,
    lifecycle,
    nativeArtifactSha256: artifactSha256(native),
    controlArtifactSha256: artifactSha256(raw.nativeArtifact),
    separateExecutions: true,
    normalPriorities: untracedPriorities(normal),
    parsed,
    rawTraceSha256: sha(traceText),
    rawWireSha256: binarySha256(descriptor.rawWirePath),
    normalWireSha256: binarySha256(descriptor.normalWirePath),
    verified: true,
  };
}

async function captureRun(binary, tracePath) {
  const servers = await startIdentityServers((entry) => batteryRoute(entry, servers.origins));
  const saved = process.env.TURBO_SURF_H2_TRACE;
  if (tracePath) process.env.TURBO_SURF_H2_TRACE = tracePath;
  else delete process.env.TURBO_SURF_H2_TRACE;
  try {
    const run = await runNative(binary, servers),
      native = canonical(run, servers);
    return {
      run,
      nativeArtifact: native,
      requests: servers.requests,
      clientFrames: servers.connections.map((connection) => ({
        id: connection.id,
        frames: connection.tap.frames,
      })),
    };
  } finally {
    if (saved === undefined) delete process.env.TURBO_SURF_H2_TRACE;
    else process.env.TURBO_SURF_H2_TRACE = saved;
    await servers.close();
  }
}

/** Untraced identity plus a distinct traced control of the same attested bytes. */
export async function collectNativeWithH2Trace(binary, { root, cargoConfig } = {}) {
  const directory = mkdtempSync(join(tmpdir(), "surf-native-h2-"));
  const descriptor = {
    rawTracePath: join(directory, "client.jsonl"),
    rawWirePath: join(directory, "control-wire.json"),
    normalWirePath: join(directory, "normal-wire.json"),
  };
  const before = beforeRun(root, binary);
  const normal = await captureRun(binary, null);
  normal.nativeSource = before.source;
  normal.binaryBefore = before.binary;
  writeFileSync(descriptor.normalWirePath, JSON.stringify(normal));
  writeFileSync(join(directory, "native.json"), JSON.stringify(normal.nativeArtifact, null, 2));
  const raw = await captureRun(binary, descriptor.rawTracePath);
  raw.nativeSource = before.source;
  raw.binaryBefore = before.binary;
  writeFileSync(descriptor.rawWirePath, JSON.stringify(raw));
  writeFileSync(join(directory, "control.json"), JSON.stringify(raw.nativeArtifact, null, 2));
  try {
    const evidence = await readNativeH2Evidence(normal.nativeArtifact, binary, descriptor, {
      root,
      cargoConfig,
    });
    writeFileSync(join(directory, "evidence.json"), JSON.stringify(evidence, null, 2));
    return { native: normal.nativeArtifact, evidence, directory };
  } catch (error) {
    return {
      native: normal.nativeArtifact,
      evidence: null,
      directory,
      proofError: String(error.message),
    };
  }
}

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { binarySha256, nativeSourceManifest } from "./h2-parity-gate.mjs";
import { readNativeH2Evidence, untracedPriorities } from "./h2-native-battery.mjs";
const root = fileURLToPath(new URL("../../", import.meta.url));
const read = (file) => JSON.parse(readFileSync(new URL(file, import.meta.url)));
const wire = read("./fixtures/h2-published-client-wire.json");
const lifecycle = read("./fixtures/h2-priority-lifetimes-chrome156.json");
const trace = readFileSync(new URL("./fixtures/h2-published-client.jsonl", import.meta.url));
const write = (path, value) => writeFileSync(path, JSON.stringify(value));

test("untraced proof includes the actual cold-origin favicon stream", () => {
  const priority = { exclusive: true, dependency: 0, weight: 220 };
  const icon = {
    protocol: "h2",
    tier: null,
    origin: "A",
    path: "/favicon.ico",
    kind: null,
    method: "GET",
    streamPriority: priority,
  };
  const other = { ...icon, origin: "C" };
  assert.deepEqual(untracedPriorities({ requests: [icon, other] }), [
    { type: "dispatch", key: "favicon#GET", ...priority },
  ]);
});

// Synthetic filesystem contracts. Genuine binary/capture proof is retained separately.
function fixture() {
  const directory = mkdtempSync(join(tmpdir(), "h2-reader-contract-"));
  const binary = join(directory, "binary");
  writeFileSync(binary, "synthetic executable");
  const source = nativeSourceManifest(root),
    binaryHash = binarySha256(binary);
  const producer = {
    kind: "production",
    verified: true,
    binarySha256: binaryHash,
    archiveSha256: "a".repeat(64),
    backendSourceSha256: "b".repeat(64),
    publishedBackendSourceSha256: "b".repeat(64),
  };
  const native = {
    build: { ...lifecycle.nativeBuild, nativeSourceSha256: source.sha256 },
    binarySha256: binaryHash,
    requests: wire.requests,
  };
  const run = {
    build: native.build,
    binarySha256: binaryHash,
    errors: [],
    missing: [],
    pageErrors: [],
  };
  const raw = {
    ...structuredClone(wire),
    run,
    nativeArtifact: native,
    nativeSource: source,
    binaryBefore: binaryHash,
  };
  const sidecar = {
    cleanBuild: true,
    source,
    binarySha256: binaryHash,
    backendArchiveSha256: producer.archiveSha256,
  };
  const descriptor = {
    rawTracePath: join(directory, "client.jsonl"),
    rawWirePath: join(directory, "control.json"),
    normalWirePath: join(directory, "normal.json"),
  };
  write(`${binary}.h2-build.json`, sidecar);
  write(descriptor.rawWirePath, raw);
  write(descriptor.normalWirePath, raw);
  writeFileSync(descriptor.rawTracePath, trace);
  return {
    directory,
    binary,
    source,
    native,
    raw,
    sidecar,
    descriptor,
    options: { root, verifyBackend: async () => producer },
  };
}
async function using(callback) {
  const data = fixture();
  try {
    await callback(data);
  } finally {
    rmSync(data.directory, { recursive: true, force: true });
  }
}
const load = (data) =>
  readNativeH2Evidence(data.native, data.binary, data.descriptor, data.options);

test("reader rebuilds both-run proof from exact raw files and binds current source/binary", async () =>
  using(async (data) => {
    const result = await load(data);
    assert.equal(result.verified, true);
    assert.equal(result.separateExecutions, true);
    assert.equal(result.parsed.scopedWireJoins, 16);
    assert.equal(result.normalPriorities.length, 18);
    assert.equal(result.lifecycle.nativeSource.sha256, data.source.sha256);
    assert.equal(result.lifecycle.traces.native.pins.producerSha256, binarySha256(data.binary));
  }));

test("missing or stale clean-build sidecar cannot create proof", async () => {
  const mutations = [
    (data) => rmSync(`${data.binary}.h2-build.json`),
    (data) => {
      data.sidecar.cleanBuild = false;
      write(`${data.binary}.h2-build.json`, data.sidecar);
    },
    (data) => {
      data.sidecar.binarySha256 = "wrong";
      write(`${data.binary}.h2-build.json`, data.sidecar);
    },
    (data) => {
      data.sidecar.source.sha256 = "wrong";
      write(`${data.binary}.h2-build.json`, data.sidecar);
    },
    (data) => {
      data.sidecar.backendArchiveSha256 = "wrong";
      write(`${data.binary}.h2-build.json`, data.sidecar);
    },
  ];
  for (const mutate of mutations)
    await using(async (data) => {
      mutate(data);
      await assert.rejects(load(data));
    });
});

test("source, binary-before, measured artifact and control-build mismatches fail", async () => {
  const mutations = [
    (data) => {
      data.native = structuredClone(data.native);
      data.native.build.nativeSourceSha256 = "wrong";
    },
    (data) => {
      const raw = structuredClone(data.raw);
      raw.binaryBefore = "wrong";
      write(data.descriptor.normalWirePath, raw);
    },
    (data) => {
      const raw = structuredClone(data.raw);
      raw.run.binarySha256 = "wrong";
      write(data.descriptor.rawWirePath, raw);
    },
    (data) => {
      const raw = structuredClone(data.raw);
      raw.nativeSource.sha256 = "wrong";
      write(data.descriptor.rawWirePath, raw);
    },
    (data) => {
      const raw = structuredClone(data.raw);
      raw.nativeSource.fileCount = 0;
      write(data.descriptor.normalWirePath, raw);
    },
    (data) => {
      data.native = { ...data.native, requests: [] };
    },
    (data) => {
      const raw = structuredClone(data.raw);
      raw.run.build = {};
      write(data.descriptor.rawWirePath, raw);
    },
    (data) => {
      data.descriptor.rawTracePath = join(data.directory, "missing");
    },
    (data) => {
      data.descriptor.rawWirePath = join(data.directory, "missing");
    },
    (data) => {
      data.options.verifyBackend = async () => {
        throw Error("archive invalid");
      };
    },
  ];
  for (const mutate of mutations)
    await using(async (data) => {
      mutate(data);
      await assert.rejects(load(data));
    });
});

test("invalid untraced parent, band or traced state cannot be supported by a control", async () => {
  for (const dependency of [999, 13, 9])
    await using(async (data) => {
      const raw = structuredClone(data.raw);
      const row = raw.requests.find((row) => row.tier === "render" && row.kind === "fetch");
      row.streamPriority.dependency = dependency;
      write(data.descriptor.normalWirePath, raw);
      await assert.rejects(load(data), /parent identity or band/);
    });
  await using(async (data) => {
    writeFileSync(data.descriptor.rawTracePath, trace.toString().trimEnd());
    await assert.rejects(load(data), /unsealed/);
  });
  await using(async (data) => {
    const raw = structuredClone(data.raw);
    raw.run.errors.push("error");
    write(data.descriptor.rawWirePath, raw);
    await assert.rejects(load(data), /incomplete/);
  });
});

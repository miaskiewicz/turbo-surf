import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { collectorHashes } from "./chrome-identity-battery.mjs";
import {
  artifactSha256,
  binarySha256,
  gateH2Parity,
  nativeSourceManifest,
  parityGateFailed,
} from "./h2-parity-gate.mjs";
import { applyNativeH2Gate, checkExit, EXIT } from "./reversion-chrome.mjs";

const read = (file) => JSON.parse(readFileSync(new URL(file, import.meta.url)));

test(
  "source manifest does not traverse the build directory",
  { skip: process.platform === "win32" },
  () => {
    const directory = mkdtempSync(join(tmpdir(), "h2-source-exclusion-"));
    const rust = join(directory, "rust"),
      target = join(rust, "target");
    mkdirSync(target, { recursive: true });
    writeFileSync(join(rust, "lib.rs"), "pub fn source() {}\n");
    writeFileSync(join(directory, "rust-toolchain.toml"), "[toolchain]\n");
    chmodSync(target, 0);
    try {
      assert.equal(nativeSourceManifest(directory).fileCount, 2);
    } finally {
      chmodSync(target, 0o700);
      rmSync(directory, { recursive: true, force: true });
    }
  },
);
const lifecycle = read("./fixtures/h2-priority-lifetimes-chrome156.json");
const root = fileURLToPath(new URL("../../", import.meta.url));
const source = nativeSourceManifest(root);
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const delta = {
  area: "request",
  type: "stream-priority",
  class: "tell",
  tier: "render",
  kind: "fetch-post",
  key: "fetch-post@A#POST#0",
  expected: { exclusive: true, dependency: 1, weight: 220 },
  actual: {
    exclusive: true,
    dependency: lifecycle.traces.native.events.find(
      (event) => event.type === "dispatch" && event.key === "fetch-post#POST",
    ).dependency,
    weight: 220,
  },
};
const parity = { deltas: [delta], summary: { tell: 1 } };
const native = {
  build: { ...lifecycle.nativeBuild, nativeSourceSha256: source.sha256 },
  collector: collectorHashes(),
  requests: [],
};
const chrome = { ...read("./fixtures/chrome-identity-156.json"), collector: collectorHashes() };
// Synthetic positive contract only: no production binary capture exists yet.
function context() {
  return {
    chrome,
    collector: collectorHashes(),
    source,
    binary: lifecycle.traces.native.pins.producerSha256,
    evidence: {
      producer: {
        kind: "production",
        verified: true,
        backendSourceSha256: "same",
        publishedBackendSourceSha256: "same",
      },
      nativeArtifactSha256: artifactSha256(native),
      lifecycle: { ...structuredClone(lifecycle), nativeBuild: native.build, nativeSource: source },
    },
  };
}
const gate = (ctx = context(), rows = parity) => gateH2Parity(rows, native, ctx);

test("synthetic production contract replaces gate failure, never raw parity rows", () => {
  const before = structuredClone(parity);
  const result = gate();
  assert.equal(result.status, "pass");
  assert.equal(result.rawTellCount, 1);
  assert.equal(result.remainingTellCount, 0);
  assert.deepEqual(parity, before);
  assert.equal(checkExit({ status: "current", parity, h2BehaviorGate: result }), EXIT.ok);
  assert.equal(checkExit({ status: "current", parity }), EXIT.nativeDrift);
  const other = {
    deltas: [delta, { area: "js", type: "value", class: "tell" }],
    summary: { tell: 2 },
  };
  const withOther = gate(context(), other);
  assert.equal(withOther.remainingTellCount, 1);
  assert.equal(
    checkExit({ status: "current", parity: other, h2BehaviorGate: withOther }),
    EXIT.nativeDrift,
  );
  assert.equal(parityGateFailed({}), false);
  const exact = gate(context(), { deltas: [], summary: {} });
  assert.equal(exact.status, "not-needed");
  assert.equal(parityGateFailed({ h2BehaviorGate: exact }), false);
});

test("missing proof, diagnostic backend, wrong actual binary/source/artifact fail closed", () => {
  const cases = [
    [
      "missing-lifecycle-evidence",
      (ctx) => {
        ctx.evidence = null;
      },
    ],
    [
      "non-production-evidence",
      (ctx) => {
        ctx.evidence.producer.kind = "diagnostic";
      },
    ],
    [
      "patched-backend-evidence",
      (ctx) => {
        ctx.evidence.producer.backendSourceSha256 = "patched";
      },
    ],
    [
      "patched-backend-evidence",
      (ctx) => {
        delete ctx.evidence.producer;
      },
    ],
    [
      "native-binary",
      (ctx) => {
        ctx.binary = "wrong";
      },
    ],
    [
      "native-source",
      (ctx) => {
        ctx.source = {};
      },
    ],
    [
      "native-source",
      (ctx) => {
        ctx.source = null;
      },
    ],
    [
      "native-artifact",
      (ctx) => {
        ctx.evidence.nativeArtifactSha256 = "wrong";
      },
    ],
    [
      "native-build",
      (ctx) => {
        ctx.evidence.lifecycle.nativeBuild = {};
      },
    ],
    [
      "collector-source",
      (ctx) => {
        ctx.collector = {};
      },
    ],
    [
      "chrome-product",
      (ctx) => {
        ctx.chrome = { ...chrome, browser: { ...chrome.browser, product: "wrong" } };
      },
    ],
    [
      "chrome-product",
      (ctx) => {
        ctx.chrome = { ...chrome, browser: null };
      },
    ],
    [
      "chrome-binary",
      (ctx) => {
        ctx.evidence.lifecycle.controlProtocol.browser.executableSha256 = "wrong";
      },
    ],
  ];
  for (const [reason, change] of cases) {
    const ctx = context();
    change(ctx);
    const result = gate(ctx);
    assert.equal(result.status, "fail", reason);
    assert.ok(result.failures.includes(reason), reason);
    assert.equal(result.remainingTellCount, 1);
    assert.equal(
      checkExit({ status: "current", parity, h2BehaviorGate: result }),
      EXIT.nativeDrift,
    );
  }
});

test("bad lifecycle, missing requests and wrong current priorities cannot be waived", () => {
  for (const change of [
    (proof) => {
      proof.traces.native.events.pop();
    },
    (proof) => {
      proof.traces.native.events = [];
      proof.traces.native.pins.eventsSha256 = sha("[]");
    },
    (proof) => {
      delete proof.traces.native.events;
    },
    (proof) => {
      delete proof.traces.native.pins;
    },
    (proof) => {
      proof.traces.chrome.pins.collector = {};
    },
  ]) {
    const ctx = context();
    change(ctx.evidence.lifecycle);
    assert.equal(gate(ctx).status, "fail");
  }
  for (const change of [
    (row) => {
      row.actual.weight = 1;
    },
    (row) => {
      row.actual.exclusive = false;
    },
    (row) => {
      row.actual.dependency = 11;
    },
    (row) => {
      row.tier = "nojs";
    },
    (row) => {
      row.kind = "unknown";
    },
    (row) => {
      delete row.key;
    },
    (row) => {
      row.actual = null;
    },
  ]) {
    const rows = structuredClone(parity);
    change(rows.deltas[0]);
    assert.equal(gate(context(), rows).status, "fail");
  }
});

test("ordinary battery report helper hashes actual executable and current native sources", async () => {
  const directory = mkdtempSync(join(tmpdir(), "h2-gate-contract-"));
  try {
    const path = join(directory, "native");
    writeFileSync(path, "synthetic executable contract");
    const ctx = context();
    ctx.evidence.lifecycle.traces.native.pins.producerSha256 = binarySha256(path);
    const report = { status: "current", parity: structuredClone(parity) };
    await applyNativeH2Gate(report, chrome, native, path, ctx.evidence, {
      readEvidence: async () => ctx.evidence,
    });
    assert.equal(report.h2BehaviorGate.status, "pass");
    assert.equal(checkExit(report), EXIT.ok);
    writeFileSync(path, "different executable");
    await applyNativeH2Gate(report, chrome, native, path, ctx.evidence, {
      readEvidence: async () => ctx.evidence,
    });
    assert.equal(report.h2BehaviorGate.status, "fail");
    await applyNativeH2Gate(report, chrome, native, path);
    assert.deepEqual(report.h2BehaviorGate.failures, ["missing-lifecycle-evidence"]);
    assert.equal(checkExit(report), EXIT.nativeDrift);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("historical source evidence cannot certify a changed checkout", () => {
  const ctx = context();
  ctx.source = { ...ctx.source, sha256: "f".repeat(64) };
  ctx.evidence.lifecycle.nativeSource = lifecycle.nativeSource;
  assert.notEqual(ctx.source.sha256, lifecycle.nativeSource.sha256);
  const result = gate(ctx);
  assert.equal(result.status, "fail");
  assert.ok(result.failures.includes("native-source"));
});

test("source and artifact hashes are deterministic", () => {
  assert.ok(source.fileCount >= lifecycle.nativeSource.fileCount);
  assert.match(source.sha256, /^[a-f0-9]{64}$/);
  assert.equal(
    artifactSha256({ z: null, a: [2, { z: 1, a: "x" }] }),
    artifactSha256({ a: [2, { a: "x", z: 1 }], z: null }),
  );
});

test("zero literal deltas still require behavior proof for a real H2 cold page", () => {
  const measured = { ...native, requests: [{ protocol: "h2", tier: "render" }] };
  const result = gateH2Parity({ deltas: [], summary: {} }, measured, {
    ...context(),
    evidence: null,
  });
  assert.equal(result.required, true);
  assert.equal(result.status, "fail");
  assert.equal(parityGateFailed({ h2BehaviorGate: result }), true);
});

test("same version alone cannot replace revision, V8 or protocol settings evidence", () => {
  for (const key of ["revision", "v8"]) {
    const ctx = context();
    ctx.chrome = structuredClone(chrome);
    ctx.chrome.browser[key] = "wrong";
    assert.ok(gate(ctx).failures.includes(`chrome-${key}`));
  }
  const ctx = context();
  ctx.evidence.lifecycle.controlProtocol.transport.h2.settings.push({ id: 99, value: 1 });
  assert.ok(gate(ctx).failures.includes("chrome-h2-protocol"));
  const passed = gate();
  assert.equal(passed.control.distinctExecutables, true);
  assert.equal(passed.control.tlsIdentityEquivalent, false);
});

test("each frozen/control producer and every priority band remains independently pinned", () => {
  const changes = [
    (ctx) => {
      delete ctx.evidence.lifecycle.controlProtocol;
    },
    (ctx) => {
      ctx.chrome = { ...chrome, connections: undefined };
    },
    (ctx) => {
      ctx.chrome = { ...chrome, browser: { ...chrome.browser, executableSha256: undefined } };
      delete ctx.evidence.lifecycle.controlProtocol.frozenBrowser.executableSha256;
    },
    (ctx) => {
      ctx.evidence.lifecycle.controlProtocol.weights = undefined;
    },
    (ctx) => {
      ctx.chrome = { ...chrome, requests: undefined };
    },
    (ctx) => {
      ctx.evidence.lifecycle.controlProtocol.weights[0].weight = 1;
    },
    (ctx) => {
      ctx.evidence.lifecycle.controlProtocol.weights[0].exclusive = false;
    },
    (ctx) => {
      ctx.chrome = structuredClone(chrome);
      ctx.chrome.requests.find((row) => row.kind === "nav").streamPriority.exclusive = false;
    },
  ];
  for (const change of changes) {
    const ctx = context();
    change(ctx);
    assert.equal(gate(ctx).status, "fail");
  }
});

test("distinct execution policy never labels untraced client lifetime as directly verified", () => {
  const ctx = context();
  ctx.evidence.separateExecutions = true;
  ctx.evidence.normalPriorities = [
    { type: "dispatch", key: "fetch-post#POST", dependency: 3, weight: 220, exclusive: true },
  ];
  const rows = structuredClone(parity);
  rows.deltas[0].actual.dependency = 3;
  const result = gate(ctx, rows);
  assert.equal(result.status, "pass");
  assert.match(result.executions, /untraced client lifetime not directly verified/);
  assert.deepEqual(rows.deltas[0].actual, { dependency: 3, weight: 220, exclusive: true });
  delete ctx.evidence.normalPriorities;
  assert.equal(gate(ctx, rows).status, "fail");
});

test("favicon priority must match the measured untraced dispatch", () => {
  const ctx = context();
  ctx.evidence.separateExecutions = true;
  ctx.evidence.normalPriorities = [
    { type: "dispatch", key: "favicon#GET", dependency: 0, weight: 220, exclusive: true },
  ];
  const rows = structuredClone(parity);
  rows.deltas = [
    {
      area: "request",
      type: "stream-priority",
      tier: "render",
      kind: "favicon",
      key: "favicon@A#GET#0",
      class: "tell",
      expected: { dependency: 5, weight: 220, exclusive: true },
      actual: { dependency: 0, weight: 220, exclusive: true },
    },
  ];
  assert.equal(gate(ctx, rows).status, "pass");
  ctx.evidence.normalPriorities[0].dependency = 1;
  assert.equal(gate(ctx, rows).status, "fail");
});

test("parity verdict handles missing gates and explicit color failures", () => {
  assert.equal(parityGateFailed({}), false);
  assert.equal(parityGateFailed({ parity: { summary: { tell: 1 } } }), true);
  assert.equal(parityGateFailed({ colorSchemeGate: { status: "fail" } }), true);
  assert.equal(
    parityGateFailed({ h2BehaviorGate: { status: "fail", remainingTellCount: 0 } }),
    true,
  );
  assert.equal(
    parityGateFailed({
      parity: { summary: { tell: 1 } },
      colorSchemeGate: { status: "pass", satisfiedNativeTellCount: 1 },
    }),
    false,
  );
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  COLOR_HEADER,
  captureColorScheme,
  colorHost,
  gateColorScheme,
} from "./color-scheme-gate.mjs";
import { artifactSha256, parityGateFailed } from "./h2-parity-gate.mjs";
import { diffParity, NOJS_KINDS, RENDER_KINDS } from "./identity-diff.mjs";
import { checkExit, checkMode, cliArgs, colorCheckPins, drift, EXIT } from "./reversion-chrome.mjs";

const frozen = JSON.parse(
  readFileSync(new URL("./fixtures/chrome-identity-156.json", import.meta.url)),
);
const liveNative = JSON.parse(
  readFileSync(new URL("./fixtures/color-scheme-native-112-2026-12-04.json", import.meta.url)),
);
const knownGaps = JSON.parse(
  readFileSync(new URL("./chrome-identity-known-gaps.json", import.meta.url)),
);
const theme = (fixture, value) => {
  for (const request of fixture.requests)
    for (const header of request.headers) if (header[0] === COLOR_HEADER) header[1] = value;
  return fixture;
};
const nativeFrom = (chrome) => ({
  ...structuredClone(chrome),
  subject: "turbo-surf",
  build: { nativeSourceSha256: "a".repeat(64), reportedFullVersion: "156.0.8078.80" },
  binarySha256: "b".repeat(64),
  requests: [
    ["nojs", NOJS_KINDS],
    ["render", RENDER_KINDS],
  ].flatMap(([tier, kinds]) =>
    chrome.requests
      .filter((row) => kinds.includes(row.kind))
      .map((row) => ({ ...structuredClone(row), tier: row.kind === "favicon" ? null : tier })),
  ),
});

function setup(saved = "dark", live = "light", actual = live) {
  const baseline = theme(structuredClone(frozen), saved);
  const before = theme(structuredClone(frozen), live);
  const after = structuredClone(before);
  const start = Date.parse(before.collectedAt);
  after.collectedAt = new Date(start + 3).toISOString();
  const native = theme(nativeFrom(before), actual);
  const context = {
    // The test capture is a frozen macOS fixture, regardless of the test host.
    host: { ...colorHost(), ...before.environment },
    source: { fileCount: 123, sha256: "a".repeat(64) },
    binary: native.binarySha256,
    chromeBinary: before.browser.executableSha256,
    chromeVersion: "156.0.8078.80",
    collector: before.collector,
  };
  const evidence = {
    before,
    after,
    hostBefore: context.host,
    hostAfter: context.host,
    sourceBefore: context.source,
    sourceAfter: context.source,
    binaryBefore: context.binary,
    binaryAfter: context.binary,
    nativeArtifactSha256: artifactSha256(native),
    captureTimes: [start, start + 1, start + 2, start + 3],
  };
  return { baseline, before, after, native, context, evidence };
}

function assess(state) {
  const parity = diffParity(state.baseline, state.native);
  const chromeDrift = drift(state.baseline, state.before);
  const colorSchemeGate = gateColorScheme(
    state.baseline,
    state.native,
    parity,
    chromeDrift,
    state.evidence,
    state.context,
  );
  return { parity, chromeDrift, colorSchemeGate, status: "current" };
}

test("light ↔ dark requires fresh Chrome agreement; raw frozen/native values stay intact", () => {
  for (const [saved, live] of [
    ["light", "dark"],
    ["dark", "light"],
    ["dark", "dark"],
  ]) {
    const state = setup(saved, live);
    const report = assess(state);
    const count = saved === live ? 0 : 3;
    assert.equal(report.colorSchemeGate.status, "pass");
    assert.equal(report.colorSchemeGate.satisfiedNativeTellCount, count);
    assert.equal(report.colorSchemeGate.satisfiedChromeDriftCount, count ? 2 : 0);
    assert.equal(report.parity.summary.tell ?? 0, count);
    assert.equal(report.chromeDrift.length, count ? 2 : 0);
    for (const delta of report.parity.deltas) {
      assert.equal(delta.expected, saved);
      assert.equal(delta.actual, live);
      assert.equal(delta.class, "tell");
    }
    assert.deepEqual(report.colorSchemeGate.evidence.native, state.native);
    assert.equal(checkExit(report), EXIT.ok);
    assert.equal(
      parityGateFailed({
        ...report,
        h2BehaviorGate: { status: "pass", remainingTellCount: count },
      }),
      false,
    );
  }
});

test("real same-host conflicts fail even if frozen/native values agree", () => {
  for (const [saved, live, actual] of [
    ["light", "dark", "light"],
    ["dark", "light", "dark"],
    ["dark", "dark", "light"],
  ]) {
    const report = assess(setup(saved, live, actual));
    assert.deepEqual(report.colorSchemeGate.failures, ["native-color-scheme-conflict"]);
    assert.equal(report.colorSchemeGate.satisfiedNativeTellCount, 0);
    assert.equal(parityGateFailed(report), true);
    if (!report.chromeDrift.length) assert.equal(checkExit(report), EXIT.nativeDrift);
  }
  const state = setup();
  theme(state.after, "dark");
  assert.deepEqual(assess(state).colorSchemeGate.failures, ["host-color-scheme-changed"]);
});

function withLiveNativeRows(state, value) {
  state.native.requests = state.native.requests
    .filter((row) => !["favicon", "ch-sub", "ch-next"].includes(row.kind))
    .concat(structuredClone(liveNative.nativeRequests));
  theme(state.native, value);
  state.evidence.nativeArtifactSha256 = artifactSha256(state.native);
  return state;
}

test("real native wire rows omit favicon without masking its raw known gap", () => {
  assert.equal(
    artifactSha256(liveNative.nativeRequests),
    liveNative.provenance.requestProjectionSha256,
  );
  assert.deepEqual(
    liveNative.nativeRequests.map(({ kind, tier }) => [kind, tier]),
    [
      ["ch-next", "nojs"],
      ["ch-sub", "render"],
    ],
  );
  for (const [saved, live] of [
    ["dark", "dark"],
    ["light", "dark"],
    ["dark", "light"],
  ]) {
    const state = withLiveNativeRows(setup(saved, live), live);
    const parity = diffParity(state.baseline, state.native, { knownGaps });
    const raw = structuredClone(parity);
    const chromeDrift = drift(state.baseline, state.before);
    const gate = gateColorScheme(
      state.baseline,
      state.native,
      parity,
      chromeDrift,
      state.evidence,
      state.context,
    );
    assert.equal(gate.status, "pass");
    assert.equal(gate.satisfiedNativeTellCount, saved === live ? 0 : 2);
    assert.equal(gate.satisfiedChromeDriftCount, saved === live ? 0 : 2);
    const favicon = parity.deltas.filter((delta) => delta.kind === "favicon");
    assert.equal(favicon.length, 5);
    assert.ok(
      favicon.every((delta) => delta.type === "request-missing" && delta.class === "known-gap"),
    );
    assert.deepEqual(parity, raw);
  }
});

test("absent native favicon cannot excuse missing, duplicate or wrong supported evidence", () => {
  for (const mutate of [
    (s) => {
      s.native.requests = s.native.requests.filter((row) => row.kind !== "ch-sub");
    },
    (s) => {
      s.native.requests = s.native.requests.filter((row) => row.kind !== "ch-next");
    },
    (s) => {
      s.native.requests.push(
        structuredClone(s.native.requests.find((row) => row.kind === "ch-sub")),
      );
    },
    (s) => {
      s.native.requests.push(
        structuredClone(s.native.requests.find((row) => row.kind === "ch-next")),
      );
    },
    (s) => {
      s.native.requests.find((row) => row.kind === "ch-sub").tier = "nojs";
    },
    (s) => {
      theme(s.native, "bad");
    },
    (s) => {
      theme(s.native, "light");
    },
    (s) => {
      const r = s.native.requests.find((row) => row.kind === "ch-sub");
      r.headers = r.headers.filter(([name]) => name !== COLOR_HEADER);
    },
    (s) => {
      s.native.requests.find((row) => row.kind === "ch-sub").headers.push([COLOR_HEADER, "dark"]);
    },
    (s) => {
      const r = structuredClone(
        s.baseline.requests.find((row) => row.kind === "favicon" && row.origin === "C"),
      );
      r.headers.find(([name]) => name === COLOR_HEADER)[1] = "light";
      s.native.requests.push(r);
    },
  ]) {
    const state = withLiveNativeRows(setup("dark", "dark"), "dark");
    mutate(state);
    state.evidence.nativeArtifactSha256 = artifactSha256(state.native);
    const parity = diffParity(state.baseline, state.native, { knownGaps });
    const gate = gateColorScheme(
      state.baseline,
      state.native,
      parity,
      [],
      state.evidence,
      state.context,
    );
    assert.equal(gate.status, "fail", mutate.toString());
    assert.equal(gate.satisfiedNativeTellCount, 0);
    assert.equal(parityGateFailed({ parity, colorSchemeGate: gate }), true);
  }
});

test("missing, malformed and stale proof cannot explain a frozen color tell", () => {
  const mutations = [
    (s) => {
      s.evidence = null;
    },
    (s) => {
      delete s.evidence.before;
    },
    (s) => {
      delete s.evidence.after;
    },
    (s) => {
      s.before.subject = "turbo-surf";
    },
    (s) => {
      s.native.subject = "chrome";
    },
    (s) => {
      s.before.schemaVersion = 2;
    },
    (s) => {
      s.after.missing = ["ch-sub"];
    },
    (s) => {
      s.before.errors = ["failed"];
    },
    (s) => {
      s.native.pageErrors = ["script failed"];
    },
    (s) => {
      delete s.after.pageErrors;
    },
    (s) => {
      s.after.collector = {};
    },
    (s) => {
      s.evidence.hostBefore = null;
    },
    (s) => {
      s.evidence.hostAfter = { ...s.context.host, hostnameSha256: "c".repeat(64) };
    },
    (s) => {
      s.before.environment = { ...s.before.environment, osRelease: "99.0.0" };
    },
    (s) => {
      s.evidence.sourceBefore = {};
    },
    (s) => {
      s.evidence.sourceAfter = null;
    },
    (s) => {
      s.context.source = { ...s.context.source, sha256: "bad" };
    },
    (s) => {
      s.context.source = { ...s.context.source, fileCount: 0 };
    },
    (s) => {
      s.context.source = { ...s.context.source, fileCount: 1.5 };
    },
    (s) => {
      delete s.native.build.nativeSourceSha256;
    },
    (s) => {
      s.context.binary = "bad";
    },
    (s) => {
      delete s.native.binarySha256;
    },
    (s) => {
      s.evidence.binaryBefore = "c".repeat(64);
    },
    (s) => {
      s.evidence.binaryAfter = null;
    },
    (s) => {
      s.evidence.nativeArtifactSha256 = "c".repeat(64);
    },
    (s) => {
      s.context.chromeBinary = "bad";
    },
    (s) => {
      delete s.before.browser;
    },
    (s) => {
      s.after.browser.revision = "other";
    },
    (s) => {
      s.baseline.browser.product = "Chrome/158.0.1.2";
    },
    (s) => {
      s.context.chromeVersion = "158.0.1.2";
    },
    (s) => {
      delete s.native.build;
    },
    (s) => {
      s.native.build.reportedFullVersion = "158.0.1.2";
    },
  ];
  for (const mutate of mutations) {
    const state = setup();
    mutate(state);
    const parity = diffParity(state.baseline, state.native);
    const gate = gateColorScheme(
      state.baseline,
      state.native,
      parity,
      [],
      state.evidence,
      state.context,
    );
    assert.equal(gate.status, "fail", mutate.toString());
    assert.equal(gate.satisfiedNativeTellCount, 0);
    assert.equal(parityGateFailed({ parity, colorSchemeGate: gate }), true);
  }
});

test("capture windows reject missing, malformed, stale and reversed timestamps", () => {
  const mutations = [
    (s) => {
      delete s.evidence.captureTimes;
    },
    (s) => {
      s.evidence.captureTimes = [1];
    },
    (s) => {
      s.evidence.captureTimes[0] = 0;
    },
    (s) => {
      s.evidence.captureTimes[0] = "bad";
    },
    (s) => {
      s.evidence.captureTimes.reverse();
    },
    (s) => {
      s.before.collectedAt = "bad";
    },
    (s) => {
      s.before.collectedAt = "2000-01-01T00:00:00Z";
    },
    (s) => {
      s.after.collectedAt = "2099-01-01T00:00:00Z";
    },
  ];
  for (const mutate of mutations) {
    const state = setup();
    mutate(state);
    assert.deepEqual(assess(state).colorSchemeGate.failures, ["capture-order"]);
  }
});

test("malformed browser identity and request records fail closed", () => {
  for (const mutate of [
    (s) => {
      s.context.chromeVersion = "bad";
    },
    (s) => {
      s.baseline.browser.revision = s.before.browser.revision = s.after.browser.revision = "";
    },
    (s) => {
      s.baseline.browser.v8 = s.before.browser.v8 = s.after.browser.v8 = null;
    },
    (s) => {
      s.before.requests.push(null);
    },
    (s) => {
      s.after.requests.push("bad");
    },
  ]) {
    const state = setup();
    const parity = diffParity(state.baseline, state.native);
    mutate(state);
    assert.equal(
      gateColorScheme(state.baseline, state.native, parity, [], state.evidence, state.context)
        .status,
      "fail",
    );
  }
});

test("local orchestration binds native execution between fresh Chrome captures", async () => {
  const state = setup();
  const events = [];
  let chromeCount = 0;
  let tick = state.evidence.captureTimes[0];
  const control = await captureColorScheme({
    chrome: async () => {
      events.push("chrome");
      return chromeCount++ ? state.after : state.before;
    },
    native: async () => {
      events.push("native");
      return { native: state.native, directory: "/capture" };
    },
    pins: () => {
      events.push("pins");
      return structuredClone(state.context);
    },
    now: () => tick++,
  });
  assert.deepEqual(events, ["pins", "chrome", "native", "chrome", "pins"]);
  assert.deepEqual(control.evidence, state.evidence);
  assert.deepEqual(control.context, state.context);
  assert.equal(control.measured, state.before);
  assert.equal(control.captured.directory, "/capture");
  state.evidence = control.evidence;
  assert.equal(checkExit(assess(state)), EXIT.ok);
});

test("check mode uses the fresh real-collector control and keeps raw drift reports", async () => {
  for (const [major, version] of [
    [156, "156.0.8078.80"],
    [999, "156.0.8078.80"],
    [156, "158.0.1.2"],
  ]) {
    const state = setup();
    state.context.chromeVersion = version;
    const calls = [];
    let tick = state.evidence.captureTimes[0];
    let count = 0;
    const report = {
      status: "current",
      registryDefault: 156,
      chrome: { executable: "/chrome", version: state.context.chromeVersion },
    };
    const operations = {
      collect: async ({ chrome }) => {
        assert.equal(chrome, "/chrome");
        calls.push("chrome");
        return count++ ? state.after : state.before;
      },
      nativeBinary: async (path) => {
        assert.equal(path, "/native");
        return path;
      },
      collectNativeWithH2Trace: async (path) => {
        assert.equal(path, "/native");
        calls.push("native");
        return { native: state.native, directory: "/capture", evidence: { captured: true } };
      },
      withWssRow: async (parity) => parity,
      applyNativeH2Gate: async (target, baseline, native, binary, evidence) => {
        assert.equal(baseline, state.baseline);
        assert.equal(native, state.native);
        assert.equal(binary, "/native");
        assert.deepEqual(evidence, { captured: true });
        target.h2BehaviorGate = { status: "pass", remainingTellCount: target.parity.summary.tell };
      },
      pins: (binary, chrome) => {
        assert.equal(binary, "/native");
        assert.equal(chrome, report.chrome);
        return structuredClone(state.context);
      },
      now: () => tick++,
    };
    const result = await checkMode(
      cliArgs(["--native", "/native"]),
      report,
      { major, baseline: state.baseline },
      operations,
    );
    assert.equal(result, version.startsWith("156.") ? EXIT.ok : EXIT.nativeDrift);
    assert.deepEqual(calls, ["chrome", "native", "chrome"]);
    assert.equal(report.parity.summary.tell, 3);
    assert.equal(
      report.chromeDrift?.length ?? 0,
      major === 156 && version.startsWith("156.") ? 2 : 0,
    );
    assert.equal(
      report.colorSchemeGate.satisfiedNativeTellCount,
      version.startsWith("156.") ? 3 : 0,
    );
    assert.deepEqual(report.h2Capture, { directory: "/capture", proofError: undefined });
  }
});

test("offline and skipped-native checks never invent fresh native evidence", async () => {
  for (const status of ["current", "new-build"])
    assert.equal(
      await checkMode(cliArgs(["--offline"]), { status }, {}),
      status === "current" ? EXIT.ok : EXIT.newer,
    );
  const state = setup();
  for (const [major, baseline, flags] of [
    [156, state.baseline, ["--skip-native"]],
    [999, null, []],
  ]) {
    const report = {
      status: "current",
      chrome: { executable: "/chrome", version: state.context.chromeVersion },
    };
    const result = await checkMode(
      cliArgs(flags),
      report,
      { major, baseline },
      { collect: async () => state.before },
    );
    assert.equal(result, major === 156 ? EXIT.chromeDrift : EXIT.ok);
    assert.equal(report.colorSchemeGate, undefined);
  }
  const path = new URL("./fixtures/chrome-identity-156.json", import.meta.url).pathname;
  const pins = colorCheckPins(path, { executable: path, version: state.context.chromeVersion });
  assert.equal(pins.binary, pins.chromeBinary);
  assert.equal(pins.host.hostnameSha256, state.context.host.hostnameSha256);
  assert.equal(pins.source.fileCount > 0, true);
});

test("exact kinds, tiers, origin, methods and three singular color values are required", () => {
  const mutations = [
    (f) => {
      f.requests = null;
    },
    (f) => {
      f.requests = f.requests.filter((row) => row.kind !== "ch-sub");
    },
    (f) => {
      f.requests.push(structuredClone(f.requests.find((row) => row.kind === "ch-next")));
    },
    (f) => {
      f.requests.find((row) => row.kind === "ch-sub").origin = "A";
    },
    (f) => {
      f.requests.find((row) => row.kind === "ch-sub").method = "POST";
    },
    (f) => {
      f.requests.find((row) => row.kind === "ch-sub").tier = "wrong";
    },
    (f) => {
      f.requests.find((row) => row.kind === "ch-sub").headers = null;
    },
    (f) => {
      const r = f.requests.find((row) => row.kind === "ch-sub");
      r.headers = r.headers.filter(([name]) => name !== COLOR_HEADER);
    },
    (f) => {
      f.requests.find((row) => row.kind === "ch-sub").headers.push([COLOR_HEADER, "light"]);
    },
    (f) => {
      f.requests
        .find((row) => row.kind === "ch-sub")
        .headers.find(([name]) => name === COLOR_HEADER)
        .push("extra");
    },
    (f) => {
      theme(f, undefined);
    },
    (f) => {
      theme(f, "blue");
    },
    (f) => {
      const header = f.requests
        .find((row) => row.kind === "ch-sub")
        .headers.find(([name]) => name === COLOR_HEADER);
      header[1] = header[1] === "dark" ? "light" : "dark";
    },
    (f) => {
      f.requests[0].headers.push([COLOR_HEADER.toUpperCase(), "light"]);
    },
    (f) => {
      f.requests[0].headers.push([COLOR_HEADER, "light"]);
    },
  ];
  for (const side of ["baseline", "before", "after", "native"])
    for (const mutate of mutations) {
      const state = setup();
      // Test row validation directly even when a malformed row cannot be diffed.
      const parity = diffParity(state.baseline, state.native);
      mutate(state[side]);
      state.evidence.nativeArtifactSha256 = artifactSha256(state.native);
      const gate = gateColorScheme(
        state.baseline,
        state.native,
        parity,
        [],
        state.evidence,
        state.context,
      );
      assert.equal(gate.status, "fail", `${side}: ${mutate}`);
      assert.deepEqual(gate.failures, ["malformed-color-scheme-rows"]);
    }
});

test("proof explains only exact color deltas; other tells and H2 failure remain", () => {
  const state = setup();
  state.before.requests.push({ kind: "unrelated", headers: null });
  const report = assess(state);
  const color = report.parity.deltas[0];
  const variants = [
    { area: "js" },
    { type: "header-extra" },
    { header: "other" },
    { key: "other" },
    { expected: "other" },
    { actual: "other" },
    { tier: "other" },
    { class: "known-gap" },
    { kind: "other" },
  ].map((change) => ({ ...color, ...change }));
  const parity = { deltas: [...report.parity.deltas, ...variants], summary: { tell: 20 } };
  const gate = gateColorScheme(
    state.baseline,
    state.native,
    parity,
    variants,
    state.evidence,
    state.context,
  );
  assert.equal(gate.satisfiedNativeTellCount, 3);
  assert.equal(gate.satisfiedChromeDriftCount, 0);
  assert.equal(parityGateFailed({ parity, colorSchemeGate: gate }), true);
  assert.equal(
    parityGateFailed({ ...report, h2BehaviorGate: { status: "fail", remainingTellCount: 3 } }),
    true,
  );
  assert.equal(
    checkExit({ ...report, chromeDrift: [...report.chromeDrift, { area: "js" }] }),
    EXIT.chromeDrift,
  );
});

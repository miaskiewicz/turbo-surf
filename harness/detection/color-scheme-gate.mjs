// Frozen values stay raw. Only a fresh, bracketed Chrome control can explain drift.
import { hostname, release } from "node:os";
import { isDeepStrictEqual as equal } from "node:util";
import { artifactSha256 } from "./h2-parity-gate.mjs";

export const COLOR_HEADER = "sec-ch-prefers-color-scheme";
const ROWS = [
  ["ch-sub", "render"],
  ["ch-next", "nojs"],
  ["favicon", "render"],
];
const hash = (value) => /^[a-f0-9]{64}$/.test(value ?? "");
export const colorHost = () => ({
  hostnameSha256: artifactSha256(hostname()),
  platform: process.platform,
  arch: process.arch,
  osRelease: release(),
});

function colorRow(requests, kind, tier, native) {
  const found = requests.filter((row) => row?.kind === kind && row.origin === "C");
  if (found.length !== 1) return null;
  const row = found[0];
  const requestTier = kind === "favicon" ? null : native ? tier : "chrome";
  if (row.method !== "GET" || row.tier !== requestTier) return null;
  if (!Array.isArray(row.headers)) return null;
  const headers = row.headers.filter((header) => header?.[0] === COLOR_HEADER);
  if (headers.length !== 1 || headers[0].length !== 2) return null;
  const value = headers[0][1];
  if (value !== "light" && value !== "dark") return null;
  return { kind, tier, key: `${kind}@C#GET#0`, value };
}

function colorRows(fixture, native) {
  if (!Array.isArray(fixture?.requests)) return null;
  if (!fixture.requests.every((row) => row && typeof row === "object")) return null;
  // Surf has no favicon fetch yet; a present row still needs exact evidence.
  const kinds =
    native && !fixture.requests.some((row) => row.kind === "favicon" && row.origin === "C")
      ? ROWS.slice(0, 2)
      : ROWS;
  const rows = kinds.map(([kind, tier]) => colorRow(fixture.requests, kind, tier, native));
  if (rows.includes(null)) return null;
  if (!rows.every((row) => row.value === rows[0].value)) return null;
  // Extra/mis-cased color headers must never be hidden by Map normalization.
  const count = fixture.requests
    .flatMap((row) => row.headers ?? [])
    .filter((header) => String(header?.[0]).toLowerCase() === COLOR_HEADER).length;
  return count === kinds.length ? rows : null;
}

function captureValid(fixture, subject, collector) {
  return (
    fixture?.subject === subject &&
    fixture.schemaVersion === 1 &&
    [fixture.missing, fixture.errors, fixture.pageErrors].every(
      (items) => Array.isArray(items) && items.length === 0,
    ) &&
    equal(fixture.collector, collector)
  );
}

function browserValid(baseline, before, after, context) {
  const browser = before?.browser;
  if (!hash(context.chromeBinary) || browser?.executableSha256 !== context.chromeBinary)
    return false;
  if (!equal(browser, after?.browser)) return false;
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(context.chromeVersion)) return false;
  return (
    ["product", "v8", "revision", "executableSha256"].every(
      (key) =>
        typeof browser[key] === "string" &&
        browser[key].length > 0 &&
        browser[key] === baseline?.browser?.[key],
    ) && browser.product === `Chrome/${context.chromeVersion}`
  );
}

function proofFailures(baseline, native, evidence, context) {
  if (!evidence) return ["missing-color-scheme-evidence"];
  const { before, after } = evidence;
  const checks = {
    "collector-source": [before, after, native].every((fixture) =>
      captureValid(fixture, fixture === native ? "turbo-surf" : "chrome", context.collector),
    ),
    "same-host":
      [evidence.hostBefore, evidence.hostAfter].every(
        (host) => hash(host?.hostnameSha256) && equal(host, context.host),
      ) &&
      [before, after].every((fixture) =>
        equal(fixture?.environment, {
          platform: context.host.platform,
          arch: context.host.arch,
          osRelease: context.host.osRelease,
        }),
      ),
    "native-source":
      hash(context.source?.sha256) &&
      Number.isInteger(context.source.fileCount) &&
      context.source.fileCount > 0 &&
      [evidence.sourceBefore, evidence.sourceAfter].every((source) =>
        equal(source, context.source),
      ) &&
      native.build?.nativeSourceSha256 === context.source.sha256,
    "native-binary":
      hash(context.binary) &&
      [evidence.binaryBefore, evidence.binaryAfter, native.binarySha256].every(
        (binary) => binary === context.binary,
      ),
    "native-artifact": evidence.nativeArtifactSha256 === artifactSha256(native),
    "chrome-browser": browserValid(baseline, before, after, context),
    "native-version": native.build?.reportedFullVersion === context.chromeVersion,
    "capture-order": captureOrderValid(evidence),
  };
  return Object.entries(checks)
    .filter(([, valid]) => !valid)
    .map(([name]) => name);
}

function captureOrderValid(evidence) {
  const times = evidence.captureTimes;
  if (!Array.isArray(times) || times.length !== 4) return false;
  if (!times.every((time) => Number.isSafeInteger(time) && time > 0)) return false;
  if (!times.every((time, index) => index === 0 || time >= times[index - 1])) return false;
  const measured = [
    Date.parse(evidence.before?.collectedAt),
    Date.parse(evidence.after?.collectedAt),
  ];
  return measured.every((time, index) => time >= times[index * 2] && time <= times[index * 2 + 1]);
}

/** Local orchestration binds fresh Chrome controls around this native execution. */
export async function captureColorScheme({ chrome, native, pins, now }) {
  const initial = pins();
  const start = now();
  const before = await chrome();
  const beforeFinished = now();
  const captured = await native();
  const nativeFinished = now();
  const after = await chrome();
  const end = now();
  const context = pins();
  return {
    measured: before,
    captured,
    context,
    evidence: {
      before,
      after,
      hostBefore: initial.host,
      hostAfter: context.host,
      sourceBefore: initial.source,
      sourceAfter: context.source,
      binaryBefore: initial.binary,
      binaryAfter: context.binary,
      nativeArtifactSha256: artifactSha256(captured.native),
      captureTimes: [start, beforeFinished, nativeFinished, end],
    },
  };
}

function explained(delta, rows, baselineRows, native) {
  const row = rows.find((item) => item.key === delta.key);
  const saved = baselineRows.find((item) => item.key === delta.key);
  return (
    delta.area === "request" &&
    delta.type === "header-value" &&
    delta.header === COLOR_HEADER &&
    row &&
    saved &&
    delta.expected === saved.value &&
    delta.actual === row.value &&
    delta.kind === row.kind &&
    (native ? delta.tier === row.tier && delta.class === "tell" : delta.action === "human")
  );
}

/** Evidence comes only from the same local check, never from a saved fixture. */
export function gateColorScheme(baseline, native, parity, chromeDrift, evidence, context) {
  const failures = proofFailures(baseline, native, evidence, context);
  const report = {
    status: "fail",
    failures,
    satisfiedNativeTellCount: 0,
    satisfiedChromeDriftCount: 0,
    evidence: { ...evidence, native },
    pins: context,
  };
  if (failures.length) return report;
  const saved = colorRows(baseline, false);
  const before = colorRows(evidence.before, false);
  const after = colorRows(evidence.after, false);
  const actual = colorRows(native, true);
  if (!saved || !before || !after || !actual)
    return { ...report, failures: ["malformed-color-scheme-rows"] };
  if (!equal(before, after)) return { ...report, failures: ["host-color-scheme-changed"] };
  if (!actual.every((row) => row.value === before[0].value))
    return { ...report, failures: ["native-color-scheme-conflict"] };
  return {
    ...report,
    status: "pass",
    satisfiedNativeTellCount: parity.deltas.filter((delta) => explained(delta, actual, saved, true))
      .length,
    satisfiedChromeDriftCount: chromeDrift.filter((delta) => explained(delta, before, saved, false))
      .length,
  };
}

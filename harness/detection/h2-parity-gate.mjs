// The strict fixture diff stays raw. This gate consumes exact capture evidence.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { COLD_PRIORITIES, assessPriorityTrace } from "./h2-priority-lifecycle.mjs";
import { representativeConnection, transportView } from "./identity-diff.mjs";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const sorted = (value) => {
  if (Array.isArray(value)) return value.map(sorted);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, sorted(value[key])]),
    );
  return value;
};
export const artifactSha256 = (value) => sha(JSON.stringify(sorted(value)));
export const binarySha256 = (path) => sha(readFileSync(path));

function collectNativeSources(root, directory, paths) {
  for (const entry of readdirSync(join(root, directory), { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (entry.name !== "target") collectNativeSources(root, `${directory}/${entry.name}`, paths);
      continue;
    }
    const name = `${directory}/${entry.name}`;
    if (/\.(rs|js|mjs|toml)$|(^|\/)Cargo\.lock$/.test(name) && statSync(join(root, name)).isFile())
      paths.push(name);
  }
}

export function nativeSourceManifest(root) {
  const paths = [];
  collectNativeSources(root, "rust", paths);
  paths.push("rust-toolchain.toml");
  paths.sort();
  return {
    fileCount: paths.length,
    sha256: sha(paths.map((path) => `${path}\0${binarySha256(join(root, path))}\n`).join("")),
  };
}

const sourceEqual = (left, right) =>
  left?.fileCount === right?.fileCount && left?.sha256 === right?.sha256;

function frozenBrowserFailures(chrome, control) {
  const failures = [];
  if (
    !/^[a-f0-9]{64}$/.test(chrome.browser?.executableSha256 ?? "") ||
    chrome.browser?.executableSha256 !== control.frozenBrowser?.executableSha256
  )
    failures.push("chrome-frozen-binary");
  for (const key of ["product", "revision", "v8"])
    if (!chrome.browser?.[key] || chrome.browser[key] !== control.browser?.[key])
      failures.push(`chrome-${key}`);
  return failures;
}

function priorityControlFailures(chrome, control) {
  const failures = [];
  for (const [key, weight] of Object.entries(COLD_PRIORITIES)) {
    const [kind, method] = key.split("#");
    const before = chrome.requests?.find((row) => row.kind === kind && row.method === method);
    const after = control.weights?.find((row) => row.kind === kind && row.method === method);
    if (
      before?.streamPriority?.weight !== weight ||
      before?.streamPriority?.exclusive !== true ||
      after?.weight !== weight ||
      after?.exclusive !== true
    )
      failures.push(`chrome-priority-${key}`);
  }
  return failures;
}

function controlFailures(chrome, proof) {
  const control = proof.controlProtocol;
  if (!control) return ["missing-chrome-protocol-control"];
  const failures = frozenBrowserFailures(chrome, control);
  if (control.browser?.executableSha256 !== proof.traces?.chrome?.pins?.producerSha256)
    failures.push("chrome-binary");
  const measured = transportView(representativeConnection(chrome.connections ?? [], "A", "h2"));
  if (!measured?.h2 || !isDeepStrictEqual(measured.h2, control.transport?.h2))
    failures.push("chrome-h2-protocol");
  failures.push(...priorityControlFailures(chrome, control));
  return failures;
}
function controlIdentity(chrome, proof) {
  const measured = transportView(representativeConnection(chrome.connections, "A", "h2"));
  return {
    scope: "H2 priorities only; no TLS, JS or header identity equivalence",
    frozenBinarySha256: chrome.browser.executableSha256,
    controlBinarySha256: proof.controlProtocol.browser.executableSha256,
    distinctExecutables:
      chrome.browser.executableSha256 !== proof.controlProtocol.browser.executableSha256,
    tlsIdentityEquivalent: isDeepStrictEqual(
      { ...measured, h2: undefined },
      { ...proof.controlProtocol.transport, h2: undefined },
    ),
  };
}
function producerFailures(evidence) {
  const failures = [];
  if (evidence.producer?.kind !== "production" || evidence.producer?.verified !== true)
    failures.push("non-production-evidence");
  if (
    !evidence.producer?.backendSourceSha256 ||
    evidence.producer.backendSourceSha256 !== evidence.producer.publishedBackendSourceSha256
  )
    failures.push("patched-backend-evidence");
  return failures;
}

function nativeBindingFailures(native, proof, evidence, binary, source) {
  const failures = [];
  if (evidence.nativeArtifactSha256 !== artifactSha256(native)) failures.push("native-artifact");
  if (binary !== proof.traces?.native?.pins?.producerSha256) failures.push("native-binary");
  if (
    !sourceEqual(source, proof.nativeSource) ||
    native.build.nativeSourceSha256 !== source?.sha256
  )
    failures.push("native-source");
  if (!isDeepStrictEqual(native.build, proof.nativeBuild)) failures.push("native-build");
  return failures;
}

function bindingFailures(native, context) {
  const { evidence, chrome, collector, source, binary } = context;
  if (!evidence?.lifecycle) return ["missing-lifecycle-evidence"];
  const proof = evidence.lifecycle;
  const failures = producerFailures(evidence);
  failures.push(...nativeBindingFailures(native, proof, evidence, binary, source));
  for (const measured of [
    native.collector,
    chrome.collector,
    proof.traces?.native?.pins?.collector,
  ])
    if (!isDeepStrictEqual(measured, collector)) failures.push("collector-source");
  failures.push(...controlFailures(chrome, proof));
  return failures;
}

function checkedTraces(parity, context) {
  const checked = {};
  for (const name of ["chrome", "native"]) {
    const trace = context.evidence.lifecycle.traces[name];
    if (!Array.isArray(trace?.events) || !trace.pins) {
      checked[name] = { sourceBound: false, failures: 1 };
      continue;
    }
    checked[name] = assessPriorityTrace(parity, trace, {
      ...trace.pins,
      collector: context.collector,
    }).diagnostic;
  }
  return checked;
}

function samePriority(left, right) {
  return left?.weight === right?.weight && left?.exclusive === right?.exclusive;
}

function dependencyOnly(delta, dispatches) {
  const method = delta.key?.split("#")[1];
  const key = `${delta.kind}#${method}`;
  const row = dispatches.find((event) => event.type === "dispatch" && event.key === key);
  return (
    delta.tier === "render" &&
    (Object.hasOwn(COLD_PRIORITIES, key) || delta.key === "favicon@A#GET#0") &&
    samePriority(delta.expected, delta.actual) &&
    samePriority(row, delta.actual) &&
    row?.dependency === delta.actual?.dependency
  );
}

/** No proof for this exact binary/source/artifact means the raw H2 tell still fails. */
export function gateH2Parity(parity, native, context) {
  const deltas = parity.deltas.filter((delta) => delta.type === "stream-priority");
  const rawTellCount = parity.summary.tell ?? 0;
  const required =
    deltas.length > 0 ||
    native.requests.some((request) => request.protocol === "h2" && request.tier === "render");
  const report = { required, rawTellCount, remainingTellCount: rawTellCount };
  if (!required) return { ...report, status: "not-needed", failures: [] };
  const failures = bindingFailures(native, context);
  if (failures.length) return { ...report, status: "fail", failures };
  const lifecycle = checkedTraces(parity, context);
  if (Object.values(lifecycle).some((trace) => !trace.sourceBound || trace.failures))
    return { ...report, status: "fail", failures: ["invalid-client-lifecycle"], lifecycle };
  const events = context.evidence.separateExecutions
    ? context.evidence.normalPriorities
    : context.evidence.lifecycle.traces.native.events;
  if (!Array.isArray(events) || !deltas.every((delta) => dependencyOnly(delta, events)))
    return { ...report, status: "fail", failures: ["priority-does-not-match-capture"], lifecycle };
  return {
    ...report,
    status: "pass",
    failures: [],
    remainingTellCount: rawTellCount - deltas.filter((delta) => delta.class === "tell").length,
    control: controlIdentity(context.chrome, context.evidence.lifecycle),
    executions: context.evidence.separateExecutions
      ? "distinct untraced identity and traced behavior control; untraced client lifetime not directly verified"
      : "one captured execution",
    satisfiedDependencies: deltas.map((delta) => ({ key: delta.key, tier: delta.tier })),
    lifecycle,
  };
}

export function parityGateFailed(report) {
  const gate = report.h2BehaviorGate;
  const color = report.colorSchemeGate;
  if (color?.status === "fail") return true;
  const tells = gate?.remainingTellCount ?? report.parity?.summary.tell ?? 0;
  return gate?.status === "fail" || tells > (color?.satisfiedNativeTellCount ?? 0);
}

// One-command Chrome re-version: detect → freeze → battery → diff → fixture +
// TRANSPORT-<major>.json → registry → turbo-surf parity → delta report.
//
//   node harness/detection/reversion-chrome.mjs --chrome "/Applications/Google Chrome.app"
//   node harness/detection/reversion-chrome.mjs --chrome <app> --check   # CI: changes nothing
//
// Safe to re-run: the frozen oracle is reused when its bundle hash still matches,
// the fixture for an already-measured build is re-measured and diffed, and the
// registry entry for a major is replaced in place. Exit codes: 0 done/current,
// 2 usage, 3 a delta needs a human (nothing written to the registry), 10 a newer
// Chrome stable exists (--check), 11 Chrome's identity drifted from its fixture,
// 12 turbo-surf drifted from the fixture (unexplained tells), 1 any other error.
// CHROME-REVERSION.md is the handbook.
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { collect, collectorHashes } from "./chrome-identity-battery.mjs";
import {
  diffParity,
  diffVersions,
  measuredRelease,
  representativeConnection,
  summarize,
  transportView,
  versionOf,
} from "./identity-diff.mjs";
import { diffWss, measureNative, recordChrome } from "./wss-hello.mjs";
import { collectNativeWithH2Trace, readNativeH2Evidence } from "./h2-native-battery.mjs";
import { verifyPublishedH2Backend } from "./h2-published-backend.mjs";
import { captureColorScheme, colorHost, gateColorScheme } from "./color-scheme-gate.mjs";
import {
  binarySha256,
  gateH2Parity,
  nativeSourceManifest,
  parityGateFailed,
} from "./h2-parity-gate.mjs";

const run = promisify(execFile);
const here = fileURLToPath(new URL(".", import.meta.url));
export const ROOT = resolve(here, "../..");
export const REGISTRY = join(ROOT, "rust/crates/turbo-surf-core/src/browser_releases.json");
export const FIXTURES = join(here, "fixtures");
export const KNOWN_GAPS = join(here, "chrome-identity-known-gaps.json");
export const ENGINE_STEP = join(here, "engine/reversion_v8.py");
export const EXIT = { ok: 0, usage: 2, human: 3, newer: 10, chromeDrift: 11, nativeDrift: 12 };
export const fixturePath = (major) => join(FIXTURES, `chrome-identity-${major}.json`);
export const wssFixturePath = (major) => join(FIXTURES, `wss-hello-chrome${major}.json`);
const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

/** Registry JSON (the source build.rs compiles into browser::RELEASES). */
export const readRegistry = (path = REGISTRY) => readJson(path);

/** The default release and its fixture: what version-agnostic tests assert against. */
export function currentIdentity(registry = readRegistry()) {
  const release = registry.releases.find((entry) => entry.major === registry.defaultMajor);
  const path = fixturePath(registry.defaultMajor);
  return { release, fixturePath: path, fixture: existsSync(path) ? readJson(path) : null };
}

const versionParts = (version) => version.split(".").map(Number);
/** -1 / 0 / 1 for dotted Chrome versions. */
export function compareVersions(left, right) {
  const a = versionParts(left);
  const b = versionParts(right);
  for (let i = 0; i < 4; i++)
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) < (b[i] ?? 0) ? -1 : 1;
  return 0;
}

/** `current`, `new-build` or `new-major` for an installed Chrome vs the registry. */
export function releaseStatus(installed, registry) {
  const current = registry.releases.find((entry) => entry.major === registry.defaultMajor);
  const order = compareVersions(installed, current.fullVersion);
  if (order <= 0) return order === 0 ? "current" : "older";
  return Number(installed.split(".")[0]) > current.major ? "new-major" : "new-build";
}

/**
 * Insert or replace a release (newest first) and move the default to the newest
 * measured major. Returns a new registry object; the input is not mutated.
 */
export function applyRelease(registry, release, evidence) {
  const entry = { ...release, evidence };
  const releases = registry.releases.filter((existing) => existing.major !== release.major);
  releases.push(entry);
  releases.sort((a, b) => b.major - a.major);
  return {
    ...registry,
    defaultMajor: Math.max(registry.defaultMajor, release.major),
    releases,
  };
}

/** Stop conditions: release deltas the registry/transport cannot absorb as data. */
export function blockers(versionDiff, { transportBase } = {}) {
  const found = versionDiff.errors.map((message) => ({ reason: message }));
  for (const delta of versionDiff.deltas) {
    if (delta.action !== "human") continue;
    const where = delta.kind ?? delta.origin ?? "";
    const what = delta.header ?? delta.path ?? delta.type;
    let reason;
    if (delta.area === "transport")
      reason = `TLS/H2 changed at ${what} (${where}): the wreq-util Chrome${transportBase} recipe no longer matches; cut a transport recipe (rust/release-deps/transport) before re-versioning`;
    else if (delta.type === "header-missing" || delta.type === "header-extra")
      reason = `${delta.type === "header-extra" ? "new" : "removed"} header ${what} on ${where}: no registry field carries it; teach request_context/ClientHints, then re-run`;
    else if (delta.type === "request-missing" || delta.type === "request-new")
      reason = `battery request ${where} ${delta.type}: the collector or browser behaviour changed`;
    else if (delta.area === "js")
      reason = `JS identity ${what} changed (${JSON.stringify(delta.expected)} → ${JSON.stringify(delta.actual)}): navigator/userAgentData values are code in runtime.rs, not registry data`;
    else
      reason = `${delta.type} ${what} on ${where} changed (${JSON.stringify(delta.expected)} → ${JSON.stringify(delta.actual)})`;
    found.push({ reason, delta });
  }
  return found;
}

/**
 * Same-build re-measurement deltas that matter (environment noise is dropped).
 * A changed collector explains every delta, so it is reported as one entry.
 */
export function drift(saved, measured) {
  const changed = Object.keys({ ...saved.collector, ...measured.collector }).filter(
    (name) => saved.collector?.[name] !== measured.collector?.[name],
  );
  if (changed.length)
    return [
      {
        area: "collector",
        type: "collector-changed",
        path: changed.join(", "),
        action: "registry",
      },
    ];
  return diffVersions(saved, measured).deltas.filter((delta) => delta.action !== "info");
}

/** Resolve a Chrome .app bundle or executable to `{ app, executable, version }`. */
export async function detectChrome(path) {
  const target = resolve(path);
  if (target.endsWith(".app")) {
    const plist = join(target, "Contents/Info.plist");
    const field = async (key) =>
      (await run("/usr/bin/plutil", ["-extract", key, "raw", plist])).stdout.trim();
    const executable = join(target, "Contents/MacOS", await field("CFBundleExecutable"));
    return { app: target, executable, version: await field("CFBundleShortVersionString") };
  }
  const { stdout } = await run(target, ["--version"]);
  const version = /(\d+\.\d+\.\d+\.\d+)/.exec(stdout)?.[1];
  if (!version) throw new Error(`Cannot read a Chrome version from ${stdout.trim()}`);
  const app = /^(.*\.app)\/Contents\/MacOS\//.exec(target)?.[1] ?? null;
  return { app, executable: target, version };
}

/** Freeze (or reuse) the oracle bundle under .native-builds/oracles. */
export async function freezeOracle(chrome) {
  if (!chrome.app || process.platform !== "darwin") return { ...chrome, frozen: false };
  const { freezeChromeBundle, snapshotBundle } = await import("./freeze-chrome.mjs");
  const [major, , build, patch] = chrome.version.split(".");
  const destination = join(
    ROOT,
    `.native-builds/oracles/chrome${major}-${build}.${patch}`,
    basename(chrome.app),
  );
  const receiptPath = `${destination}.provenance.json`;
  const source = await snapshotBundle(chrome.app);
  if (existsSync(receiptPath)) {
    const receipt = readJson(receiptPath);
    if (!receipt.complete || receipt.snapshot?.sha256 !== source.sha256)
      throw new Error(
        `${relative(ROOT, destination)} exists but does not match ${chrome.app} (bundle ${source.sha256.slice(0, 12)}); move it aside to re-freeze`,
      );
    return {
      ...chrome,
      executable: receipt.executable,
      bundleSha256: source.sha256,
      frozen: "reused",
    };
  }
  const receipt = await freezeChromeBundle(chrome.app, destination);
  return {
    ...chrome,
    executable: receipt.executable,
    bundleSha256: receipt.snapshot.sha256,
    frozen: true,
  };
}

/** Build a workspace example and return its debug path. */
export async function buildExample(pkg, example, { cargoConfig, buildOps = {} } = {}) {
  const operations = {
    run,
    spawn,
    verify: verifyPublishedH2Backend,
    source: nativeSourceManifest,
    write: writeJson,
    ...buildOps,
  };
  const manifest = join(ROOT, "rust/Cargo.toml");
  const config = cargoConfig ? ["--config", cargoConfig] : [];
  const source = operations.source(ROOT);
  let backend;
  if (example === "identity_battery") {
    backend = await operations.verify({ root: ROOT, cargoConfig });
    const packages = [
      "turbo-surf-http2",
      ...["core", "page", "view", "render", "transform", "mcp"].map((name) => `turbo-surf-${name}`),
    ];
    await operations.run(
      "cargo",
      [
        "clean",
        "--manifest-path",
        manifest,
        ...config,
        ...packages.flatMap((name) => ["-p", name]),
      ],
      { cwd: ROOT },
    );
  }
  await new Promise((done, fail) => {
    const child = operations.spawn(
      "cargo",
      [
        "build",
        "--locked",
        "--manifest-path",
        manifest,
        ...config,
        "-p",
        pkg,
        "--example",
        example,
      ],
      {
        cwd: ROOT,
        stdio: ["ignore", "inherit", "inherit"],
        env: { ...process.env, TURBO_SURF_NATIVE_SOURCE_SHA256: source.sha256 },
      },
    );
    child.on("error", fail);
    child.on("close", (code) =>
      code === 0 ? done() : fail(new Error(`cargo build exited ${code}`)),
    );
  });
  const binary = join(
    backend?.targetDirectory ??
      (process.env.CARGO_TARGET_DIR
        ? resolve(ROOT, process.env.CARGO_TARGET_DIR)
        : join(ROOT, "rust/target")),
    `debug/examples/${example}`,
  );
  if (example === "identity_battery") {
    const producer = await operations.verify({
      root: ROOT,
      cargoConfig,
      binaryPath: binary,
    });
    if (operations.source(ROOT).sha256 !== source.sha256)
      throw new Error("native source changed during build");
    operations.write(`${binary}.h2-build.json`, {
      source,
      binarySha256: producer.binarySha256,
      backendArchiveSha256: producer.archiveSha256,
      cleanBuild: true,
    });
  }
  return binary;
}

/** Build (or locate) the native identity_battery example. */
export async function nativeBinary(explicit, options = {}) {
  if (explicit) return resolve(explicit);
  return buildExample("turbo-surf-mcp", "identity_battery", options);
}

/** Build (or locate) the core wss_hello example (the battery's wss: TLS row). */
export async function wssBinary(explicit) {
  if (explicit) return resolve(explicit);
  return buildExample("turbo-surf-core", "wss_hello");
}

/**
 * Append the wss: TLS row (wss-hello.mjs, turbo-surf#179) to a parity result when the
 * release has a wss control. Its deltas use area "wss" and the same classes.
 */
export async function withWssRow(parity, cli, major) {
  const control = wssFixturePath(major);
  if (cli.has("--skip-wss") || !existsSync(control)) return parity;
  const native = await measureNative(await wssBinary(cli.flag("--native-wss")));
  const row = diffWss(readJson(control), native, { knownGaps: readJson(KNOWN_GAPS) });
  const deltas = [...parity.deltas, ...row.deltas];
  return { deltas, summary: summarize(deltas) };
}

/** Optional V8 engine step owned by harness/detection/engine (--skip-engine skips). */
export async function engineStep(
  chromeVersion,
  { skip, mode = "--resolve", script = ENGINE_STEP } = {},
) {
  if (skip) return { status: "skipped" };
  if (!existsSync(script)) return { status: "absent", script: relative(ROOT, script) };
  try {
    const { stdout } = await run("python3", [script, "--chrome-version", chromeVersion, mode], {
      maxBuffer: 16 * 1024 * 1024,
      timeout: 600000,
    });
    let report;
    try {
      report = JSON.parse(stdout);
    } catch {
      report = { stdout: stdout.slice(-4000) };
    }
    return { status: "ran", mode, report };
  } catch (error) {
    return { status: "failed", mode, error: String(error.stderr || error.message).slice(-4000) };
  }
}

const sha256 = (data) => createHash("sha256").update(data).digest("hex");

/** The no-JS tier is what the native side's wire records compare against Chrome. */
const sideRequest = (side, request) => side === "chrome" || request.tier === "nojs";

/** One side's raw ClientHello record, normalized view and fingerprints (null without an h2 hello). */
export function transportSide(side, fixture, major) {
  const ids = new Set(
    fixture.requests
      .filter((request) => sideRequest(side, request))
      .map((request) => request.connection),
  );
  const connection = representativeConnection(fixture.connections, "A", "h2", ids);
  if (!connection) return null;
  const bytes = Buffer.from(connection.hello.rawBase64, "base64");
  const name = `fixtures/transport-${side === "chrome" ? "chrome" : "native"}${major}-client-hello.bin`;
  const nav = fixture.requests.find(
    (request) => request.kind === "nav" && sideRequest(side, request),
  );
  return {
    raw: { fixture: name, sha256: sha256(bytes), bytes: bytes.length, data: bytes },
    view: transportView(connection),
    record: {
      akamai: connection.h2?.akamai,
      ja4: connection.hello.ja4,
      navHeaders: nav?.headers,
    },
  };
}

const transportDifferences = (parity) =>
  parity
    ? parity.deltas
        .filter((delta) => delta.area === "transport")
        .map(({ path, expected, actual, class: kind }) => ({
          path,
          expected,
          actual,
          class: kind,
        }))
    : null;

/** One normalized view (`hello` / `h2`) per side. */
const sideViews = (views, key) => ({ chrome: views.chrome?.[key], native: views.native?.[key] });

/** TRANSPORT-<major>.json: Chrome vs turbo-surf TLS/H2 + navigation wire, raw hellos kept. */
export function transportReport(chrome, native, parity, previous) {
  const { major } = versionOf(chrome);
  const raw = {};
  const sides = { chrome };
  if (native) sides.native = native;
  const views = {};
  const records = {};
  for (const [side, fixture] of Object.entries(sides)) {
    const found = transportSide(side, fixture, major);
    if (!found) continue;
    raw[side] = found.raw;
    views[side] = found.view;
    records[side] = found.record;
  }
  return {
    report: {
      schemaVersion: 3,
      collectedAt: chrome.collectedAt,
      chromeVersion: chrome.browser.product,
      v8: chrome.browser.v8,
      targetChromeMajor: major,
      upstreamBaseTemplateMajor:
        native?.build?.transportBaseChromeMajor ?? previous?.upstreamBaseTemplateMajor,
      note: "Authored loopback TLS ClientHello, HTTP/2 frame and navigation-header controls from the identity battery (chrome-identity-battery.mjs). Raw records keep exact order, GREASE, randoms and key shares; normalized views drop intentional randomness. No remote traffic or cookie reuse; matching bounded controls is not full wire parity.",
      dependency: previous?.dependency,
      sources: collectorHashes(),
      nativeBuild: native?.build ?? null,
      rawRecords: Object.fromEntries(
        Object.entries(raw).map(([side, { data: _data, ...rest }]) => [side, rest]),
      ),
      tls: sideViews(views, "hello"),
      fingerprints: records,
      http2: sideViews(views, "h2"),
      differences: transportDifferences(parity),
      identityParity: parity ? parity.summary : null,
    },
    raw,
  };
}

async function formatJson(paths) {
  const biome = join(ROOT, "node_modules/.bin/biome");
  if (existsSync(biome)) await run(biome, ["format", "--write", ...paths]).catch(() => {});
}

function writeJson(path, value) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);
}

const line = (text = "") => console.log(text);
const deltaWhere = (delta) => delta.kind ?? delta.origin ?? "";
const deltaWhat = (delta) => delta.header ?? delta.path ?? "";

function printVersionDiff({ from, to, deltas }) {
  line(`\n${from.full} → ${to.full}: ${deltas.length} release deltas`);
  for (const delta of deltas)
    line(
      `  [${delta.action}] ${delta.area} ${delta.type} ${deltaWhere(delta)} ${deltaWhat(delta)}`.trimEnd(),
    );
}

function printParity(parity) {
  line(`\nturbo-surf parity: ${JSON.stringify(parity.summary)}`);
  for (const delta of parity.deltas.filter((entry) => entry.class === "tell"))
    line(
      `  [tell] ${delta.area} ${delta.type} ${delta.tier ?? ""} ${deltaWhere(delta)} ${deltaWhat(delta)}`.trimEnd(),
    );
}

function printBlockers(blockers) {
  line("\nSTOPPED — these deltas need a human (see CHROME-REVERSION.md, 'Handling deltas'):");
  for (const blocker of blockers) line(`  - ${blocker.reason}`);
}

/** The console summary of a re-version run. */
export function printReport(report) {
  line(
    `Chrome ${report.chrome.version} (${report.status}); registry default ${report.registryDefault}`,
  );
  if (report.oracle) line(`oracle: ${report.oracle.frozen} ${report.oracle.executable}`);
  if (report.versionDiff) printVersionDiff(report.versionDiff);
  if (report.chromeDrift?.length)
    line(`\nChrome drift vs its fixture: ${report.chromeDrift.length} deltas`);
  if (report.parity) printParity(report.parity);
  printProofGates(report);
  if (report.engine)
    line(`\nengine step: ${report.engine.status}; ${JSON.stringify(report.engineIdentity)}`);
  if (report.blockers?.length) printBlockers(report.blockers);
  for (const path of report.written ?? []) line(`wrote ${relative(ROOT, path)}`);
  if (report.reportPath) line(`report ${relative(ROOT, report.reportPath)}`);
}

function printProofGates(report) {
  if (report.h2BehaviorGate)
    line(
      `H2 behavior gate: ${report.h2BehaviorGate.status}; remaining tells ${report.h2BehaviorGate.remainingTellCount}; ${report.h2BehaviorGate.failures.join(", ")}`,
    );
  if (report.h2Capture?.proofError || report.h2ProofError)
    line(`H2 proof unavailable: ${report.h2ProofError ?? report.h2Capture.proofError}`);
  if (report.colorSchemeGate)
    line(
      `Color scheme gate: ${report.colorSchemeGate.status}; ${report.colorSchemeGate.failures.join(", ")}`,
    );
}

const NEWER = ["new-major", "new-build"];

/** `--check` exit code from a finished check report (newer Chrome first, then drift). */
export function checkExit(report) {
  if (NEWER.includes(report.status)) return EXIT.newer;
  if ((report.chromeDrift?.length ?? 0) > (report.colorSchemeGate?.satisfiedChromeDriftCount ?? 0))
    return EXIT.chromeDrift;
  if (parityGateFailed(report)) return EXIT.nativeDrift;
  return EXIT.ok;
}

/** Wire exact capture proof into the ordinary battery gate, without changing its diff. */
export async function applyNativeH2Gate(
  report,
  chrome,
  native,
  binary,
  evidence = null,
  options = {},
) {
  try {
    if (evidence)
      evidence = await (options.readEvidence ?? readNativeH2Evidence)(native, binary, evidence, {
        root: ROOT,
        cargoConfig: options.cargoConfig,
      });
  } catch (error) {
    evidence = null;
    report.h2ProofError = String(error.message);
  }
  report.h2BehaviorGate = gateH2Parity(report.parity, native, {
    chrome,
    evidence,
    binary: binarySha256(binary),
    source: nativeSourceManifest(ROOT),
    collector: collectorHashes(),
  });
}

function lifecycleEvidence(cli) {
  const path = cli.flag("--h2-lifecycle-evidence");
  if (!path || !existsSync(path)) return null;
  try {
    return readJson(path);
  } catch {
    return null;
  }
}

export function colorCheckPins(binary, chrome) {
  return {
    host: colorHost(),
    source: nativeSourceManifest(ROOT),
    binary: binarySha256(binary),
    chromeBinary: binarySha256(chrome.executable),
    chromeVersion: chrome.version,
    collector: collectorHashes(),
  };
}

const CHECK_OPERATIONS = {
  collect,
  nativeBinary,
  collectNativeWithH2Trace,
  withWssRow,
  applyNativeH2Gate,
  pins: colorCheckPins,
  now: Date.now,
};

// CI / scheduled mode: never writes fixtures, the registry or oracles.
export async function checkMode(cli, report, { major, baseline }, operations = CHECK_OPERATIONS) {
  if (cli.has("--offline")) return NEWER.includes(report.status) ? EXIT.newer : EXIT.ok;
  const binary =
    !cli.has("--skip-native") && baseline
      ? await operations.nativeBinary(cli.flag("--native"), {
          cargoConfig: cli.flag("--h2-cargo-config"),
        })
      : null;
  const control = binary
    ? await captureColorScheme({
        chrome: () => operations.collect({ chrome: report.chrome.executable }),
        native: () =>
          operations.collectNativeWithH2Trace(binary, {
            root: ROOT,
            cargoConfig: cli.flag("--h2-cargo-config"),
          }),
        pins: () => operations.pins(binary, report.chrome),
        now: operations.now,
      })
    : null;
  const measured =
    control?.measured ?? (await operations.collect({ chrome: report.chrome.executable }));
  const own = existsSync(fixturePath(major)) ? readJson(fixturePath(major)) : null;
  if (own && versionOf(own).full === report.chrome.version)
    report.chromeDrift = drift(own, measured);
  if (control) {
    const captured = control.captured;
    const native = captured.native;
    report.h2Capture = { directory: captured.directory, proofError: captured.proofError };
    report.parity = await operations.withWssRow(
      diffParity(baseline, native, { knownGaps: readJson(KNOWN_GAPS) }),
      cli,
      report.registryDefault,
    );
    report.colorSchemeGate = gateColorScheme(
      baseline,
      native,
      report.parity,
      report.chromeDrift ?? [],
      control.evidence,
      control.context,
    );
    await operations.applyNativeH2Gate(
      report,
      baseline,
      native,
      binary,
      lifecycleEvidence(cli) ?? captured.evidence,
      { cargoConfig: cli.flag("--h2-cargo-config") },
    );
  }
  return checkExit(report);
}

/** Measure the frozen oracle and write chrome-identity-<major>.json. */
async function recordFixture(report, major) {
  report.oracle = await freezeOracle(report.chrome);
  const fixture = await collect({ chrome: report.oracle.executable });
  if (fixture.missing.length || fixture.errors.length)
    throw new Error(
      `battery incomplete: missing ${fixture.missing.join(", ")}; errors ${fixture.errors.join("; ")}`,
    );
  fixture.browser.bundleSha256 = report.oracle.bundleSha256 ?? null;
  if (versionOf(fixture).full !== report.chrome.version)
    throw new Error(
      `frozen executable reports ${versionOf(fixture).full}, not ${report.chrome.version}`,
    );
  const target = fixturePath(major);
  if (existsSync(target) && versionOf(readJson(target)).full === report.chrome.version)
    report.chromeDrift = drift(readJson(target), fixture);
  writeJson(target, fixture);
  report.written.push(target);
  // The wss: TLS row's control comes from the same frozen executable.
  const wss = wssFixturePath(major);
  writeJson(wss, await recordChrome(report.oracle.executable));
  report.written.push(wss);
  return { fixture, target };
}

function releaseBlockers(report, { baseline, fixture, major, previousRelease }) {
  if (baseline && versionOf(baseline).major !== major) {
    report.versionDiff = diffVersions(baseline, fixture);
    report.blockers = blockers(report.versionDiff, {
      transportBase: previousRelease.transportBaseMajor,
    });
  } else report.blockers = [];
}

async function nativeParity(cli, report, fixture) {
  const binary = await nativeBinary(cli.flag("--native"), {
    cargoConfig: cli.flag("--h2-cargo-config"),
  });
  const captured = await collectNativeWithH2Trace(binary, {
    root: ROOT,
    cargoConfig: cli.flag("--h2-cargo-config"),
  });
  const native = captured.native;
  report.h2Capture = { directory: captured.directory, proofError: captured.proofError };
  report.parity = await withWssRow(
    diffParity(fixture, native, { knownGaps: readJson(KNOWN_GAPS) }),
    cli,
    versionOf(fixture).major,
  );
  await applyNativeH2Gate(
    report,
    fixture,
    native,
    binary,
    lifecycleEvidence(cli) ?? captured.evidence,
    { cargoConfig: cli.flag("--h2-cargo-config") },
  );
  report.engineIdentity = {
    chromeV8: fixture.browser.v8,
    nativeV8: native.build.v8Version,
    matches: String(native.build.v8Version).startsWith(
      fixture.browser.v8.split(".").slice(0, 2).join("."),
    ),
  };
  return native;
}

function writeTransport(report, { registry, major, fixture, native }) {
  const previousTransport = [registry.defaultMajor, major]
    .map((value) => join(here, `TRANSPORT-${value}.json`))
    .find((path) => existsSync(path));
  const transport = transportReport(
    fixture,
    native,
    report.parity,
    previousTransport && readJson(previousTransport),
  );
  // The committed run records UNEXPLAINED tells: the H2 behavior gate rigorously
  // explains dependency-only stream-priority deltas (native wire == native model,
  // weight/exclusive match Chrome), so a passing gate leaves remainingTellCount.
  // Persist that, not the raw count, to stay consistent with the reversion exit code.
  if (transport.report.identityParity) {
    const gate = report.h2BehaviorGate;
    const unexplained =
      gate && gate.status === "pass"
        ? gate.remainingTellCount
        : transport.report.identityParity.tell;
    transport.report.identityParity = { ...transport.report.identityParity };
    if (unexplained) transport.report.identityParity.tell = unexplained;
    else delete transport.report.identityParity.tell;
  }
  for (const { fixture: name, data } of Object.values(transport.raw)) {
    writeFileSync(join(here, name), data);
    report.written.push(join(here, name));
  }
  const transportPath = join(here, `TRANSPORT-${major}.json`);
  writeJson(transportPath, transport.report);
  report.written.push(transportPath);
}

async function reversion(cli, report, { registry, major, baseline }) {
  const { fixture, target } = await recordFixture(report, major);
  const previousRelease = registry.releases.find((entry) => entry.major === registry.defaultMajor);
  releaseBlockers(report, { baseline, fixture, major, previousRelease });
  report.engine = await engineStep(report.chrome.version, {
    skip: cli.has("--skip-engine"),
    mode: cli.flag("--engine-mode") ?? "--resolve",
  });
  if (report.blockers.length) return EXIT.human;
  if (cli.has("--fixture-only")) return EXIT.ok;

  let release;
  try {
    release = measuredRelease(fixture, previousRelease);
  } catch (error) {
    report.blockers.push({ reason: error.message });
    return EXIT.human;
  }
  const updated = applyRelease(registry, release, {
    fixture: relative(ROOT, target),
    browser: fixture.browser.product,
    v8: fixture.browser.v8,
    collectedAt: fixture.collectedAt,
    bundleSha256: fixture.browser.bundleSha256,
  });
  writeJson(REGISTRY, updated);
  report.written.push(REGISTRY);

  const native = cli.has("--skip-native") ? null : await nativeParity(cli, report, fixture);
  writeTransport(report, { registry, major, fixture, native });
  await formatJson(report.written.filter((path) => path.endsWith(".json")));
  return parityGateFailed(report) ? EXIT.nativeDrift : EXIT.ok;
}

/** `has(name)` / `flag(name)` (the value after `name`) over a CLI argument list. */
export function cliArgs(argv) {
  const args = [...argv];
  const has = (name) => args.includes(name);
  const flag = (name) => (has(name) ? args[args.indexOf(name) + 1] : undefined);
  return { has, flag };
}

export async function main(argv) {
  const cli = cliArgs(argv);
  if (!cli.flag("--chrome")) {
    console.error(
      "Usage: node reversion-chrome.mjs --chrome <Chrome.app|executable> [--check] [--offline] [--native <identity_battery>] [--h2-lifecycle-evidence <proof.json>] [--h2-cargo-config <cargo-config>] [--native-wss <wss_hello>] [--skip-native] [--skip-wss] [--skip-engine] [--engine-mode --resolve|--check] [--fixture-only]",
    );
    return EXIT.usage;
  }
  const registry = readRegistry();
  const report = { registryDefault: registry.defaultMajor, written: [] };
  report.chrome = await detectChrome(cli.flag("--chrome"));
  report.status = releaseStatus(report.chrome.version, registry);
  const major = Number(report.chrome.version.split(".")[0]);
  const baseline = currentIdentity(registry).fixture;
  const stamp = new Date().toISOString().replace(/[-:]/g, "").replace(/\..*/, "Z");
  report.reportPath = join(here, "artifacts", `reversion-${major}-${stamp}.json`);
  const code = cli.has("--check")
    ? await checkMode(cli, report, { major, baseline })
    : await reversion(cli, report, { registry, major, baseline });
  report.exitCode = code;
  writeJson(report.reportPath, report);
  printReport(report);
  return code;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      console.error(error.stack || String(error));
      process.exit(1);
    },
  );
}

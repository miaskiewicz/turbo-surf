// Stale-oracle scan for the Chrome-parity fixtures under harness/detection/.
//
// The oracles here are recorded captures of a real Chrome build that the engine is
// compared against. The engine's Chrome *behaviour* target advances when turbo-dom
// bumps its bundled V8/Chrome, so an oracle pinned to an older Chrome silently goes
// stale and only surfaces as a mystery assertion failure. This utility reads the
// current target from the repo, classifies every oracle (CURRENT / STALE /
// INTENTIONALLY-FROZEN), and backs a gate test so a Chrome bump produces a clear
// "re-record these" list instead.
//
// Pure + offline: it reads committed JSON/.capture files, launches nothing. The CLI
// (`node harness/detection/oracle-scan.mjs`) prints the report and exits non-zero
// when an un-allowlisted oracle is stale. See harness/detection/CHROME-REVERSION.md.

import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const DETECTION_DIR = fileURLToPath(new URL(".", import.meta.url));

// Matches a recorded Chrome version in any form oracles use it: "Chrome/158.0.8127.107",
// "HeadlessChrome/156.0.8078.47", or a bare "155.0.8059.40" (chromeVersion / bare browser).
export const CHROME_VERSION_RE = /(?:(?:Headless)?Chrome\/)?(\d+(?:\.\d+)+)/;

// The authoritative current-target source: the branded OS-control captures. Each is
// the measured ground truth for what a live branded Chrome exposes (see
// chrome158-inventory.test.mjs), and a new one lands when turbo-dom bumps Chrome, so
// the max major across them tracks the engine's behaviour target without a hardcoded
// number. (The emulated *identity* axis — turbo-surf-core browser_releases.json
// defaultMajor — moves separately and deliberately lags; it is not the target here.)
export const BRANDED_CAPTURE_RE =
  /^chrome-identity-\d+-branded-os-control-\d{4}-\d\d-\d\d\.capture$/;

export const STATUS = {
  CURRENT: "CURRENT",
  STALE: "STALE",
  FROZEN: "INTENTIONALLY-FROZEN",
  AHEAD: "AHEAD",
  MISSING: "MISSING-VERSION",
};

// Each reader pulls one of the formats real oracles use to encode their Chrome build.
const VERSION_READERS = [
  (o) => o.browser, // top-level string: "Chrome/155.0.8059.80"
  (o) => (o.browser && typeof o.browser === "object" ? o.browser.product : undefined),
  (o) => o.browserVersion,
  (o) => o.chromeVersion,
  (o) => (o.version && typeof o.version === "object" ? o.version.product : undefined),
];

// Parse a recorded version string into { version, major } (null when it isn't one).
export function parseChromeVersion(text) {
  if (typeof text !== "string") return null;
  const match = text.match(CHROME_VERSION_RE);
  if (!match) return null;
  return { version: match[1], major: Number.parseInt(match[1], 10) };
}

// True when a parsed JSON value carries one of the Chrome-identity fields, i.e. it is
// shaped like an oracle even if the version string turns out to be unparseable.
export function hasIdentityField(oracle) {
  if (!oracle || typeof oracle !== "object" || Array.isArray(oracle)) return false;
  return Boolean(
    "browser" in oracle ||
      "browserVersion" in oracle ||
      "chromeVersion" in oracle ||
      (oracle.version && typeof oracle.version === "object" && "product" in oracle.version),
  );
}

// The recorded Chrome build of an oracle, trying each known encoding in turn.
export function extractRecordedChrome(oracle) {
  if (!hasIdentityField(oracle)) return null;
  for (const read of VERSION_READERS) {
    const parsed = parseChromeVersion(read(oracle));
    if (parsed) return parsed;
  }
  return null;
}

// Minimal glob: `*` matches within a path segment, `**` matches across segments.
export function globToRegExp(pattern) {
  let body = "";
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === "*" && pattern[i + 1] === "*" && pattern[i + 2] === "/") {
      body += "(?:.*/)?"; // leading `**/` also matches a top-level (no directory) path
      i += 2;
    } else if (ch === "*" && pattern[i + 1] === "*") {
      body += ".*";
      i++;
    } else if (ch === "*") {
      body += "[^/]*";
    } else if ("\\^$.|?+()[]{}".includes(ch)) {
      body += `\\${ch}`;
    } else {
      body += ch;
    }
  }
  return new RegExp(`^${body}$`);
}

// First allowlist entry whose glob matches the path, or null.
export function matchAllowlist(relPath, allowlist) {
  for (const entry of allowlist) {
    if (globToRegExp(entry.pattern).test(relPath)) return entry;
  }
  return null;
}

// Whether a path is an ignored (non-oracle) artifact, e.g. a transient run dump.
export function isIgnored(relPath, ignore) {
  for (const pattern of ignore) {
    if (globToRegExp(pattern).test(relPath)) return true;
  }
  return false;
}

// Read the engine's current Chrome target (major + version) from the branded captures.
export function discoverEngineChromeTarget(dir = DETECTION_DIR, io = {}) {
  const readdir = io.readdir ?? readdirSync;
  const readFile = io.readFile ?? ((path) => readFileSync(path, "utf8"));
  const fixtures = join(dir, "fixtures");
  const captures = readdir(fixtures).filter((name) => BRANDED_CAPTURE_RE.test(name));
  if (captures.length === 0) {
    throw new Error(`no branded Chrome OS-control capture under ${fixtures}`);
  }
  let best = null;
  for (const name of captures) {
    const recorded = extractRecordedChrome(JSON.parse(readFile(join(fixtures, name))));
    if (!recorded) continue;
    if (!best || recorded.major > best.major) {
      best = { major: recorded.major, version: recorded.version, source: name };
    }
  }
  if (!best) throw new Error(`no parseable browser.product in branded captures under ${fixtures}`);
  return best;
}

// Classify one oracle against the target + allowlist.
export function classifyOracle({ relPath, recorded, targetMajor, allowlist }) {
  const frozen = matchAllowlist(relPath, allowlist);
  const base = { relPath, recorded, targetMajor, reason: frozen ? frozen.reason : null };
  if (recorded === null) return { ...base, status: STATUS.MISSING };
  if (frozen) return { ...base, status: STATUS.FROZEN };
  if (recorded.major === targetMajor) return { ...base, status: STATUS.CURRENT };
  if (recorded.major < targetMajor) return { ...base, status: STATUS.STALE };
  return { ...base, status: STATUS.AHEAD };
}

// Recursively list committed oracle files (*.json / *.capture) under a directory.
export function listOracleFiles(dir, io = {}) {
  const readdir = io.readdir ?? readdirSync;
  const out = [];
  const walk = (current) => {
    for (const entry of readdir(current, { withFileTypes: true })) {
      const path = join(current, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (/\.(json|capture)$/.test(entry.name)) out.push(path);
    }
  };
  walk(dir);
  return out;
}

// Scan a directory: discover the target, classify every oracle, summarise.
export function scanOracles(options = {}) {
  const dir = options.dir ?? DETECTION_DIR;
  const io = options.io ?? {};
  const config = options.config ?? loadConfig(dir, io);
  const target = options.target ?? discoverEngineChromeTarget(dir, io);
  const readFile = io.readFile ?? ((path) => readFileSync(path, "utf8"));
  const oracles = [];
  for (const path of listOracleFiles(dir, io)) {
    const relPath = relativePath(dir, path);
    if (isIgnored(relPath, config.ignore)) continue;
    const parsed = parseJsonOrNull(readFile(path));
    if (!hasIdentityField(parsed)) continue;
    const recorded = extractRecordedChrome(parsed);
    oracles.push(
      classifyOracle({ relPath, recorded, targetMajor: target.major, allowlist: config.allowlist }),
    );
  }
  const sorted = oracles.toSorted((a, b) => a.relPath.localeCompare(b.relPath));
  const by = (status) => sorted.filter((o) => o.status === status);
  return {
    target,
    oracles: sorted,
    current: by(STATUS.CURRENT),
    stale: by(STATUS.STALE),
    frozen: by(STATUS.FROZEN),
    ahead: by(STATUS.AHEAD),
    missing: by(STATUS.MISSING),
  };
}

export function loadConfig(dir = DETECTION_DIR, io = {}) {
  const readFile = io.readFile ?? ((path) => readFileSync(path, "utf8"));
  const raw = JSON.parse(readFile(join(dir, "oracle-scan.allowlist.json")));
  return { ignore: raw.ignore ?? [], allowlist: raw.allowlist ?? [] };
}

export function formatReport(result) {
  const lines = [];
  const { target } = result;
  lines.push(
    `Engine Chrome target: ${target.version} (major ${target.major}) via ${target.source}`,
  );
  lines.push(
    `Oracles: ${result.oracles.length} | current ${result.current.length} | stale ${result.stale.length} | frozen ${result.frozen.length} | ahead ${result.ahead.length} | missing ${result.missing.length}`,
  );
  for (const o of result.stale) {
    lines.push(`  STALE   ${o.relPath} — recorded ${o.recorded.version}, target ${target.major}`);
  }
  for (const o of result.ahead) {
    lines.push(`  AHEAD   ${o.relPath} — recorded ${o.recorded.version}, target ${target.major}`);
  }
  for (const o of result.missing) {
    lines.push(`  MISSING ${o.relPath} — no parseable Chrome version`);
  }
  if (result.stale.length === 0) {
    lines.push(
      "No un-allowlisted stale oracles. Re-record any listed above, or allowlist as frozen.",
    );
  }
  return lines.join("\n");
}

export function parseJsonOrNull(text) {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

export function relativePath(dir, path) {
  const prefix = dir.endsWith("/") ? dir : `${dir}/`;
  return path.startsWith(prefix) ? path.slice(prefix.length) : path;
}

export function main(io = {}) {
  const log = io.log ?? console.log;
  const result = scanOracles(io.scanOptions);
  log(formatReport(result));
  return result.stale.length === 0 ? 0 : 1;
}

/* node:coverage disable */
// CLI bootstrap: runs only when invoked directly (`node oracle-scan.mjs`).
if (import.meta.url === `file://${process.argv[1]}`) {
  process.exit(main());
}
/* node:coverage enable */

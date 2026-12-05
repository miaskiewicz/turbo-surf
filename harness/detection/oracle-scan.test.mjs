// Offline tests + live gate for the stale-oracle scan (oracle-scan.mjs).
//
// The live gate ("no un-allowlisted oracle is stale") is the point: when turbo-dom
// bumps Chrome and a new branded capture lands, any oracle left behind fails here
// unless it is re-recorded or allowlisted as intentionally frozen. The rest of the
// file drives every branch of the scanner with synthetic inputs.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BRANDED_CAPTURE_RE,
  CHROME_VERSION_RE,
  DETECTION_DIR,
  STATUS,
  classifyOracle,
  discoverEngineChromeTarget,
  extractRecordedChrome,
  formatReport,
  globToRegExp,
  hasIdentityField,
  isIgnored,
  listOracleFiles,
  loadConfig,
  main,
  matchAllowlist,
  parseChromeVersion,
  parseJsonOrNull,
  relativePath,
  scanOracles,
} from "./oracle-scan.mjs";

const listed = (rows) => rows.map((o) => o.relPath).join("\n");
const at = (major) => ({ version: `${major}.0.0.0`, major });
const dirent = (name, dir) => ({ name, isDirectory: () => dir });

// --- live gate -------------------------------------------------------------------

test("live scan of harness/detection has no un-allowlisted stale oracle", () => {
  const result = scanOracles();
  assert.equal(
    result.stale.length,
    0,
    `stale oracles need re-recording or an allowlist entry:\n${listed(result.stale)}`,
  );
  assert.equal(result.ahead.length, 0, `oracles ahead of the target:\n${listed(result.ahead)}`);
  assert.equal(
    result.missing.length,
    0,
    `oracles with an identity field but no parseable version:\n${listed(result.missing)}`,
  );
  // The branded captures pin the current target; there is at least one current oracle.
  assert.ok(result.target.major >= 158);
  assert.ok(result.current.length >= 1);
});

test("the engine Chrome target is read from the newest branded OS-control capture", () => {
  const target = discoverEngineChromeTarget();
  assert.match(target.source, BRANDED_CAPTURE_RE);
  assert.equal(target.major, parseChromeVersion(target.version).major);
  assert.ok(target.major >= 158);
});

test("the committed allowlist config loads with ignore and allowlist arrays", () => {
  const config = loadConfig();
  assert.ok(Array.isArray(config.ignore));
  assert.ok(Array.isArray(config.allowlist));
  assert.ok(config.allowlist.every((entry) => entry.pattern && entry.reason));
});

// --- parseChromeVersion ----------------------------------------------------------

test("parseChromeVersion reads every recorded form and rejects the rest", () => {
  assert.deepEqual(parseChromeVersion("Chrome/158.0.8127.107"), {
    version: "158.0.8127.107",
    major: 158,
  });
  assert.deepEqual(parseChromeVersion("HeadlessChrome/156.0.8078.47"), {
    version: "156.0.8078.47",
    major: 156,
  });
  assert.deepEqual(parseChromeVersion("155.0.8059.40"), { version: "155.0.8059.40", major: 155 });
  assert.equal(parseChromeVersion("no version here"), null);
  assert.equal(parseChromeVersion(42), null);
  assert.match(CHROME_VERSION_RE.source, /Chrome/);
});

// --- hasIdentityField ------------------------------------------------------------

test("hasIdentityField recognises each identity shape and rejects non-oracles", () => {
  assert.equal(hasIdentityField({ browser: "Chrome/158.0.0.0" }), true);
  assert.equal(hasIdentityField({ browserVersion: "x" }), true);
  assert.equal(hasIdentityField({ chromeVersion: "x" }), true);
  assert.equal(hasIdentityField({ version: { product: "Chrome/158.0.0.0" } }), true);
  assert.equal(hasIdentityField({ version: { protocolVersion: "1.3" } }), false);
  assert.equal(hasIdentityField({ version: "1.3" }), false);
  assert.equal(hasIdentityField({ unrelated: 1 }), false);
  assert.equal(hasIdentityField(null), false);
  assert.equal(hasIdentityField("string"), false);
  assert.equal(hasIdentityField([1, 2]), false);
});

// --- extractRecordedChrome -------------------------------------------------------

test("extractRecordedChrome tries each encoding in order", () => {
  assert.equal(extractRecordedChrome({ unrelated: 1 }), null); // not oracle-shaped
  assert.deepEqual(extractRecordedChrome({ browser: "Chrome/155.0.8059.80" }).major, 155);
  assert.deepEqual(
    extractRecordedChrome({ browser: { product: "Chrome/158.0.8127.107" } }).major,
    158,
  );
  assert.deepEqual(extractRecordedChrome({ browserVersion: "Chrome/156.0.8078.47" }).major, 156);
  assert.deepEqual(extractRecordedChrome({ chromeVersion: "155.0.8059.40" }).major, 155);
  assert.deepEqual(
    extractRecordedChrome({ version: { product: "Chrome/158.0.8127.107" } }).major,
    158,
  );
  // oracle-shaped (has `browser`) but the value is not a version -> null
  assert.equal(extractRecordedChrome({ browser: { note: "none" } }), null);
});

// --- globToRegExp ----------------------------------------------------------------

test("globToRegExp supports leading **/, inline **, *, and literal escaping", () => {
  const leading = globToRegExp("**/*155*.json");
  assert.ok(leading.test("TRANSPORT-155.json")); // top-level, no directory
  assert.ok(leading.test("fixtures/x-155.json")); // nested
  assert.ok(!leading.test("156.json"));
  assert.ok(globToRegExp("a**").test("abXYc")); // inline ** -> .*
  const seg = globToRegExp("x*.json");
  assert.ok(seg.test("xy.json"));
  assert.ok(!seg.test("x/y.json")); // * does not cross a /
  const lit = globToRegExp("a.b+c");
  assert.ok(lit.test("a.b+c"));
  assert.ok(!lit.test("axbxc"));
});

// --- matchAllowlist / isIgnored --------------------------------------------------

test("matchAllowlist returns the first matching entry or null", () => {
  const allowlist = [
    { pattern: "**/*156*.json", reason: "156" },
    { pattern: "**/x.json", reason: "x" },
  ];
  assert.equal(matchAllowlist("fixtures/a-156.json", allowlist).reason, "156");
  assert.equal(matchAllowlist("fixtures/z.json", allowlist), null);
});

test("isIgnored matches any ignore glob", () => {
  assert.equal(isIgnored("a-LAST-RUN.json", ["**/*-LAST-RUN.json"]), true);
  assert.equal(isIgnored("a.json", ["**/*-LAST-RUN.json"]), false);
});

// --- discoverEngineChromeTarget (injected io) ------------------------------------

const capture = (major) => JSON.stringify({ browser: { product: `Chrome/${major}.0.0.0` } });

test("discoverEngineChromeTarget picks the max major and skips unparseable captures", () => {
  const files = {
    "chrome-identity-156-branded-os-control-2026-01-01.capture": capture(156),
    "chrome-identity-158-branded-os-control-2026-02-02.capture": capture(158),
    "chrome-identity-157-branded-os-control-2026-03-03.capture": "{}", // oracle-less -> skipped
    "chrome-identity-156-branded-os-control-provenance.capture": capture(999), // not date-stamped
    "chrome-identity-156.json": capture(999), // not a branded capture
  };
  const io = {
    readdir: () => Object.keys(files),
    readFile: (path) => files[path.split("/").pop()],
  };
  const target = discoverEngineChromeTarget("/root", io);
  assert.equal(target.major, 158);
  assert.equal(target.source, "chrome-identity-158-branded-os-control-2026-02-02.capture");
});

test("discoverEngineChromeTarget throws when no branded capture exists", () => {
  assert.throws(
    () =>
      discoverEngineChromeTarget("/root", {
        readdir: () => ["unrelated.json"],
        readFile: () => "{}",
      }),
    /no branded Chrome OS-control capture/,
  );
});

test("discoverEngineChromeTarget throws when every branded capture is unparseable", () => {
  const io = {
    readdir: () => ["chrome-identity-158-branded-os-control-2026-02-02.capture"],
    readFile: () => "{}",
  };
  assert.throws(() => discoverEngineChromeTarget("/root", io), /no parseable browser\.product/);
});

// --- classifyOracle --------------------------------------------------------------

const allowlist = [{ pattern: "**/*155*.json", reason: "frozen 155" }];

test("classifyOracle covers current, stale, ahead, frozen and missing", () => {
  assert.equal(
    classifyOracle({ relPath: "b.json", recorded: at(158), targetMajor: 158, allowlist }).status,
    STATUS.CURRENT,
  );
  assert.equal(
    classifyOracle({ relPath: "c.json", recorded: at(157), targetMajor: 158, allowlist }).status,
    STATUS.STALE,
  );
  assert.equal(
    classifyOracle({ relPath: "d.json", recorded: at(159), targetMajor: 158, allowlist }).status,
    STATUS.AHEAD,
  );
  const frozen = classifyOracle({
    relPath: "a-155.json",
    recorded: at(155),
    targetMajor: 158,
    allowlist,
  });
  assert.equal(frozen.status, STATUS.FROZEN);
  assert.equal(frozen.reason, "frozen 155");
  // missing version, not allowlisted -> reason null
  const missing = classifyOracle({
    relPath: "x.json",
    recorded: null,
    targetMajor: 158,
    allowlist,
  });
  assert.equal(missing.status, STATUS.MISSING);
  assert.equal(missing.reason, null);
  // missing version but allowlisted -> keeps the frozen reason
  const missingFrozen = classifyOracle({
    relPath: "y-155.json",
    recorded: null,
    targetMajor: 158,
    allowlist,
  });
  assert.equal(missingFrozen.status, STATUS.MISSING);
  assert.equal(missingFrozen.reason, "frozen 155");
});

// --- listOracleFiles / scanOracles (injected io) ---------------------------------

function fakeTree(tree) {
  // tree: { "rel/path.json": "<contents>" }; builds a withFileTypes-aware readdir + readFile.
  return {
    readdir: (current, opts) => {
      const prefix = current === "/root" ? "" : `${current.slice("/root/".length)}/`;
      const names = new Set();
      const dirs = new Set();
      for (const path of Object.keys(tree)) {
        if (!path.startsWith(prefix)) continue;
        const rest = path.slice(prefix.length);
        const slash = rest.indexOf("/");
        if (slash === -1) names.add(rest);
        else dirs.add(rest.slice(0, slash));
      }
      if (!opts?.withFileTypes) return [...names, ...dirs];
      return [...[...dirs].map((d) => dirent(d, true)), ...[...names].map((n) => dirent(n, false))];
    },
    readFile: (path) => tree[path.slice("/root/".length)],
  };
}

test("listOracleFiles walks directories and keeps only .json/.capture", () => {
  const io = fakeTree({
    "a.json": "{}",
    "note.txt": "x",
    "sub/f.capture": "{}",
  });
  const files = listOracleFiles("/root", io)
    .map((p) => p.slice("/root/".length))
    .toSorted();
  assert.deepEqual(files, ["a.json", "sub/f.capture"]);
});

test("scanOracles classifies a tree, honouring ignore and non-oracle skips", () => {
  const io = fakeTree({
    "a-155.json": JSON.stringify({ browser: "Chrome/155.0.8059.80" }),
    "b.json": JSON.stringify({ chromeVersion: "158.0.8127.107" }),
    "c.json": JSON.stringify({ chromeVersion: "157.0.0.0" }),
    "d.json": JSON.stringify({ browser: { note: "no product" } }), // identity field, no version
    "note.txt": "ignored by extension",
    "run-LAST-RUN.json": JSON.stringify({ chromeVersion: "155.0.0.0" }),
    "sub/f.capture": JSON.stringify({ version: { product: "Chrome/158.0.8127.107" } }),
    "sub/g.json": JSON.stringify({ unrelated: true }), // not oracle-shaped
  });
  const config = {
    ignore: ["**/*-LAST-RUN.json"],
    allowlist: [{ pattern: "**/*155*.json", reason: "frozen 155" }],
  };
  const result = scanOracles({
    dir: "/root",
    io,
    config,
    target: { major: 158, version: "158.0.0.0" },
  });
  const map = Object.fromEntries(result.oracles.map((o) => [o.relPath, o.status]));
  assert.deepEqual(map, {
    "a-155.json": STATUS.FROZEN,
    "b.json": STATUS.CURRENT,
    "c.json": STATUS.STALE,
    "d.json": STATUS.MISSING,
    "sub/f.capture": STATUS.CURRENT,
  });
  assert.equal(result.current.length, 2);
  assert.equal(result.stale.length, 1);
  assert.equal(result.frozen.length, 1);
  assert.equal(result.missing.length, 1);
  assert.equal(result.ahead.length, 0);
});

// --- loadConfig defaults ---------------------------------------------------------

test("loadConfig defaults ignore and allowlist to empty arrays", () => {
  const io = { readFile: () => "{}" };
  const config = loadConfig("/root", io);
  assert.deepEqual(config, { ignore: [], allowlist: [] });
});

// --- parseJsonOrNull / relativePath ----------------------------------------------

test("parseJsonOrNull returns the value or null on bad JSON", () => {
  assert.deepEqual(parseJsonOrNull('{"a":1}'), { a: 1 });
  assert.equal(parseJsonOrNull("{bad"), null);
});

test("relativePath strips the dir prefix with or without a trailing slash", () => {
  assert.equal(relativePath("/root", "/root/a/b.json"), "a/b.json");
  assert.equal(relativePath("/root/", "/root/a/b.json"), "a/b.json");
  assert.equal(relativePath("/root", "/other/x.json"), "/other/x.json"); // not under dir
});

// --- formatReport / main ---------------------------------------------------------

test("formatReport lists stale, ahead and missing, and the clean-slate line", () => {
  const target = { major: 158, version: "158.0.8127.107", source: "cap" };
  const dirty = formatReport({
    target,
    oracles: [1, 2, 3],
    current: [1],
    stale: [{ relPath: "c.json", recorded: { version: "157.0.0.0" } }],
    frozen: [],
    ahead: [{ relPath: "d.json", recorded: { version: "159.0.0.0" } }],
    missing: [{ relPath: "x.json", recorded: null }],
  });
  assert.match(dirty, /STALE   c\.json/);
  assert.match(dirty, /AHEAD   d\.json/);
  assert.match(dirty, /MISSING x\.json/);
  assert.doesNotMatch(dirty, /No un-allowlisted stale/);

  const clean = formatReport({
    target,
    oracles: [],
    current: [],
    stale: [],
    frozen: [],
    ahead: [],
    missing: [],
  });
  assert.match(clean, /No un-allowlisted stale oracles/);
});

test("main returns 0 when clean and 1 when stale, using the given logger", () => {
  const io = fakeTree({
    "b.json": JSON.stringify({ chromeVersion: "158.0.0.0" }),
  });
  const config = { ignore: [], allowlist: [] };
  const target = { major: 158, version: "158.0.0.0", source: "cap" };
  const logs = [];
  const clean = main({
    log: (line) => logs.push(line),
    scanOptions: { dir: "/root", io, config, target },
  });
  assert.equal(clean, 0);
  assert.equal(logs.length, 1);

  const stale = main({
    scanOptions: {
      dir: "/root",
      io: fakeTree({ "c.json": JSON.stringify({ chromeVersion: "150.0.0.0" }) }),
      config,
      target,
    },
  });
  assert.equal(stale, 1); // default logger (console.log) path
});

test("DETECTION_DIR points at this harness/detection directory", () => {
  assert.match(DETECTION_DIR, /harness\/detection\/?$/);
});

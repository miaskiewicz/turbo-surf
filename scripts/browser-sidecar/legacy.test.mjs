import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { Readable } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { cli, legacyConfig, legacyRequest, legacyResult, readLegacyInput } from "./legacy.mjs";
import { LIMITS } from "./managed.mjs";

const PROFILE = Object.freeze({
  version: 1,
  native: { chromeMajor: 158, fullVersion: "158.0.8127.108" },
  userAgent: "Chrome/158",
  acceptLanguage: "en-US",
  platform: "Linux x86_64",
  deviceScaleFactor: 1,
  userAgentData: {
    brands: [{ brand: "Chromium", version: "158" }],
    fullVersionList: [{ brand: "Chromium", version: "158.0.8127.108" }],
    platform: "Linux",
    platformVersion: "",
    architecture: "x86",
    bitness: "64",
    model: "",
    mobile: false,
    wow64: false,
  },
  requested: {},
  unsupported: [],
  provenance: { userAgent: "session-header" },
});
const TARGET = "https://app.example.test/app/page";
const COOKIE = Object.freeze({
  name: "session",
  value: "issued",
  domain: "app.example.test",
  path: "/",
  expires: -1,
  secure: true,
  httpOnly: true,
  sameSite: "Lax",
  hostOnly: true,
});
function response(patch = {}) {
  return {
    version: 1,
    status: 200,
    finalUrl: TARGET,
    cookies: [COOKIE],
    headers: { "user-agent": "Chrome/158" },
    identity: {
      browserVersion: "159.0.8154.112",
      browserMajor: 159,
      nativeMajor: 158,
      profileMatch: false,
    },
    evidence: {
      navigation: true,
      challengePresent: false,
      cookieCount: Array.isArray(patch.cookies) ? patch.cookies.length : 1,
    },
    ...patch,
  };
}

test("legacy nullable fields become an exact managed request", () => {
  const input = legacyRequest({
    url: TARGET,
    vendor: "ordinary",
    userAgent: "Chrome/158",
    proxy: null,
  });
  assert.equal(input.version, 1);
  assert.equal(input.vendor, "ordinary");
  assert.equal(input.userAgent, "Chrome/158");
  assert.equal(input.proxy, undefined);
  assert.deepEqual(input.cookies, []);
  const minimal = legacyRequest({
    url: TARGET,
    vendor: null,
    userAgent: null,
    waitMs: 0,
    timeoutMs: 20,
  });
  assert.equal(minimal.vendor, undefined);
  assert.equal(minimal.userAgent, undefined);
  assert.equal(minimal.waitMs, 0);
  assert.equal(minimal.timeoutMs, 20);
  assert.equal(legacyRequest({ version: 1, url: TARGET }).version, 1);
});

test("legacy input cannot choose a process or replace owned command config", () => {
  for (const input of [
    null,
    [],
    false,
    { url: TARGET, executablePath: "/tmp/evil" },
    { url: TARGET, cookies: [COOKIE] },
    { url: TARGET, version: 2 },
    { url: TARGET, version: null },
    { url: "file:///tmp/a" },
    { url: TARGET, waitMs: "5" },
  ])
    assert.throws(() => legacyRequest(input));
});

test("legacy framing accepts chunks but caps bytes and strict UTF-8 JSON", async () => {
  const parsed = await readLegacyInput(
    Readable.from(['{"url":', JSON.stringify(TARGET), ',"proxy":null}']),
  );
  assert.equal(parsed.url, TARGET);
  await assert.rejects(readLegacyInput(Readable.from(["{"])), /invalid_json/);
  await assert.rejects(readLegacyInput(Readable.from([Buffer.from([0xff])])), /invalid_json/);
  await assert.rejects(
    readLegacyInput(Readable.from([Buffer.alloc(LIMITS.inputBytes + 1)])),
    /input_too_large/,
  );
});

test("legacy map retains full cookie metadata alongside actual session lifetime", () => {
  const value = legacyResult(response(), TARGET, 1000);
  assert.deepEqual({ ...value.cookies }, { session: "issued" });
  assert.deepEqual(value.cookieRecords, [COOKIE]);
  assert.equal(value.ttlMs, null);
  assert.equal(value.protocol, "managed-legacy-v1");
  assert.equal(value.identity.profileMatch, false);
  assert.equal(value.status, 200);
  assert.equal(value.headers["user-agent"], "Chrome/158");
  const now = legacyResult(response(), TARGET);
  assert.equal(now.ttlMs, null);
});

test("TTL comes from the earliest actual finite cookie expiry", () => {
  const cookies = [
    COOKIE,
    { ...COOKIE, name: "short", expires: 1002.125 },
    { ...COOKIE, name: "long", expires: 1020 },
  ];
  assert.equal(legacyResult(response({ cookies }), TARGET, 1000).ttlMs, 2125);
  const huge = legacyResult(response({ cookies: [{ ...COOKIE, expires: 1e300 }] }), TARGET, 1000);
  assert.equal(huge.ttlMs, Number.MAX_SAFE_INTEGER);
});

test("only currently live and URL-applicable cookie records may flatten", () => {
  const cookies = [
    { ...COOKIE, name: "app", path: "/app" },
    { ...COOKIE, name: "slash", path: "/app/" },
    { ...COOKIE, name: "exact", path: "/app/page" },
    { ...COOKIE, name: "wrong", path: "/application" },
    { ...COOKIE, name: "future", path: "/app/page/child" },
    { ...COOKIE, name: "expired", expires: 999 },
    { ...COOKIE, name: "boundary", expires: 1000 },
  ];
  const value = legacyResult(response({ cookies }), TARGET, 1000);
  assert.deepEqual(Object.keys(value.cookies), ["app", "slash", "exact"]);
  assert.equal(value.cookieRecords.length, cookies.length);
  assert.deepEqual(value.cookieRecords, cookies);
  assert.equal(value.evidence.cookieCount, value.cookieRecords.length);
  assert.equal(value.ttlMs, null);
});

test("secure-cookie matching follows HTTPS and loopback exceptions", () => {
  for (const url of [
    "http://localhost/app",
    "http://child.localhost/app",
    "http://127.0.0.1/app",
    "http://[::1]/app",
  ]) {
    const parsed = new URL(url);
    const cookie = { ...COOKIE, domain: parsed.hostname };
    assert.equal(
      legacyResult(response({ finalUrl: url, cookies: [cookie] }), url, 1000).cookies.session,
      "issued",
    );
  }
  const insecure = "http://app.example.test/app";
  assert.throws(
    () => legacyResult(response({ finalUrl: insecure }), insecure, 1000),
    /no_live_applicable_cookie/,
  );
  const nonsecure = { ...COOKIE, secure: false };
  assert.equal(
    legacyResult(response({ finalUrl: insecure, cookies: [nonsecure] }), insecure, 1000).cookies
      .session,
    "issued",
  );
});

test("unrelated, expired-only or wrong-path cookies are never token success", () => {
  for (const cookies of [[], [{ ...COOKIE, expires: 999 }], [{ ...COOKIE, path: "/elsewhere" }]]) {
    assert.throws(
      () => legacyResult(response({ cookies }), TARGET, 1000),
      /no_live_applicable_cookie/,
    );
  }
  assert.throws(
    () => legacyResult(response({ cookies: [{ ...COOKIE, domain: "other.test" }] }), TARGET, 1000),
    /cookie_outside_origin/,
  );
  assert.throws(
    () => legacyResult(response({ cookies: {} }), TARGET, 1000),
    /invalid_cookies|inconsistent_cookie_evidence/,
  );
  assert.throws(
    () => legacyResult(response({ cookies: Array(513).fill(COOKIE) }), TARGET, 1000),
    /invalid_cookies/,
  );
});

test("duplicate names across valid scopes fail instead of losing cookie selection semantics", () => {
  const cookies = [COOKIE, { ...COOKIE, path: "/app", value: "more-specific" }];
  assert.throws(() => legacyResult(response({ cookies }), TARGET, 1000), /ambiguous_cookie_name/);
  const expiredDuplicate = [COOKIE, { ...COOKIE, path: "/app", expires: 999 }];
  assert.equal(
    legacyResult(response({ cookies: expiredDuplicate }), TARGET, 1000).cookies.session,
    "issued",
  );
});

test("cookie names never mutate a prototype while building the old map", () => {
  const value = legacyResult(
    response({ cookies: [{ ...COOKIE, name: "__proto__" }] }),
    TARGET,
    1000,
  );
  assert.equal(Object.getPrototypeOf(value.cookies), null);
  assert.equal(Object.hasOwn(value.cookies, "__proto__"), true);
  assert.equal(JSON.parse(JSON.stringify(value.cookies)).__proto__, "issued");
});

test("HTTP denial and explicit challenge evidence never become legacy success", () => {
  for (const status of [199, 300, 403, 429, 503]) {
    assert.throws(() => legacyResult(response({ status }), TARGET, 1000), /navigation_not_usable/);
  }
  for (const evidence of [
    undefined,
    {},
    { navigation: false, challengePresent: false },
    { navigation: true, challengePresent: true },
  ]) {
    assert.throws(
      () => legacyResult(response({ evidence }), TARGET, 1000),
      /challenge_not_cleared/,
    );
  }
});

test("malformed response, cross-origin final URL and invalid clock fail explicitly", () => {
  for (const value of [null, { version: 2 }, response({ status: 200.5 })])
    assert.throws(() => legacyResult(value, TARGET, 1000), /invalid_response/);
  for (const now of [NaN, Infinity, -1])
    assert.throws(() => legacyResult(response(), TARGET, now), /invalid_clock/);
  assert.throws(
    () => legacyResult(response({ finalUrl: "https://other.test/" }), TARGET, 1000),
    /cross_origin_navigation/,
  );
  assert.throws(
    () => legacyResult(response({ headers: { authorization: "secret" } }), TARGET, 1000),
    /invalid_headers/,
  );
});

function browserFixture(options = {}) {
  const calls = [];
  const commands = [];
  const launches = [];
  const page = new EventEmitter();
  const frame = {};
  const navigation = {
    frame: () => frame,
    status: () => options.status ?? 200,
    request: () => ({
      url: () => TARGET,
      isNavigationRequest: () => true,
      allHeaders: async () => options.headers ?? { "user-agent": "Chrome/158" },
    }),
  };
  Object.assign(page, {
    mainFrame: () => frame,
    url: () => TARGET,
    goto: async () => {
      if (options.goto) return options.goto();
      page.emit("response", navigation);
      return navigation;
    },
    evaluate: async (fn) => {
      if (fn.name === "browserProfile") return { webdriver: false };
      if (fn.name === "profileObservations") return options.observations ?? {};
      if (fn.name === "observeUserAgentData") return fn({});
      return "<main>Useful page</main>";
    },
  });
  const context = {
    pages: () => [page],
    newCDPSession: async () => ({
      send: async (method, params) => {
        commands.push([method, params]);
      },
    }),
    browser: () => ({ version: () => "159.0.8154.112" }),
    cookies: async () => options.cookies ?? [COOKIE],
    close: async () => {
      calls.push("close");
    },
  };
  const deps = {
    makeProfile: async () => "/owned/unique",
    removeProfile: async () => {
      calls.push("remove");
    },
    libraryVersion: () => "1.59.4",
    chromium: async () => ({
      launchPersistentContext: async (_profile, options) => {
        calls.push("launch");
        launches.push(options);
        return context;
      },
    }),
  };
  return { calls, deps, commands, launches };
}

function ioFixture(input) {
  const io = new EventEmitter();
  io.env = { TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root" };
  const output = { stdout: "", stderr: "" };
  io.stdin = Readable.from([input]);
  io.stdout = {
    write: (value) => {
      output.stdout += value;
    },
  };
  io.stderr = {
    write: (value) => {
      output.stderr += value;
    },
  };
  return { io, output };
}

test("actual adapter orchestration invokes managed lifecycle and emits old token shape", async () => {
  const f = browserFixture();
  const { io, output } = ioFixture(
    JSON.stringify({ url: TARGET, userAgent: "Chrome/158", proxy: null, waitMs: 0 }),
  );
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 0);
  const value = JSON.parse(output.stdout);
  assert.deepEqual(value.cookies, { session: "issued" });
  assert.equal(value.cookieRecords[0].httpOnly, true);
  assert.equal(value.ttlMs, null);
  assert.deepEqual(f.calls, ["launch", "close", "remove"]);
  assert.equal(output.stderr, "");
  assert.equal(io.listenerCount("SIGINT"), 0);
  assert.equal(io.listenerCount("SIGTERM"), 0);
});

test("adapter failure never leaks browser proxy, URL or cookie diagnostics", async () => {
  const f = browserFixture({
    goto: async () => {
      throw new Error("password=secret cookie=secret");
    },
  });
  const { io, output } = ioFixture(JSON.stringify({ url: TARGET, waitMs: 0 }));
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
  assert.equal(output.stdout, "");
  assert.equal(output.stderr, "legacy_sidecar: navigation_failed\n");
  assert.deepEqual(f.calls, ["launch", "close", "remove"]);
});

test("adapter cancellation closes browser and removes owned profile", async () => {
  const { io, output } = ioFixture(JSON.stringify({ url: TARGET, waitMs: 0 }));
  const f = browserFixture({
    goto: async () => {
      io.emit("SIGTERM");
      return new Promise(() => {});
    },
  });
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
  assert.deepEqual(f.calls, ["launch", "close", "remove"]);
  assert.equal(output.stdout, "");
});

test("adapter cancellation stops input framing before launch", async () => {
  const { io, output } = ioFixture("");
  io.stdin = new Readable({ read() {} });
  const running = cli(["--browser", "/owned/chrome"], io);
  setImmediate(() => io.emit("SIGINT"));
  assert.equal(await running, 1);
  assert.equal(io.stdin.destroyed, true);
  assert.equal(output.stdout, "");
});

test("actual Node adapter entry rejects bad argv without raw diagnostics", () => {
  const value = spawnSync(
    process.execPath,
    [fileURLToPath(new URL("./legacy.mjs", import.meta.url)), "--exec", "secret"],
    { input: "secret", encoding: "utf8", timeout: 1000 },
  );
  assert.equal(value.status, 1);
  assert.equal(value.stdout, "");
  assert.equal(value.stderr, "legacy_sidecar: navigation_failed\n");
});

test("legacy projection rejects mismatched browser cookie evidence", () => {
  assert.throws(
    () =>
      legacyResult(
        response({ evidence: { navigation: true, challengePresent: false, cookieCount: 2 } }),
        TARGET,
        1000,
      ),
    /inconsistent_cookie_evidence/,
  );
});

test("legacy process accepts only an owned profile root from host argv or env", () => {
  const args = ["--browser", "/owned/chrome"];
  assert.equal(
    legacyConfig(args, { TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root" }).profileRoot,
    "/owned/root",
  );
  assert.equal(
    legacyConfig([...args, "--profile-root", "/owned/root"], {}).profileRoot,
    "/owned/root",
  );
  assert.equal(
    legacyConfig([...args, "--profile-root", "/owned/root"], {
      TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root",
    }).profileRoot,
    "/owned/root",
  );
  assert.throws(() => legacyConfig(args, {}), /missing_owned_profile_root/);
  assert.throws(
    () => legacyConfig(args, { TURBO_SURF_SIDECAR_PROFILE_ROOT: "relative" }),
    /invalid_profile_path/,
  );
  assert.throws(
    () =>
      legacyConfig([...args, "--profile-root", "/other/root"], {
        TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root",
      }),
    /conflicting_profile_root/,
  );
  const saved = process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
  try {
    process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT = "/owned/default";
    assert.equal(legacyConfig(args).profileRoot, "/owned/default");
  } finally {
    if (saved === undefined) delete process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
    else process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT = saved;
  }
});

test("legacy CLI checks profile ownership before launching any browser", async () => {
  const { io, output } = ioFixture(JSON.stringify({ url: TARGET }));
  io.env = {};
  const f = browserFixture();
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
  assert.equal(f.calls.length, 0);
  assert.equal(output.stdout, "");
});

test("full legacy snapshot keeps other paths while the old map stays URL-specific", () => {
  const cookies = [COOKIE, { ...COOKIE, path: "/other-path", value: "other-value", expires: 1100 }];
  const value = legacyResult(response({ cookies }), TARGET, 1000);
  assert.deepEqual({ ...value.cookies }, { session: "issued" });
  assert.deepEqual(value.cookieRecords, cookies);
  assert.equal(value.evidence.cookieCount, 2);
  assert.equal(value.cookieRecords.length, value.evidence.cookieCount);
  assert.equal(value.ttlMs, null);
});

test("full legacy records preserve expiry and deletion without minting expired tokens", () => {
  const cookies = [
    { ...COOKIE, expires: 1010 },
    { ...COOKIE, name: "other", path: "/other-path", expires: 1001 },
    { ...COOKIE, name: "expired", expires: 999 },
    { ...COOKIE, name: "deleted", expires: 0 },
  ];
  const value = legacyResult(response({ cookies }), TARGET, 1000);
  assert.deepEqual({ ...value.cookies }, { session: "issued" });
  assert.equal(value.ttlMs, 10000);
  assert.deepEqual(value.cookieRecords, cookies);
  assert.equal(value.cookieRecords.length, value.evidence.cookieCount);
  assert.equal(value.cookieRecords.find((cookie) => cookie.name === "deleted").expires, 0);
  assert.throws(
    () => legacyResult(response({ cookies: cookies.slice(1) }), TARGET, 1000),
    /no_live_applicable_cookie/,
  );
});

test("legacy managed adapter passes only an optional validated shared profile", async () => {
  const parsed = legacyRequest({ url: TARGET, profile: PROFILE });
  assert.deepEqual(parsed.profile, PROFILE);
  assert.equal(parsed.userAgent, PROFILE.userAgent);
  assert.equal(parsed.headers["accept-language"], PROFILE.acceptLanguage);
  assert.notEqual(parsed.profile.userAgentData, PROFILE.userAgentData);
  assert.equal(legacyRequest({ url: TARGET, profile: null }).profile, undefined);
  assert.equal(legacyRequest({ url: TARGET }).profile, undefined);
  assert.throws(
    () => legacyRequest({ url: TARGET, profile: PROFILE, userAgent: "Chrome/159" }),
    /conflicting_profile_user_agent/,
  );
  const f = browserFixture();
  const { io, output } = ioFixture(
    JSON.stringify({ url: TARGET, profile: { ...PROFILE, version: 99 } }),
  );
  const deps = {
    ...f.deps,
    makeProfile: async () => {
      assert.fail("invalid profile started a browser profile");
    },
  };
  assert.equal(await cli(["--browser", "/owned/chrome"], io, deps), 1);
  assert.equal(output.stdout, "");
  assert.equal(output.stderr, "legacy_sidecar: navigation_failed\n");
  assert.equal(f.calls.length, 0);
});

test("legacy profile reaches managed CDP while its real token envelope is retained", async () => {
  const f = browserFixture({
    headers: { "user-agent": PROFILE.userAgent, "accept-language": PROFILE.acceptLanguage },
    observations: {
      userAgent: PROFILE.userAgent,
      platform: PROFILE.platform,
      deviceScaleFactor: 1,
    },
  });
  const { io, output } = ioFixture(JSON.stringify({ url: TARGET, profile: PROFILE, waitMs: 0 }));
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 0);
  assert.equal(f.launches[0].userAgent, PROFILE.userAgent);
  assert.deepEqual(
    f.commands.map(([method]) => method),
    ["Emulation.setUserAgentOverride", "Emulation.setDeviceMetricsOverride"],
  );
  assert.deepEqual(f.commands[0][1].userAgentMetadata, PROFILE.userAgentData);
  const value = JSON.parse(output.stdout);
  assert.equal(value.protocol, "managed-legacy-v1");
  assert.deepEqual(value.cookies, { session: "issued" });
  assert.deepEqual(value.cookieRecords, [COOKIE]);
  assert.equal(value.ttlMs, null);
  assert.equal(value.identity.profileApplication.requested.native.chromeMajor, 158);
  assert.equal(value.identity.profileApplication.observed.browserVersion, "159.0.8154.112");
  assert.equal(value.identity.profileApplication.observed.userAgentData.status, "unavailable");
  assert.deepEqual(value.identity.profileApplication.observed.clientHints.requests, [
    { url: TARGET, phase: "navigation", headers: {} },
  ]);
  assert.equal(value.headers["sec-ch-ua"], undefined);
  assert.equal(value.identity.profileApplication.certified, false);
  assert.equal(value.identity.profileMatch, false);
  assert.deepEqual(f.calls, ["launch", "close", "remove"]);
  assert.equal(output.stderr, "");
});

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import {
  LIMITS,
  browserProfile,
  challengePresent,
  cli,
  closeContext,
  cookieRecord,
  encodeOutput,
  headers,
  health,
  hostConfig,
  httpUrl,
  identity,
  parseArgs,
  parseRequest,
  proxyOptions,
  readInput,
  run,
} from "./managed.mjs";

const URL = "https://app.example.test/start";
const COOKIE = Object.freeze({
  name: "session",
  value: "server-issued",
  domain: "app.example.test",
  path: "/",
  expires: -1,
  secure: true,
  httpOnly: true,
  sameSite: "Lax",
  hostOnly: true,
});
const CONFIG = Object.freeze({ browser: "/owned/chrome", nativeMajor: 158, headless: true });
const request = (patch = {}) => parseRequest({ version: 1, url: URL, waitMs: 0, ...patch });

function fixture(options = {}) {
  const calls = [];
  const frame = {};
  const page = new EventEmitter();
  let finalUrl = options.finalUrl ?? URL;
  const response = {
    frame: () => frame,
    url: () => finalUrl,
    status: () => options.status ?? 200,
    request: () => ({
      isNavigationRequest: () => true,
      allHeaders: async () =>
        options.headers ?? {
          "user-agent": "Mozilla/5.0 Chrome/159.0.0.0",
          "accept-language": "en-US",
          cookie: "secret",
        },
    }),
  };
  Object.assign(page, {
    mainFrame: () => frame,
    url: () => finalUrl,
    goto: async (url, opts) => {
      calls.push(["goto", url, opts]);
      if (options.goto) return options.goto(page, response);
      page.emit("response", response);
      return options.missingResponse ? null : response;
    },
    evaluate: async (callback) => {
      if (callback.name === "browserProfile")
        return { webdriver: false, userAgent: "actual", webgl: null };
      options.onEvaluate?.(page, response);
      if (options.changeUrl) finalUrl = options.changeUrl;
      return options.html ?? "<main>actual useful page</main>";
    },
  });
  const context = {
    pages: () => (options.noPages ? [] : [page]),
    newPage: async () => {
      calls.push(["newPage"]);
      return page;
    },
    browser: () => ({ version: () => options.version ?? "159.0.8154.112" }),
    cookies: async () => options.cookies ?? [{ ...COOKIE, hostOnly: undefined }],
    addCookies: async (cookies) => {
      calls.push(["addCookies", cookies]);
    },
    close: async () => {
      calls.push(["close"]);
      if (options.close) await options.close();
    },
  };
  const deps = {
    libraryVersion: () => "1.59.4",
    makeProfile: async (root) => {
      calls.push(["makeProfile", root]);
      return "/owned/profile/unique";
    },
    removeProfile: async (path) => {
      calls.push(["removeProfile", path]);
    },
    chromium: async () => ({
      launchPersistentContext: async (profile, opts) => {
        calls.push(["launch", profile, opts]);
        if (options.launch) return options.launch(context);
        return context;
      },
    }),
  };
  return { page, response, context, calls, deps };
}

test("HTTP URLs reject credentials, alternate protocols, controls and excess bytes", () => {
  assert.equal(httpUrl("http://localhost:3000/a").hostname, "localhost");
  for (const value of [
    null,
    "",
    "file:///tmp/a",
    "javascript:1",
    "https://a:b@example.test",
    "https://example.test/\n",
    "a".repeat(16385),
    "bad uri",
  ]) {
    assert.throws(() => httpUrl(value), /invalid_url/);
  }
});

test("proxy keeps decoded auth out of server URL and rejects unsupported auth", () => {
  assert.equal(proxyOptions(undefined), undefined);
  assert.deepEqual(proxyOptions("http://name%40mail:p%3Ass@127.0.0.1:8080"), {
    server: "http://127.0.0.1:8080",
    bypass: "<-loopback>",
    username: "name@mail",
    password: "p:ss",
  });
  assert.deepEqual(proxyOptions("socks5://[::1]:1080"), {
    server: "socks5://[::1]:1080",
    bypass: "<-loopback>",
  });
  for (const value of [
    null,
    "bad",
    "ftp://example.test",
    "http://example.test/path",
    "http://example.test/?a=b",
    "http://example.test/#x",
    "http://%xx:p@a",
    "http://a:%0a@b",
  ]) {
    assert.throws(() => proxyOptions(value), /invalid_proxy/);
  }
  assert.throws(() => proxyOptions("socks5://a:b@host:1"), /unsupported_socks_auth/);
});

test("only finite request header allowlist crosses browser boundary", () => {
  assert.deepEqual(headers({ Accept: "text/html", "ACCEPT-LANGUAGE": "en-US" }), {
    accept: "text/html",
    "accept-language": "en-US",
  });
  assert.deepEqual(headers(), {});
  for (const value of [
    null,
    [],
    { authorization: "secret" },
    { cookie: "x=y" },
    { Accept: "a", accept: "b" },
    { accept: "x\r\ny" },
    { accept: "a".repeat(4097) },
  ]) {
    assert.throws(() => headers(value), /invalid_headers/);
  }
});

test("cookie metadata retains scope, expiry and flags without a fabricated TTL", () => {
  assert.deepEqual(cookieRecord(COOKIE, "app.example.test"), COOKIE);
  assert.equal(
    cookieRecord(
      { ...COOKIE, domain: ".example.test", hostOnly: false, expires: 1900000000 },
      "app.example.test",
    ).expires,
    1900000000,
  );
  assert.equal(
    cookieRecord(
      { ...COOKIE, value: "", secure: false, httpOnly: false, sameSite: "Strict" },
      "app.example.test",
    ).value,
    "",
  );
  assert.equal(
    cookieRecord(
      { ...COOKIE, domain: "app.example.test", hostOnly: false, sameSite: "None" },
      "app.example.test",
    ).hostOnly,
    false,
  );
});

test("cookie validation rejects scope widening, injection and invalid metadata", () => {
  const cases = [
    null,
    { ...COOKIE, name: "" },
    { ...COOKIE, name: "a=b" },
    { ...COOKIE, name: "x".repeat(257) },
    { ...COOKIE, value: "x;y" },
    { ...COOKIE, value: 1 },
    { ...COOKIE, value: "x".repeat(4097) },
    { ...COOKIE, domain: "evil.test" },
    { ...COOKIE, domain: ".example.test" },
    { ...COOKIE, domain: "app.example.test/path" },
    { ...COOKIE, domain: "a@b.test" },
    { ...COOKIE, path: "relative" },
    { ...COOKIE, path: "/a;b" },
    { ...COOKIE, expires: NaN },
    { ...COOKIE, expires: -2 },
    { ...COOKIE, expires: Infinity },
    { ...COOKIE, secure: "true" },
    { ...COOKIE, httpOnly: 1 },
    { ...COOKIE, hostOnly: null },
    { ...COOKIE, sameSite: "lax" },
    { ...COOKIE, sameSite: "None", secure: false },
    { ...COOKIE, name: "__Secure-test", secure: false },
    { ...COOKIE, name: "__Host-test", hostOnly: false },
    { ...COOKIE, name: "__Host-test", path: "/x" },
  ];
  for (const value of cases) assert.throws(() => cookieRecord(value, "app.example.test"));
  assert.throws(
    () => cookieRecord({ ...COOKIE, partitionKey: "https://example.test" }, "app.example.test"),
    /partitioned_cookie_unsupported/,
  );
});

test("request enforces protocol, field types and bounded timing", () => {
  const defaults = parseRequest({ version: 1, url: URL });
  assert.equal(defaults.timeoutMs, 30000);
  assert.equal(defaults.waitMs, 500);
  assert.deepEqual(defaults.cookies, []);
  const good = request({
    vendor: "ordinary",
    userAgent: "Chrome/158.0.0.0",
    headers: { "user-agent": "Chrome/158.0.0.0" },
    cookies: [COOKIE],
    proxy: "https://proxy.test",
    timeoutMs: 120000,
    waitMs: 10000,
  });
  assert.equal(good.cookies[0].httpOnly, true);
  assert.equal(
    request({ headers: { "user-agent": "Chrome/158.0.0.0" } }).userAgent,
    "Chrome/158.0.0.0",
  );
  const cases = [
    null,
    [],
    { version: 2, url: URL },
    { version: 1, url: URL, executablePath: "/tmp/evil" },
    { version: 1, url: URL, timeoutMs: 0 },
    { version: 1, url: URL, timeoutMs: 120001 },
    { version: 1, url: URL, timeoutMs: 1.2 },
    { version: 1, url: URL, waitMs: -1 },
    { version: 1, url: URL, waitMs: 10001 },
    { version: 1, url: URL, userAgent: "é" },
    { version: 1, url: URL, vendor: "" },
    { version: 1, url: URL, cookies: null },
    { version: 1, url: URL, cookies: {} },
    { version: 1, url: URL, cookies: Array(513).fill(COOKIE) },
    { version: 1, url: URL, userAgent: "Chrome/158", headers: { "user-agent": "other" } },
  ];
  for (const value of cases) {
    if (value?.cookies === null) assert.deepEqual(parseRequest(value).cookies, []);
    else assert.throws(() => parseRequest(value));
  }
});

test("host-owned argv chooses executable, profile root and display mode", () => {
  assert.deepEqual(parseArgs(["--browser", "/owned/chrome"]), CONFIG);
  assert.deepEqual(
    parseArgs([
      "--headless",
      "false",
      "--browser",
      "/owned/chrome",
      "--profile-root",
      "/owned/root",
      "--native-major",
      "159",
    ]),
    {
      browser: "/owned/chrome",
      headless: false,
      profileRoot: "/owned/root",
      nativeMajor: 159,
    },
  );
  for (const args of [
    [],
    ["--browser", "relative"],
    ["--browser"],
    ["--browser", "/a", "--browser", "/b"],
    ["--browser", "/a", "--exec", "x"],
    ["--browser", "/a", "--headless", "0"],
    ["--browser", "/a", "--profile-root", "relative"],
    ["--browser", "/a", "--native-major", "bad"],
    ["--browser", "/a\0"],
  ])
    assert.throws(() => parseArgs(args));
});

test("input chunks have finite byte limit and strict UTF-8 JSON", async () => {
  const result = await readInput(Readable.from(['{"version":1,', `"url":"${URL}"}`]));
  assert.equal(result.url, URL);
  await assert.rejects(readInput(Readable.from(["{"])), /invalid_json/);
  await assert.rejects(readInput(Readable.from([Buffer.from([0xff])])), /invalid_json/);
  await assert.rejects(
    readInput(Readable.from([Buffer.alloc(LIMITS.inputBytes + 1)])),
    /input_too_large/,
  );
});

test("output cap is measured in encoded bytes", () => {
  assert.equal(encodeOutput({ ok: true }), '{"ok":true}');
  assert.throws(() => encodeOutput({ value: "é".repeat(LIMITS.outputBytes) }), /output_too_large/);
});

test("challenge diagnostic does not claim clearance from cookie presence", () => {
  assert.equal(challengePresent("Hello", URL, 200), false);
  assert.equal(challengePresent("Hello", URL, 429), true);
  assert.equal(challengePresent("Checking your browser", URL, 200), true);
  assert.equal(challengePresent("Hello", "https://example.test/cdn-cgi/challenge", 200), true);
});

test("identity never certifies full fingerprint from a major or UA string", () => {
  assert.equal(identity("159.0.8154.112", "actual", "Chrome/158.0.0.0", 158).majorMatch, false);
  const equal = identity("158.0.8127.108", "actual", "Chrome/158.0.0.0", 158);
  assert.equal(equal.majorMatch, true);
  assert.equal(equal.profileMatch, false);
  assert.equal(identity("158.0.8127.108", "actual", undefined, 158).requestedUserAgent, null);
  assert.equal(identity("158.0.8127.108", "actual", "Firefox", 158).majorMatch, false);
  for (const version of ["not-version", "159junk", "0.0.0.0", null])
    assert.throws(() => identity(version, "a", undefined, 158), /invalid_browser_version/);
});

test("browser navigation exports actual scoped cookies and allowlisted request headers", async () => {
  const f = fixture({
    noPages: true,
    cookies: [
      { ...COOKIE, hostOnly: undefined },
      { ...COOKIE, domain: ".example.test", path: "/next", hostOnly: undefined },
      { ...COOKIE, domain: ".third-party.test", hostOnly: undefined },
    ],
  });
  const result = await run(
    request({
      userAgent: "Chrome/158.0.0.0",
      headers: { accept: "text/html" },
      cookies: [COOKIE, { ...COOKIE, domain: "example.test", hostOnly: false }],
    }),
    { ...CONFIG, profileRoot: "/owned/root" },
    f.deps,
  );
  assert.equal(result.status, 200);
  assert.equal(result.finalUrl, URL);
  assert.equal(result.cookies.length, 2);
  assert.equal(result.cookies[1].hostOnly, false);
  assert.equal(result.cookies[1].path, "/next");
  assert.equal(result.headers.cookie, undefined);
  assert.equal(result.identity.browserVersion, "159.0.8154.112");
  assert.equal(result.identity.profileMatch, false);
  assert.equal(result.evidence.navigation, true);
  assert.equal(result.evidence.hardening.clearanceCertified, false);
  assert.equal(f.calls.find(([name]) => name === "launch")[2].userAgent, "Chrome/158.0.0.0");
  assert.deepEqual(f.calls.find(([name]) => name === "addCookies")[1][1].domain, ".example.test");
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
  assert.equal(f.page.listenerCount("response"), 0);
});

test("failure during navigation closes browser and removes isolated profile", async () => {
  const f = fixture({
    goto: async () => {
      throw new Error("navigation exploded with secret");
    },
  });
  await assert.rejects(run(request(), CONFIG, f.deps), /navigation exploded/);
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
  assert.equal(f.page.listenerCount("response"), 0);
});

test("missing and cross-origin navigation responses do not become success", async () => {
  for (const options of [
    { missingResponse: true },
    { finalUrl: "https://other.test/" },
    { changeUrl: "https://other.test/" },
  ]) {
    const f = fixture(options);
    await assert.rejects(
      run(request(), CONFIG, f.deps),
      /missing_navigation_response|cross_origin_navigation|navigation_changed_during_capture/,
    );
    assert.equal(f.calls.filter(([name]) => name === "close").length, 1);
  }
});

test("only root navigation responses change the captured response", async () => {
  const f = fixture({
    goto: async (page, response) => {
      page.emit("response", {
        frame: () => {
          throw new Error("service worker frame unavailable");
        },
      });
      page.emit("response", {
        frame: () => ({}),
        request: () => ({ isNavigationRequest: () => true }),
      });
      page.emit("response", {
        frame: () => f.page.mainFrame(),
        request: () => ({ isNavigationRequest: () => false }),
      });
      return response;
    },
  });
  assert.equal((await run(request(), CONFIG, f.deps)).status, 200);
});

test("root navigation during cookie capture rejects stale response evidence", async () => {
  const f = fixture({
    onEvaluate: (page, response) => {
      page.emit("response", { ...response });
    },
  });
  await assert.rejects(run(request(), CONFIG, f.deps), /navigation_changed_during_capture/);
});

test("document diagnostic, cookie count and returned records remain bounded", async () => {
  for (const options of [
    { html: 5 },
    { html: "x".repeat(65537) },
    { cookies: Array(513).fill(COOKIE) },
    { cookies: [{ ...COOKIE, partitionKey: "a" }] },
  ]) {
    const f = fixture(options);
    await assert.rejects(
      run(request(), CONFIG, f.deps),
      /invalid_document_diagnostic|too_many_cookies|partitioned_cookie_unsupported/,
    );
  }
});

test("pre-cancel starts no profile and a live cancel still closes browser", async () => {
  const controller = new AbortController();
  controller.abort();
  const unused = fixture();
  await assert.rejects(
    run(request(), CONFIG, { ...unused.deps, signal: controller.signal }),
    /cancelled/,
  );
  assert.equal(unused.calls.length, 0);
  const live = new AbortController();
  const f = fixture({
    goto: async () => {
      live.abort();
      return new Promise(() => {});
    },
  });
  await assert.rejects(run(request(), CONFIG, { ...f.deps, signal: live.signal }), /cancelled/);
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("deadline includes navigation and launches are closed when they resolve late", async () => {
  const navigation = fixture({ goto: async () => new Promise(() => {}) });
  await assert.rejects(run(request({ timeoutMs: 10 }), CONFIG, navigation.deps), /deadline/);
  assert.deepEqual(navigation.calls.slice(-2), [
    ["close"],
    ["removeProfile", "/owned/profile/unique"],
  ]);
  const late = fixture({
    launch: async (context) => {
      await sleep(15);
      return context;
    },
  });
  await assert.rejects(run(request({ timeoutMs: 5 }), CONFIG, late.deps), /deadline/);
  assert.deepEqual(late.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("launch failure and import failure remove their unused profile", async () => {
  const f = fixture({
    launch: async () => {
      throw new Error("launch failed");
    },
  });
  await assert.rejects(run(request(), CONFIG, f.deps), /launch failed/);
  assert.deepEqual(f.calls.at(-1), ["removeProfile", "/owned/profile/unique"]);
  const g = fixture();
  await assert.rejects(
    run(request(), CONFIG, {
      ...g.deps,
      chromium: async () => {
        throw new Error("import failed");
      },
    }),
    /import failed/,
  );
  assert.deepEqual(g.calls.at(-1), ["removeProfile", "/owned/profile/unique"]);
});

test("cleanup timeout is explicit and leaves parent-owned root for group teardown", async () => {
  await closeContext(undefined);
  await assert.rejects(closeContext({ close: () => new Promise(() => {}) }, 5), /cleanup_timeout/);
  await assert.rejects(
    closeContext({
      close: () => {
        throw new Error("close failed");
      },
    }),
    /close failed/,
  );
});

test("actual isolated directory is removed with the default filesystem helpers", async () => {
  const root = await mkdtemp(join(tmpdir(), "surf-driver-test-"));
  try {
    const f = fixture();
    const { makeProfile: _make, removeProfile: _remove, ...deps } = f.deps;
    await run(request(), { ...CONFIG, profileRoot: root }, deps);
    assert.deepEqual(await readdir(root), []);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

function ioFixture(input) {
  const io = new EventEmitter();
  const output = { stdout: "", stderr: "" };
  io.stdin = Readable.from([input]);
  io.stdout = {
    write: (chunk) => {
      output.stdout += chunk;
    },
  };
  io.stderr = {
    write: (chunk) => {
      output.stderr += chunk;
    },
  };
  return { io, output };
}

test("CLI emits one JSON result and removes signal listeners", async () => {
  const f = fixture();
  const { io, output } = ioFixture(JSON.stringify({ version: 1, url: URL, waitMs: 0 }));
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 0);
  assert.equal(JSON.parse(output.stdout).cookies[0].name, "session");
  assert.equal(output.stderr, "");
  assert.equal(io.listenerCount("SIGTERM"), 0);
  assert.equal(io.listenerCount("SIGINT"), 0);
});

test("CLI never prints browser errors containing secrets", async () => {
  const f = fixture({
    goto: async () => {
      throw new Error("proxy=secret cookie=secret");
    },
  });
  const { io, output } = ioFixture(JSON.stringify({ version: 1, url: URL, waitMs: 0 }));
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
  assert.equal(output.stdout, "");
  assert.equal(output.stderr, "managed_sidecar: navigation_failed\n");
  assert.equal(io.listenerCount("SIGTERM"), 0);
});

test("CLI signal cancels navigation and still closes owned browser", async () => {
  const { io, output } = ioFixture(JSON.stringify({ version: 1, url: URL, waitMs: 0 }));
  const f = fixture({
    goto: async () => {
      io.emit("SIGTERM");
      return new Promise(() => {});
    },
  });
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
  assert.equal(output.stdout, "");
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("preflight profile records native values without injecting replacements", () => {
  const plain = browserProfile();
  assert.equal(plain.webgl, null);
  assert.equal(plain.chromeRuntimeAvailable, false);
  const full = browserProfile({
    navigator: {
      webdriver: false,
      userAgent: "Chrome/159",
      platform: "MacIntel",
      language: "en-US",
      plugins: [{ name: "PDF" }],
      permissions: { query() {} },
    },
    chrome: { runtime: {} },
    document: {
      createElement: () => ({
        getContext: () => ({
          getExtension: () => ({ UNMASKED_VENDOR_WEBGL: 1, UNMASKED_RENDERER_WEBGL: 2 }),
          getParameter: (kind) => (kind === 1 ? "actual vendor" : "actual renderer"),
        }),
      }),
    },
  });
  assert.deepEqual(full, {
    webdriver: false,
    userAgent: "Chrome/159",
    platform: "MacIntel",
    language: "en-US",
    plugins: ["PDF"],
    permissionsAvailable: true,
    chromeRuntimeAvailable: true,
    webgl: { vendor: "actual vendor", renderer: "actual renderer" },
  });
  assert.equal(browserProfile({}).webdriver, null);
  assert.equal(
    browserProfile({
      document: {
        createElement() {
          throw new Error("graphics unavailable");
        },
      },
    }).webgl,
    null,
  );
});

test("abort that races an already-rejected browser operation stays handled", async () => {
  const controller = new AbortController();
  const f = fixture({
    goto: async () => {
      controller.abort();
      throw new Error("late rejection");
    },
  });
  await assert.rejects(
    run(request(), CONFIG, { ...f.deps, signal: controller.signal }),
    /cancelled/,
  );
  await sleep(0);
  assert.equal(f.calls.filter(([name]) => name === "close").length, 1);
});

test("unexpected library version fails before a browser starts", async () => {
  const f = fixture();
  await assert.rejects(
    run(request(), CONFIG, { ...f.deps, libraryVersion: () => "2.0.0" }),
    /unsupported_library_version/,
  );
  assert.equal(
    f.calls.some(([name]) => name === "launch"),
    false,
  );
  assert.equal(f.calls.at(-1)[0], "removeProfile");
});

test("cleanup failure keeps profile for parent group teardown", async () => {
  const f = fixture({
    close: async () => {
      throw new Error("close failed");
    },
  });
  await assert.rejects(run(request(), CONFIG, f.deps), /close failed/);
  assert.equal(
    f.calls.some(([name]) => name === "removeProfile"),
    false,
  );
});

test("CLI cancellation also stops a pending stdin read", async () => {
  const { io, output } = ioFixture("");
  io.stdin = new Readable({ read() {} });
  const running = cli(["--browser", "/owned/chrome"], io);
  setImmediate(() => io.emit("SIGINT"));
  assert.equal(await running, 1);
  assert.equal(io.stdin.destroyed, true);
  assert.equal(output.stdout, "");
});

test("actual Node entry rejects invalid argv without leaking input", () => {
  const result = spawnSync(
    process.execPath,
    [fileURLToPath(new globalThis.URL("./managed.mjs", import.meta.url)), "--exec", "secret"],
    { input: "secret", encoding: "utf8", timeout: 1000 },
  );
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "");
  assert.equal(result.stderr, "managed_sidecar: navigation_failed\n");
});

test("health request is a strict non-navigation protocol action", async () => {
  assert.deepEqual(parseRequest({ version: 1, action: "health" }), {
    version: 1,
    action: "health",
    timeoutMs: 30000,
  });
  assert.equal(
    (await readInput(Readable.from(['{"version":1,"action":"health","timeoutMs":50}']))).timeoutMs,
    50,
  );
  for (const value of [
    { version: 1, action: "health", url: "https://example.test/" },
    { version: 1, action: "health", cookies: [] },
    { version: 1, action: "health", proxy: "https://proxy.test" },
    { version: 2, action: "health" },
    { version: 1, action: "health", timeoutMs: 0 },
    { version: 1, action: "exec", url: "https://example.test/" },
  ])
    assert.throws(() => parseRequest(value));
});

test("health lifecycle closes its adapter without navigation or cookie reads", async () => {
  const f = fixture({ finalUrl: "about:blank" });
  const result = await health({ ...CONFIG, profileRoot: "/owned/root" }, f.deps);
  assert.equal(result.version, 1);
  assert.equal(result.health, true);
  assert.equal(result.browserVersion, "159.0.8154.112");
  assert.equal(result.identity.profileMatch, false);
  assert.equal(result.sandboxRequested, true);
  assert.equal(result.diagnostics.webdriver, false);
  assert.equal(
    f.calls.some(([name]) => name === "goto"),
    false,
  );
  assert.equal(f.calls.find(([name]) => name === "launch")[2].chromiumSandbox, true);
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("health creates a local page only when the context has none", async () => {
  const f = fixture({ finalUrl: "chrome://newtab/", noPages: true });
  assert.equal((await health({ ...CONFIG, profileRoot: "/owned/root" }, f.deps)).health, true);
  assert.equal(f.calls.filter(([name]) => name === "newPage").length, 1);
  const wrong = fixture();
  await assert.rejects(
    health({ ...CONFIG, profileRoot: "/owned/root" }, wrong.deps),
    /unexpected_startup_page/,
  );
  assert.deepEqual(wrong.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("health requires a valid owned profile and bounded startup deadline", async () => {
  assert.throws(() => health(CONFIG), /health_requires_owned_profile_root/);
  assert.throws(
    () => health({ ...CONFIG, profileRoot: "relative" }),
    /health_requires_owned_profile_root/,
  );
  assert.throws(
    () => health({ ...CONFIG, profileRoot: "/owned/root", timeoutMs: 0 }),
    /invalid_timeout/,
  );
  const f = fixture({
    finalUrl: "about:blank",
    launch: async (context) => {
      await sleep(15);
      return context;
    },
  });
  await assert.rejects(
    health({ ...CONFIG, profileRoot: "/owned/root", timeoutMs: 5 }, f.deps),
    /deadline/,
  );
  assert.deepEqual(f.calls.slice(-2), [["close"], ["removeProfile", "/owned/profile/unique"]]);
});

test("health preserves startup failure and never retries without the Chromium sandbox", async () => {
  const f = fixture({
    finalUrl: "about:blank",
    launch: async () => {
      throw new Error("sandbox unavailable");
    },
  });
  await assert.rejects(
    health({ ...CONFIG, profileRoot: "/owned/root" }, f.deps),
    /sandbox unavailable/,
  );
  assert.equal(f.calls.filter(([name]) => name === "launch").length, 1);
  assert.equal(f.calls.find(([name]) => name === "launch")[2].chromiumSandbox, true);
  assert.equal(f.calls.at(-1)[0], "removeProfile");
});

test("managed CLI accepts only a valid trusted root and rejects env/argv conflicts", () => {
  const args = ["--browser", "/owned/chrome"];
  assert.equal(hostConfig(args, {}).profileRoot, undefined);
  assert.equal(
    hostConfig(args, { TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root" }).profileRoot,
    "/owned/root",
  );
  assert.equal(
    hostConfig([...args, "--profile-root", "/owned/root"], {
      TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root",
    }).profileRoot,
    "/owned/root",
  );
  assert.throws(
    () => hostConfig(args, { TURBO_SURF_SIDECAR_PROFILE_ROOT: "relative" }),
    /invalid_profile_path/,
  );
  assert.throws(
    () =>
      hostConfig([...args, "--profile-root", "/other/root"], {
        TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root",
      }),
    /conflicting_profile_root/,
  );
  const saved = process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
  try {
    process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT = "/owned/default";
    assert.equal(hostConfig(args).profileRoot, "/owned/default");
  } finally {
    if (saved === undefined) delete process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
    else process.env.TURBO_SURF_SIDECAR_PROFILE_ROOT = saved;
  }
});

test("actual health CLI dispatch returns version diagnostics and no token envelope", async () => {
  const { io, output } = ioFixture('{"version":1,"action":"health","timeoutMs":100}');
  io.env = { TURBO_SURF_SIDECAR_PROFILE_ROOT: "/owned/root" };
  const f = fixture({ finalUrl: "about:blank" });
  assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 0);
  const result = JSON.parse(output.stdout);
  assert.equal(result.health, true);
  assert.equal(result.cookies, undefined);
  assert.equal(result.status, undefined);
  assert.equal(output.stderr, "");
  assert.equal(
    f.calls.some(([name]) => name === "goto"),
    false,
  );
});

test("health CLI rejects URL injection and missing root before any browser launch", async () => {
  for (const raw of [
    '{"version":1,"action":"health","url":"https://example.test/"}',
    '{"version":1,"action":"health"}',
  ]) {
    const { io, output } = ioFixture(raw);
    io.env = {};
    const f = fixture({ finalUrl: "about:blank" });
    assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
    assert.equal(f.calls.length, 0);
    assert.equal(output.stdout, "");
  }
});

test("exact installed v-prefix is supported and raw package metadata stays visible", async () => {
  const startup = fixture({ finalUrl: "about:blank" });
  const deps = { ...startup.deps, libraryVersion: () => "v1.59.4" };
  const ready = await health({ ...CONFIG, profileRoot: "/owned/root" }, deps);
  assert.equal(ready.packageVersion, "v1.59.4");
  const canonical = fixture({ finalUrl: "about:blank" });
  assert.equal(
    (await health({ ...CONFIG, profileRoot: "/owned/root" }, canonical.deps)).packageVersion,
    "1.59.4",
  );
  const navigation = fixture();
  const result = await run(request(), CONFIG, {
    ...navigation.deps,
    libraryVersion: () => "v1.59.4",
  });
  assert.equal(result.evidence.hardening.version, "1.59.4");
  assert.equal(result.evidence.hardening.packageVersion, "v1.59.4");
});

test("package guard does not accept a range, prerelease, duplicate prefix or whitespace", async () => {
  for (const version of [
    "vv1.59.4",
    "1.59.4-beta",
    "v1.59.4-beta",
    "1.59.40",
    "1.59.5",
    "1.60.0",
    " 1.59.4",
    "1.59.4\n",
    "V1.59.4",
    null,
  ]) {
    const f = fixture({ finalUrl: "about:blank" });
    await assert.rejects(
      health(
        { ...CONFIG, profileRoot: "/owned/root" },
        { ...f.deps, libraryVersion: () => version },
      ),
      /unsupported_library_version/,
    );
    assert.equal(
      f.calls.some(([name]) => name === "launch"),
      false,
    );
    assert.equal(f.calls.at(-1)[0], "removeProfile");
  }
});

test("explicit proxy launch options subtract Chromium's implicit loopback bypass", async () => {
  const url = "http://127.0.0.1:4173/local-proof";
  const f = fixture({ finalUrl: url, cookies: [] });
  const result = await run(
    request({ url, proxy: "http://name:password@127.0.0.1:8888" }),
    CONFIG,
    f.deps,
  );
  assert.equal(result.finalUrl, url);
  assert.deepEqual(f.calls.find(([name]) => name === "launch")[2].proxy, {
    server: "http://127.0.0.1:8888",
    bypass: "<-loopback>",
    username: "name",
    password: "password",
  });
  const direct = fixture();
  await run(request(), CONFIG, direct.deps);
  assert.equal(direct.calls.find(([name]) => name === "launch")[2].proxy, undefined);
});

test("SOCKS browser endpoint normalization preserves modes and maps only the 5h alias", () => {
  for (const scheme of ["socks4", "socks5", "socks5h"]) {
    const canonical = scheme === "socks5h" ? "socks5" : scheme;
    assert.deepEqual(proxyOptions(`${scheme}://127.0.0.1:1080`), {
      server: `${canonical}://127.0.0.1:1080`,
      bypass: "<-loopback>",
    });
    assert.deepEqual(proxyOptions(`${scheme}://proxy.example.test`), {
      server: `${canonical}://proxy.example.test`,
      bypass: "<-loopback>",
    });
    assert.deepEqual(proxyOptions(`${scheme}://[::1]:1080`), {
      server: `${canonical}://[::1]:1080`,
      bypass: "<-loopback>",
    });
  }
  assert.deepEqual(proxyOptions("SOCKS5H://127.0.0.1:1080/"), {
    server: "socks5://127.0.0.1:1080",
    bypass: "<-loopback>",
  });
});

test("all raw SOCKS userinfo forms fail instead of silently dropping authentication", () => {
  for (const scheme of ["socks4", "socks5", "socks5h"]) {
    for (const auth of ["user:secret", "user", ":secret", "", ":", "%75ser:secret", "%00"]) {
      assert.throws(
        () => proxyOptions(`${scheme}://${auth}@proxy.example.test:1080`),
        /unsupported_socks_auth/,
      );
    }
  }
  assert.deepEqual(proxyOptions("http://user:p%3Ass@proxy.example.test:3128"), {
    server: "http://proxy.example.test:3128",
    bypass: "<-loopback>",
    username: "user",
    password: "p:ss",
  });
  assert.deepEqual(proxyOptions("https://proxy.example.test:443"), {
    server: "https://proxy.example.test",
    bypass: "<-loopback>",
  });
});

test("unsupported SOCKS variants and malformed endpoints reject without direct fallback", () => {
  for (const value of [
    "socks4a://proxy.example.test:1080",
    "socks://proxy.example.test:1080",
    "socks5://proxy.example.test:0/path",
    "socks5://proxy.example.test/?x",
    "socks5://proxy.example.test/#x",
    "socks5://",
    "socks5://host:65536",
    "socks5://proxy.example.test/child",
    " socks5://proxy.example.test",
    "socks5://proxy.example.test ",
    "http://proxy.example.test\\path",
  ]) {
    assert.throws(() => proxyOptions(value), /invalid_proxy/);
  }
});

test("SOCKS4 rejects literal IPv6 targets before any browser work but keeps local IPv4 DNS", () => {
  assert.throws(
    () => request({ url: "http://[::1]/", proxy: "socks4://127.0.0.1:1080" }),
    /unsupported_socks4_ipv6_target/,
  );
  assert.equal(
    request({ url: "http://127.0.0.1/", proxy: "socks4://127.0.0.1:1080" }).proxy.server,
    "socks4://127.0.0.1:1080",
  );
  assert.equal(
    request({ url: "http://localhost/", proxy: "socks4://127.0.0.1:1080" }).proxy.server,
    "socks4://127.0.0.1:1080",
  );
  assert.equal(
    request({ url: "http://[::1]/", proxy: "socks5h://127.0.0.1:1080" }).proxy.server,
    "socks5://127.0.0.1:1080",
  );
});

test("SOCKS5 alias reaches browser launch as canonical remote-DNS protocol", async () => {
  const url = "http://owned-random.invalid/proof";
  const f = fixture({ finalUrl: url, cookies: [] });
  await run(request({ url, proxy: "socks5h://127.0.0.1:1080" }), CONFIG, f.deps);
  assert.deepEqual(f.calls.find(([name]) => name === "launch")[2].proxy, {
    server: "socks5://127.0.0.1:1080",
    bypass: "<-loopback>",
  });
});

test("SOCKS validation errors reach CLI failure before profile or browser creation", async () => {
  for (const patch of [
    { proxy: "socks5h://@proxy.example.test:1080" },
    { url: "http://[::1]/", proxy: "socks4://127.0.0.1:1080" },
  ]) {
    const { io, output } = ioFixture(JSON.stringify({ version: 1, url: URL, ...patch }));
    const f = fixture();
    assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
    assert.equal(f.calls.length, 0);
    assert.equal(output.stdout, "");
    assert.equal(output.stderr, "managed_sidecar: navigation_failed\n");
  }
});

test("SOCKS proxy hosts use native-compatible special-host canonicalization without losing ports", () => {
  for (const scheme of ["socks4", "socks5", "socks5h"]) {
    const canonical = scheme === "socks5h" ? "socks5" : scheme;
    assert.equal(
      proxyOptions(`${scheme}://%65xample.test:80`).server,
      `${canonical}://example.test:80`,
    );
    assert.equal(
      proxyOptions(`${scheme}://täst.example:80`).server,
      `${canonical}://xn--tst-qla.example:80`,
    );
    assert.equal(
      proxyOptions(`${scheme}://PROXY.EXAMPLE:1080`).server,
      `${canonical}://proxy.example:1080`,
    );
    assert.equal(proxyOptions(`${scheme}://[0:0::1]:80`).server, `${canonical}://[::1]:80`);
  }
});

test("invalid opaque SOCKS proxy hosts reject before any profile or browser is created", async () => {
  for (const host of ["%40host", "%2fhost", "%23host", "%3fhost", "%00host"]) {
    const proxy = `socks5h://${host}:1080`;
    assert.throws(() => proxyOptions(proxy), /invalid_proxy/);
    const { io, output } = ioFixture(JSON.stringify({ version: 1, url: URL, proxy }));
    const f = fixture();
    assert.equal(await cli(["--browser", "/owned/chrome"], io, f.deps), 1);
    assert.equal(f.calls.length, 0);
    assert.equal(output.stdout, "");
  }
});

// Pure-JS unit coverage of the ESM loader hooks: runs without the native addon.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { redirectTarget, resolveHook } from "./loader-hooks.mjs";

const shim = new URL("./index.mjs", import.meta.url).href;

function scratch() {
  const dir = mkdtempSync(join(tmpdir(), "surf-loader-hooks-"));
  return { dir, cleanup: () => rmSync(dir, { recursive: true, force: true }) };
}

test("redirectTarget maps every shim alias and returns null otherwise", () => {
  assert.equal(redirectTarget("@playwright/test"), shim);
  assert.equal(redirectTarget("playwright"), shim);
  assert.equal(redirectTarget("playwright-core"), shim);
  assert.equal(redirectTarget("some-other-package"), null);
});

test("resolveHook short-circuits @playwright/test and falls through on others", () => {
  let calledWith = null;
  const nextResolve = (specifier, context) => {
    calledWith = { specifier, context };
    return { url: "file:///fallthrough", shortCircuit: true };
  };
  const redirected = resolveHook("@playwright/test", { parentURL: undefined }, nextResolve);
  assert.equal(redirected.url, shim);
  assert.equal(redirected.shortCircuit, true);
  assert.equal(calledWith, null, "no fall-through for recognised aliases");

  const passed = resolveHook("node:fs", { parentURL: undefined }, nextResolve);
  assert.equal(passed.url, "file:///fallthrough");
  assert.equal(calledWith.specifier, "node:fs");
});

test("resolveHook redirects node:test to the attempt-test stub under TURBO_PW_ATTEMPT_WORKER=1", () => {
  const prior = process.env.TURBO_PW_ATTEMPT_WORKER;
  process.env.TURBO_PW_ATTEMPT_WORKER = "1";
  try {
    const redirected = resolveHook("node:test", { parentURL: undefined }, () => {
      throw new Error("next must not be called");
    });
    assert.ok(redirected.url.endsWith("/attempt-test-stub.mjs"));
    assert.equal(redirected.shortCircuit, true);
  } finally {
    if (prior === undefined) delete process.env.TURBO_PW_ATTEMPT_WORKER;
    else process.env.TURBO_PW_ATTEMPT_WORKER = prior;
  }
});

test("resolveHook rewrites missing .ts/.tsx siblings of .js imports", () => {
  const { dir, cleanup } = scratch();
  try {
    const parent = pathToFileURL(join(dir, "parent.mjs")).href;
    writeFileSync(join(dir, "real.ts"), "export const ok = true;\n");
    const resolved = resolveHook("./real.js", { parentURL: parent }, () => {
      throw new Error("next must not be called");
    });
    assert.ok(resolved.url.endsWith("/real.ts"));
    assert.equal(resolved.shortCircuit, true);
  } finally {
    cleanup();
  }
});

test("resolveHook finds an extensionless specifier resolving to a .ts module", () => {
  const { dir, cleanup } = scratch();
  try {
    const parent = pathToFileURL(join(dir, "parent.mjs")).href;
    writeFileSync(join(dir, "helper.ts"), "export const h = 1;\n");
    const resolved = resolveHook("./helper", { parentURL: parent }, () => {
      throw new Error("next must not be called");
    });
    assert.ok(resolved.url.endsWith("/helper.ts"));
    assert.equal(resolved.shortCircuit, true);
  } finally {
    cleanup();
  }
});

test("resolveHook finds /index.ts for directory-style imports", () => {
  const { dir, cleanup } = scratch();
  try {
    const parent = pathToFileURL(join(dir, "parent.mjs")).href;
    mkdirSync(join(dir, "pkg"));
    writeFileSync(join(dir, "pkg", "index.ts"), "export const p = 1;\n");
    const resolved = resolveHook("./pkg", { parentURL: parent }, () => {
      throw new Error("next must not be called");
    });
    assert.ok(resolved.url.endsWith("/pkg/index.ts"));
    assert.equal(resolved.shortCircuit, true);
  } finally {
    cleanup();
  }
});

test("resolveHook falls through for bare specifiers and for non-file parent URLs", () => {
  let called = 0;
  const next = (specifier) => {
    called++;
    return { url: `http://node/${specifier}`, shortCircuit: true };
  };
  const bare = resolveHook("lodash", { parentURL: "file:///somewhere.mjs" }, next);
  assert.equal(bare.url, "http://node/lodash");
  const httpParent = resolveHook("./x.js", { parentURL: "http://elsewhere/x.mjs" }, next);
  assert.equal(httpParent.url, "http://node/./x.js");
  assert.equal(called, 2);
});

test("resolveHook leaves files that already exist to the default resolver", () => {
  const { dir, cleanup } = scratch();
  try {
    const parent = pathToFileURL(join(dir, "parent.mjs")).href;
    writeFileSync(join(dir, "present.js"), "export const x = 1;\n");
    let fellThrough = false;
    const next = (specifier) => {
      fellThrough = true;
      return { url: `file://${join(dir, specifier.slice(2))}`, shortCircuit: true };
    };
    const resolved = resolveHook("./present.js", { parentURL: parent }, next);
    assert.ok(fellThrough, "existing files fall through to the default resolver");
    assert.ok(resolved.url.endsWith("/present.js"));
  } finally {
    cleanup();
  }
});

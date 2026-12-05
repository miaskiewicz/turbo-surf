import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { diffParity, NOJS_KINDS, RENDER_KINDS } from "./identity-diff.mjs";

const read = (file) => JSON.parse(readFileSync(new URL(`fixtures/${file}`, import.meta.url)));
const receipt = read("chrome-identity-156-os-refresh.json");
const original = read(receipt.historical.fixture);
const control = read(receipt.control.fixture);
const corroboration = read(receipt.corroboration.fixture);
const fixture = read(receipt.updatedFixture.fixture);
const binaryProvenance = read(receipt.control.binaryProvenance.fixture);
const at = (object, pointer) =>
  pointer
    .slice(1)
    .split("/")
    .reduce((value, key) => value[key], object);
const hash = (file) =>
  createHash("sha256")
    .update(readFileSync(new URL(`fixtures/${file}`, import.meta.url)))
    .digest("hex");

const asNative = (chrome) => ({
  ...structuredClone(chrome),
  subject: "turbo-surf",
  requests: [
    ["nojs", NOJS_KINDS],
    ["render", RENDER_KINDS],
  ].flatMap(([tier, kinds]) =>
    chrome.requests
      .filter((request) => kinds.includes(request.kind))
      .map((request) => ({ ...structuredClone(request), tier })),
  ),
});

test("Environment refresh retains both full source captures and truthful distribution provenance", () => {
  for (const source of [
    receipt.historical,
    receipt.control,
    receipt.corroboration,
    receipt.updatedFixture,
    receipt.control.binaryProvenance,
  ])
    assert.equal(hash(source.fixture), source.sha256);
  assert.equal(receipt.kind, "composite-environment-refresh");
  assert.deepEqual(fixture.provenance, {
    kind: receipt.kind,
    details: "chrome-identity-156-os-refresh.json",
  });
  assert.equal(receipt.historical.browserDistribution, "Google Chrome (branded)");
  assert.equal(receipt.control.browserDistribution, "Google Chrome (branded)");
  assert.equal(
    original.js.userAgentData.brands.some((brand) => brand.brand === "Google Chrome"),
    true,
  );
  assert.equal(
    control.js.userAgentData.brands.some((brand) => brand.brand === "Google Chrome"),
    true,
  );
  assert.equal(original.browser.executableSha256, control.browser.executableSha256);
  assert.equal(
    control.browser.executableSha256,
    "3f0acaf1e585195596d73ffa1824baa72c3c3ac115b5cfc43d789030a3f23d93",
  );
  assert.equal(binaryProvenance.executableSha256, original.browser.executableSha256);
  assert.notEqual(binaryProvenance.bundleSha256, original.browser.bundleSha256);
  assert.equal(binaryProvenance.expectedFrozenBundleSha256, original.browser.bundleSha256);
  assert.equal(binaryProvenance.signature.verified, true);
  assert.equal(binaryProvenance.signature.teamIdentifier, "EQHXZ8M8AV");
  assert.equal(receipt.control.binaryProvenance.executableExactHistoricalMatch, true);
  assert.equal(receipt.control.binaryProvenance.bundleExactHistoricalMatch, false);
  assert.equal(original.browser.product, control.browser.product);
  assert.equal(original.browser.v8, control.browser.v8);
  assert.equal(original.browser.revision, control.browser.revision);
  assert.equal(control.collectedAt, receipt.control.collectedAt);
  assert.deepEqual(control.environment, receipt.control.environment);
  assert.deepEqual(control.missing, []);
  assert.deepEqual(control.errors, []);
  assert.deepEqual(control.pageErrors, []);
  assert.equal(receipt.corroboration.browserDistribution, "Google Chrome (branded)");
  assert.equal(corroboration.browser.product, "Chrome/158.0.8127.107");
  assert.equal(
    corroboration.browser.executableSha256,
    receipt.corroboration.browser.executableSha256,
  );
  assert.equal(
    corroboration.js.userAgentData.brands.some((brand) => brand.brand === "Google Chrome"),
    true,
  );
  assert.deepEqual(corroboration.environment, control.environment);
  assert.deepEqual(corroboration.missing, []);
  assert.deepEqual(corroboration.errors, []);
  assert.deepEqual(corroboration.pageErrors, []);
});

test("exactly eight environment fields come from the new control; all other historical values remain", () => {
  assert.equal(receipt.fields.length, 8);
  const expected = structuredClone(original);
  const kinds = [];
  const themes = [];
  const scalarPaths = [];
  for (const field of receipt.fields) {
    assert.equal(at(original, field.pointer), field.from);
    assert.equal(at(control, field.sourcePointer), field.to);
    assert.equal(at(corroboration, field.corroborationPointer), field.to);
    assert.equal(at(fixture, field.pointer), field.to);
    const path = field.pointer.slice(1).split("/");
    const key = path.pop();
    const parent = path.reduce((value, part) => value[part], expected);
    parent[key] = field.to;
    if (path[0] === "requests") {
      const target = fixture.requests[path[1]];
      const source = control.requests[field.sourcePointer.split("/")[2]];
      assert.equal(target.kind, source.kind);
      assert.equal(target.origin, "C");
      assert.equal(source.origin, "C");
      const name = target.headers[path[3]][0];
      const allowed = {
        "sec-ch-ua-platform-version": '"27.3.0"',
        "sec-ch-prefers-color-scheme": "dark",
      };
      assert.equal(field.to, allowed[name]);
      if (name === "sec-ch-ua-platform-version") kinds.push(target.kind);
      else themes.push(target.kind);
    } else {
      assert.equal(field.to, "27.3.0");
      scalarPaths.push(field.pointer);
    }
  }
  assert.deepEqual(kinds.toSorted(), ["ch-next", "ch-sub", "favicon"]);
  assert.deepEqual(themes.toSorted(), ["ch-next", "ch-sub", "favicon"]);
  assert.deepEqual(scalarPaths.toSorted(), [
    "/environment/osRelease",
    "/js/userAgentData/high/platformVersion",
  ]);
  expected.provenance = fixture.provenance;
  assert.deepEqual(fixture, expected);
  assert.deepEqual(fixture.browser, original.browser);
  assert.deepEqual(fixture.connections, original.connections);
  assert.equal(fixture.collectedAt, original.collectedAt);
});

test("current OS now matches while wrong, malformed or missing Surf OS stays a tell", () => {
  assert.deepEqual(diffParity(fixture, asNative(fixture)).deltas, []);
  for (const value of ["27.2.0", "27.4.0", "bad-version", undefined]) {
    const native = asNative(fixture);
    native.js.userAgentData.high.platformVersion = value;
    for (const [tier, kind] of [
      ["nojs", "ch-next"],
      ["render", "ch-sub"],
    ]) {
      const request = native.requests.find((item) => item.tier === tier && item.kind === kind);
      const header = request.headers.find(([name]) => name === "sec-ch-ua-platform-version");
      header[1] = JSON.stringify(value);
    }
    const osRows = diffParity(fixture, native).deltas.filter(
      (delta) =>
        delta.path === "userAgentData.high.platformVersion" ||
        delta.header === "sec-ch-ua-platform-version",
    );
    assert.equal(osRows.length, 3);
    assert.ok(osRows.every((delta) => delta.class === "tell"));
  }
  const native = asNative(fixture);
  native.js.navigator.vendor = "Wrong vendor";
  const vendor = diffParity(fixture, native).deltas.find(
    (delta) => delta.path === "navigator.vendor",
  );
  assert.equal(vendor.class, "tell");
});

test("incorrect, malformed or missing Surf theme values remain tells", () => {
  for (const value of ["light", "bad-theme", undefined]) {
    const native = asNative(fixture);
    for (const request of native.requests) {
      for (const header of request.headers) {
        if (header[0] === "sec-ch-prefers-color-scheme") header[1] = value;
      }
    }
    const rows = diffParity(fixture, native).deltas.filter(
      (delta) => delta.header === "sec-ch-prefers-color-scheme",
    );
    assert.equal(rows.length, 3);
    assert.ok(rows.every((delta) => delta.class === "tell"));
  }
});

import assert from "node:assert/strict";
import test from "node:test";
import {
  configurePageMedia,
  screenshotMediaOptions,
  validateMediaOptions,
} from "./screenshot-media.mjs";

test("media options validate all native enums and host resets before admission", () => {
  for (const options of [
    {},
    { colorScheme: "light" },
    { colorScheme: "dark" },
    { colorScheme: "no-preference" },
    { forcedColors: "active" },
    { forcedColors: "none" },
    { reducedMotion: "reduce" },
    { reducedMotion: "no-preference" },
    { forcedColors: null, colorScheme: null },
    { forcedColors: undefined },
  ])
    assert.equal(validateMediaOptions(options), options);
  for (const options of [null, undefined, false, "", 1, []])
    assert.throws(() => validateMediaOptions(options), /media options must be an object/);
  for (const key of ["forcedColors", "colorScheme", "reducedMotion"])
    for (const value of [false, true, 0, "unknown", {}, []])
      assert.throws(() => validateMediaOptions({ [key]: value }), new RegExp(`Invalid ${key}`));
});

test("page overrides, null host reset and context inheritance stay distinct", () => {
  const context = { _colorScheme: "dark", _forcedColors: "none" };
  assert.deepEqual(screenshotMediaOptions(context), { colorScheme: "dark", forcedColors: "none" });
  assert.deepEqual(
    screenshotMediaOptions(context, { forcedColors: "active", colorScheme: "light" }),
    { colorScheme: "light", forcedColors: "active" },
  );
  assert.deepEqual(screenshotMediaOptions(context, { forcedColors: null, colorScheme: null }), {
    colorScheme: null,
    forcedColors: null,
  });
  assert.deepEqual(screenshotMediaOptions(context, { forcedColors: undefined }), {
    colorScheme: "dark",
    forcedColors: "none",
  });
  assert.deepEqual(screenshotMediaOptions({ _colorScheme: null, _forcedColors: null }), {
    colorScheme: null,
    forcedColors: null,
  });
  assert.deepEqual(context, { _colorScheme: "dark", _forcedColors: "none" });
});

test("page media commits only after native admission and rolls back on host failure", () => {
  const previous = { forcedColors: "none", reducedMotion: "reduce" };
  let reads = 0;
  const page = {
    _media: previous,
    _configureNative() {
      reads++;
      assert.equal(this._media.forcedColors, "active");
    },
  };
  configurePageMedia(page, { forcedColors: "active" });
  assert.deepEqual(page._media, { forcedColors: "active", reducedMotion: "reduce" });
  assert.equal(reads, 1);
  const admitted = page._media;
  assert.throws(() => configurePageMedia(page, { forcedColors: true }), /Invalid forcedColors/);
  assert.equal(page._media, admitted);
  page._configureNative = () => {
    throw new Error("native admission rejected");
  };
  assert.throws(
    () => configurePageMedia(page, { forcedColors: "none" }),
    /native admission rejected/,
  );
  assert.equal(page._media, admitted);
  const fresh = { _configureNative() {} };
  configurePageMedia(fresh, { forcedColors: "active" });
  assert.deepEqual(fresh._media, { forcedColors: "active" });
});

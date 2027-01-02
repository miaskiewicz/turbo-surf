// Pure-JS unit coverage of artifact-options rejects: runs without the native addon.
import assert from "node:assert/strict";
import test from "node:test";
import { validateArtifactOptions } from "./artifact-options.mjs";

test("validateArtifactOptions accepts empty/undefined inputs and off modes", () => {
  validateArtifactOptions();
  validateArtifactOptions({});
  validateArtifactOptions({ trace: "off", video: "off" });
  validateArtifactOptions({ trace: { mode: "off" }, video: { mode: "off" } });
});

test("validateArtifactOptions rejects recordVideo and active trace/video modes", () => {
  assert.throws(
    () => validateArtifactOptions({ recordVideo: { dir: "/tmp" } }),
    /recordVideo unavailable/,
  );
  assert.throws(() => validateArtifactOptions({ trace: "on" }), /trace unavailable.*"off"/);
  assert.throws(
    () => validateArtifactOptions({ trace: { mode: "retain-on-failure" } }),
    /trace unavailable.*"off"/,
  );
  assert.throws(() => validateArtifactOptions({ video: "on" }), /video unavailable.*"off"/);
  assert.throws(
    () => validateArtifactOptions({ video: { mode: "retain-on-failure" } }),
    /video unavailable.*"off"/,
  );
});

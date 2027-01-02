import assert from "node:assert/strict";
import test from "node:test";
import {
  FORCED_BUTTON,
  assertForcedButton,
  requireMediaAddon,
} from "./forced-colors-0811-fixtures.mjs";
const native = requireMediaAddon();

test("native capture, SVG and prepared scenes share typed none-active-none media", () => {
  const svg = [];
  for (const state of ["none", "active", "none"]) {
    const options = JSON.stringify({ forcedColors: state, colorScheme: "light" });
    assertForcedButton(
      native.screenshotCapture(FORCED_BUTTON, "", {}, 120, 60, options),
      state === "active",
    );
    svg.push(native.screenshotCaptureSvg(FORCED_BUTTON, "", {}, 120, 60, options));
    const scene = new native.ScreenshotScene(FORCED_BUTTON, "", {}, 120, 60, options);
    try {
      assertForcedButton(scene.png(), state === "active");
      assert.equal(scene.svg(), svg.at(-1));
      assertForcedButton(scene.png(), state === "active");
    } finally {
      scene.close();
    }
    assert.equal(scene.closed, true);
    assert.throws(() => scene.png(), /closed/);
  }
  assert.notEqual(svg[0], svg[1]);
  assert.equal(svg[0], svg[2]);
});

test("all legacy static entry points retain source-aware media admission", () => {
  const html =
    "<style>html,body{margin:0;background:white}button{border:0;background:white;width:100px;height:36px}@media print and (forced-colors:active){button{border:1px solid black}}</style><button></button>";
  for (const png of [
    native.screenshot(html, 120, 60),
    native.screenshotWithCss(html, "", 120, 60),
    native.screenshotWithAssets(html, "", {}, 120, 60, false),
  ])
    assertForcedButton(png, false);
  for (const svg of [
    native.screenshotSvg(html, 120, 60),
    native.screenshotSvgWithCss(html, "", 120, 60),
    native.screenshotSvgWithAssets(html, "", {}, 120, 60, false),
  ])
    assert.match(svg, /<svg/);
});

test("capture, resource planner and scene reject invalid media before drawing", () => {
  for (const options of [
    { forcedColors: "invalid" },
    { forcedColors: false },
    { colorScheme: "invalid" },
    { colorScheme: true },
  ]) {
    const json = JSON.stringify(options);
    assert.throws(
      () => native.screenshotCapture(FORCED_BUTTON, "", {}, 120, 60, json),
      /forcedColors|colorScheme|variant|screenshot options/,
    );
    assert.throws(
      () => native.screenshotCaptureResources(FORCED_BUTTON, "", 120, 60, "{}", json),
      /forcedColors|colorScheme|variant|screenshot options/,
    );
    assert.throws(
      () => new native.ScreenshotScene(FORCED_BUTTON, "", {}, 120, 60, json),
      /forcedColors|colorScheme|variant|screenshot options/,
    );
  }
});

test("native resource planning uses the same active branch as pixel capture", () => {
  const html =
    "<style>div{width:20px;height:20px;background-image:url(none.png)}@media(forced-colors:active){div{background-image:url(active.png)}}</style><div></div>";
  const metadata = JSON.stringify({
    "active.png": { width: 1, height: 1 },
    "none.png": { width: 1, height: 1 },
  });
  for (const state of ["none", "active"]) {
    const plan = JSON.parse(
      native.screenshotCaptureResources(
        html,
        "",
        120,
        60,
        metadata,
        JSON.stringify({ forcedColors: state }),
      ),
    );
    assert.deepEqual(plan.pixelUrls, [state + ".png"]);
  }
});

test("guest matchMedia replacement cannot change host forced-colors CSS or captured pixels", async () => {
  const request = native.requestStateNew();
  native.requestStateConfigure(
    request,
    JSON.stringify({ forcedColors: "active", colorScheme: "light" }),
  );
  let session;
  try {
    session = await native.liveOpen(
      FORCED_BUTTON,
      "https://media.test/",
      undefined,
      undefined,
      request,
    );
    const observed = JSON.parse(
      native.liveReadSnapshot(
        session,
        "window.matchMedia=()=>({matches:false});return [matchMedia('(forced-colors:active)').matches,getComputedStyle(document.querySelector('button')).borderLeftWidth]",
      ),
    );
    assert.deepEqual(observed.value, [false, "1px"]);
    assertForcedButton(
      native.screenshotCapture(
        observed.html,
        "",
        {},
        120,
        60,
        JSON.stringify({ forcedColors: "active", colorScheme: "light" }),
      ),
      true,
    );
  } finally {
    if (session !== undefined) native.liveClose(session);
    native.requestStateClose(request);
  }
});

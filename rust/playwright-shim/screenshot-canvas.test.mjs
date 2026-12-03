import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";
import { newPage } from "./index.mjs";
import { pngPixels } from "../../harness/hotpath/png-pixels.mjs";
import { captureCanvasSnapshot } from "./screenshot-canvas.mjs";

const native = createRequire(import.meta.url)("../crates/turbo-surf-napi/index.js");

const options = { images: false, externalCss: false };
const html =
  "<style>html,body{margin:0;background:blue}canvas{display:block}</style><canvas width=2 height=1></canvas>";
const rgb = (png, x, y = 0) => pngPixels(png).pixel(x, y).slice(0, 3);

test("canvas restore rejects mismatched records before changing any existing pixels", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(html);
    await page.evaluate(() => {
      const context = document.querySelector("canvas").getContext("2d");
      context.fillStyle = "red";
      context.fillRect(0, 0, 2, 1);
    });
    for (const [argument, message] of [
      [null, "owned JSON snapshot"],
      ["null", "indexed snapshot map"],
      ["[]", "indexed snapshot map"],
      ["1", "indexed snapshot map"],
      ['{"0":42}', "does not match"],
      ['{"0":"[]","1":"[]"}', "does not match"],
    ]) {
      await assert.rejects(
        native.liveReadEngineAsync(
          page._session,
          `return __tsNs.restoreScreenshotCanvases(${JSON.stringify(argument)});`,
        ),
        new RegExp(message),
      );
      assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
    }
    assert.equal(
      JSON.parse(
        await native.liveReadEngineAsync(
          page._session,
          'return __tsNs.restoreScreenshotCanvases("{}");',
        ),
      ),
      true,
    );
    assert.deepEqual(rgb(await page.screenshot(options), 1), [255, 0, 0]);
  } finally {
    await page.close();
  }
});

test("canvas snapshots preserve real pixels across captures, readbacks and subsequent partial frames", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(html);
    await page.evaluate(() => {
      const ctx = document.querySelector("canvas").getContext("2d");
      ctx.putImageData(
        new ImageData(new Uint8ClampedArray([255, 0, 0, 255, 255, 0, 0, 255]), 2),
        0,
        0,
      );
    });
    const first = await page.screenshot(options);
    assert.deepEqual(rgb(first, 0), [255, 0, 0]);
    assert.deepEqual(rgb(first, 1), [255, 0, 0]);
    assert.ok((await page.screenshot(options)).equals(first));
    assert.equal(page._screenshotSceneStats.preparations, 1);
    const original = page._screenshotScene.scene;
    await page.evaluate(() => {
      const ctx = document.querySelector("canvas").getContext("2d");
      ctx.getImageData(0, 0, 2, 1);
      ctx.putImageData(new ImageData(new Uint8ClampedArray([0, 255, 0, 255]), 1), 1, 0);
    });
    assert.ok(original.png().equals(first), "prepared scene retains owned pixels");
    const changed = await page.screenshot(options);
    assert.deepEqual(rgb(changed, 0), [255, 0, 0]);
    assert.deepEqual(rgb(changed, 1), [0, 255, 0]);
    assert.equal(page._screenshotSceneStats.preparations, 2);
    assert.equal(original.closed, true);
    await page.evaluate(() => {
      const canvas = document.querySelector("canvas");
      canvas.getContext("2d").putImageData(new ImageData(1, 1), 0, 0);
    });
    assert.deepEqual(rgb(await page.screenshot(options), 0), [0, 0, 255]);
    await page.evaluate(() => {
      const canvas = document.querySelector("canvas");
      const width = canvas.width;
      canvas.width = width;
    });
    assert.deepEqual(
      rgb(await page.screenshot(options), 1),
      [0, 0, 255],
      "bitmap resize clears prior uploads",
    );
  } finally {
    await page.close();
  }
});

test("native canvas indexes exclude template content and use captured DOM query intrinsics", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(
      html.replace("<canvas", "<template><canvas width=2 height=1></canvas></template><canvas"),
    );
    await page.evaluate(() => {
      const canvas = document.querySelector("canvas");
      canvas
        .getContext("2d")
        .putImageData(new ImageData(new Uint8ClampedArray([0, 255, 0, 255]), 1), 0, 0);
      Document.prototype.querySelectorAll = () => [];
      canvas.getContext = () => ({ _ops: [] });
    });
    const pixels = await page.screenshot(options);
    assert.deepEqual(rgb(pixels, 0), [0, 255, 0]);
    assert.deepEqual(rgb(pixels, 1), [0, 0, 255]);
  } finally {
    await page.close();
  }
});

test("static pages do not create a runtime merely to capture blank canvases", async () => {
  assert.deepEqual(await captureCanvasSnapshot({ _session: null, _html: html }, {}), {
    html,
    canvasOps: {},
  });
});

test("atomic actor snapshots pair HTML and canvas state without pumping timers", async () => {
  const page = newPage();
  try {
    await page.setContent(html);
    await page.evaluate(() => {
      window.snapshotTimer = false;
    });
    const snapshot = JSON.parse(
      await native.liveReadSnapshotAsync(
        page._session,
        `
      document.querySelector('canvas').setAttribute('data-epoch', 'captured');
      setTimeout(() => { globalThis.snapshotTimer = true; }, 0);
      return { timer: globalThis.snapshotTimer, epoch: document.querySelector('canvas').getAttribute('data-epoch') };
    `,
      ),
    );
    assert.equal(snapshot.value.timer, false);
    assert.equal(snapshot.value.epoch, "captured");
    assert.ok(snapshot.html.includes('data-epoch="captured"'));
    await page.evaluate(() => 0);
    assert.equal(await page.evaluate(() => window.snapshotTimer), true);
  } finally {
    await page.close();
  }
});

test("canvas capture ignores guest JSON hooks and poisoned public diagnostic aliases", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(html);
    await page.evaluate(() => {
      const ctx = document.querySelector("canvas").getContext("2d");
      ctx.putImageData(new ImageData(new Uint8ClampedArray([255, 0, 0, 255]), 1), 0, 0);
    });
    await native.liveReadEngineAsync(
      page._session,
      `
      Array.prototype.toJSON = function() { document.querySelector('canvas').remove(); return []; };
      Object.prototype.toJSON = function() { return {}; };
      return null;
    `,
    );
    assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
    const encoded = JSON.parse(
      await native.liveReadEngineAsync(
        page._session,
        "return document.querySelector('canvas').toDataURL('image/png');",
      ),
    );
    assert.deepEqual(rgb(Buffer.from(encoded.split(",")[1], "base64"), 0), [255, 0, 0]);
    assert.equal(
      JSON.parse(
        await native.liveReadEngineAsync(
          page._session,
          "const image = document.querySelector('canvas').getContext('2d').getImageData(0,0,1,1); return image instanceof ImageData && image.data[0];",
        ),
      ),
      255,
    );

    await native.liveReadEngineAsync(
      page._session,
      `
      window.accessorCalls = 0;
      const canvas = document.querySelector("canvas"), ctx = canvas.getContext("2d");
      Object.defineProperty(canvas, "__ctx2d", { configurable: true, get() { window.accessorCalls++; return null; } });
      Object.defineProperty(canvas, "width", { configurable: true, get() { window.accessorCalls++; return 0; } });
      Object.defineProperty(canvas, "height", { configurable: true, get() { window.accessorCalls++; return 0; } });
      Object.defineProperty(ctx, "canvas", { configurable: true, get() { window.accessorCalls++; return null; } });
      Object.defineProperty(ctx, "_ops", {
        configurable: true,
        get() {
          window.accessorCalls++;
          return [];
        },
      });
      return null;
    `,
    );
    assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
    assert.equal(
      JSON.parse(
        await native.liveReadEngineAsync(page._session, "return globalThis.accessorCalls;"),
      ),
      0,
    );
    await native.liveReadEngineAsync(
      page._session,
      `
      const ctx = document.querySelector('canvas').getContext('2d');
      window.proxyCalls = 0;
      Object.defineProperty(ctx, '_ops', { configurable: true, value: new Proxy([], {
        getOwnPropertyDescriptor() { window.proxyCalls++; return undefined; }
      }) });
      return null;
    `,
    );
    assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
    assert.equal(
      JSON.parse(await native.liveReadEngineAsync(page._session, "return globalThis.proxyCalls;")),
      0,
    );
  } finally {
    await page.close();
  }
});

test("popup canvas snapshots belong to the auxiliary document and preserve opener pixels", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  let popup;
  try {
    await page.setContent(html);
    await page.evaluate(() => {
      document
        .querySelector("canvas")
        .getContext("2d")
        .putImageData(new ImageData(new Uint8ClampedArray([255, 0, 0, 255]), 1), 0, 0);
    });
    const opened = page.waitForEvent("popup", { timeout: 2000 });
    opened.catch(() => {});
    await page.evaluate(() => {
      window.open("about:blank");
    });
    popup = await opened;
    await popup.setContent(html);
    await popup.evaluate(() => {
      document
        .querySelector("canvas")
        .getContext("2d")
        .putImageData(new ImageData(new Uint8ClampedArray([0, 255, 0, 255]), 1), 0, 0);
    });
    assert.deepEqual(rgb(await popup.screenshot(options), 0), [0, 255, 0]);
    assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
  } finally {
    await popup?.close();
    await page.close();
  }
});

test("BigInt draw arguments cannot run primitive toJSON hooks during capture", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(html);
    await native.liveReadEngineAsync(
      page._session,
      `
      const ctx = document.querySelector('canvas').getContext('2d');
      ctx.fillRect(0,0,1,1);
      ctx._ops[0][1][0] = 1n;
      globalThis.bigintJSONCalls = 0;
      BigInt.prototype.toJSON = function() { globalThis.bigintJSONCalls++; return 0; };
      return null;
    `,
    );
    assert.match(
      JSON.parse(
        await native.liveReadEngineAsync(
          page._session,
          "try { __tsNs.screenshotCanvasOps(); return null; } catch (error) { return error.message; }",
        ),
      ),
      /BigInt/,
    );
    await assert.rejects(
      page.screenshot(options),
      /Canvas draw state cannot contain BigInt values/,
    );
    assert.equal(
      JSON.parse(
        await native.liveReadEngineAsync(page._session, "return globalThis.bigintJSONCalls;"),
      ),
      0,
    );
  } finally {
    await page.close();
  }
});

test("repeated getContext keeps one native readback method instead of stacking wrappers", async () => {
  const page = newPage();
  try {
    await page.setContent(html);
    assert.equal(
      await page.evaluate(() => {
        const canvas = document.querySelector("canvas");
        const readback = canvas.getContext("2d").getImageData;
        for (let i = 0; i < 50; i++)
          if (canvas.getContext("2d").getImageData !== readback) return false;
        return true;
      }),
      true,
    );
  } finally {
    await page.close();
  }
});

test("native readback respects later clear and paint operations after uploaded pixels", async () => {
  const page = newPage();
  try {
    await page.setContent(html);
    assert.deepEqual(
      await page.evaluate(() => {
        const ctx = document.querySelector("canvas").getContext("2d");
        ctx.putImageData(new ImageData(new Uint8ClampedArray([255, 0, 0, 255]), 1), 0, 0);
        ctx.clearRect(0, 0, 1, 1);
        const clear = ctx.getImageData(0, 0, 1, 1);
        ctx.fillStyle = "#00ff00";
        ctx.fillRect(0, 0, 1, 1);
        const painted = ctx.getImageData(0, 0, 1, 1);
        return [
          Array.from(clear.data),
          Array.from(painted.data),
          clear instanceof ImageData,
          painted instanceof ImageData,
        ];
      }),
      [[0, 0, 0, 0], [0, 255, 0, 255], true, true],
    );
  } finally {
    await page.close();
  }
});

test("foreign-namespace canvas elements do not shift native HTML bitmap indexes", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(
      '<svg style="display:none"><canvas/></svg>' + html.replace("<canvas", '<canvas id="real"'),
    );
    await page.evaluate(() => {
      document
        .querySelector("#real")
        .getContext("2d")
        .putImageData(new ImageData(new Uint8ClampedArray([255, 0, 0, 255]), 1), 0, 0);
    });
    assert.deepEqual(rgb(await page.screenshot(options), 0), [255, 0, 0]);
  } finally {
    await page.close();
  }
});

test("blank native canvases encode valid transparent PNGs without creating a context", async () => {
  const page = newPage({ viewport: { width: 4, height: 3 } });
  try {
    await page.setContent(html);
    const data = await page.evaluate(() => document.querySelector("canvas").toDataURL("image/png"));
    const pixels = pngPixels(Buffer.from(data.split(",")[1], "base64"));
    assert.equal(pixels.width, 2);
    assert.equal(pixels.height, 1);
    assert.deepEqual(pixels.pixel(0, 0), [0, 0, 0, 0]);
    assert.deepEqual(rgb(await page.screenshot(options), 0), [0, 0, 255]);
  } finally {
    await page.close();
  }
});

test("native readback normalizes negative rectangles and converts each coordinate once", async () => {
  const page = newPage();
  try {
    await page.setContent(html);
    assert.deepEqual(
      await page.evaluate(() => {
        const context = document.querySelector("canvas").getContext("2d");
        context.fillStyle = "red";
        context.fillRect(0, 0, 2, 1);
        let conversions = 0;
        const coordinate = (value) => ({
          valueOf() {
            conversions++;
            return value;
          },
        });
        const image = context.getImageData(
          coordinate(2),
          coordinate(1),
          coordinate(-2),
          coordinate(-1),
        );
        return {
          pixels: Array.from(image.data),
          width: image.width,
          height: image.height,
          conversions,
        };
      }),
      { pixels: [255, 0, 0, 255, 255, 0, 0, 255], width: 2, height: 1, conversions: 4 },
    );
  } finally {
    await page.close();
  }
});

test("native readback preserves binding arity, zero-size and format errors", async () => {
  const page = newPage();
  try {
    await page.setContent(html);
    assert.deepEqual(
      await page.evaluate(() => {
        const context = document.querySelector("canvas").getContext("2d");
        let conversions = 0;
        const coordinate = {
          valueOf() {
            conversions++;
            throw Error("unexpected coordinate conversion");
          },
        };
        const failure = (call) => {
          try {
            call();
            return "no error";
          } catch (error) {
            return error.name;
          }
        };
        const arity = failure(() => context.getImageData(coordinate, 0, 1));
        const receiver = failure(() => context.getImageData.call({}, coordinate, 0, 1, 1));
        return {
          arity,
          receiver,
          conversions,
          zero: failure(() => context.getImageData(0, 0, 0, 1)),
          p3: failure(() => context.getImageData(0, 0, 1, 1, { colorSpace: "display-p3" })),
          float16: failure(() => context.getImageData(0, 0, 1, 1, { pixelFormat: "rgba-float16" })),
        };
      }),
      {
        arity: "TypeError",
        receiver: "TypeError",
        conversions: 0,
        zero: "IndexSizeError",
        p3: "NotSupportedError",
        float16: "NotSupportedError",
      },
    );
  } finally {
    await page.close();
  }
});

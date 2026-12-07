// Trusted native mouse / wheel / drag / hover routing (#538): the shim's page.mouse,
// Locator.hover, Locator.dragTo and page.dragAndDrop drive the merged native input
// stack through the NAPI binding (liveMouseInput / liveDrag / liveReconcileHover)
// instead of a guest-script dispatch. Offline (localhost), skips cleanly if the napi
// addon isn't built.

import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import test from "node:test";

const require = createRequire(import.meta.url);

let shim;
try {
  shim = await import("./index.mjs");
} catch (e) {
  console.log("shim: native addon not built, skipping —", e.message);
  process.exit(0);
}
const { newPage } = shim;

function serveHtml(body) {
  const server = createServer((_req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(body);
  });
  return server;
}
async function listen(server) {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return `http://127.0.0.1:${server.address().port}`;
}
async function withPage(body, fn, { waitUntil = "networkidle" } = {}) {
  const server = serveHtml(body);
  const base = await listen(server);
  const page = newPage();
  try {
    await page.goto(`${base}/`, { waitUntil });
    await fn(page, base);
  } finally {
    await page.close();
    server.closeAllConnections();
    await new Promise((r) => server.close(r));
  }
}

test("page.mouse and native helpers are clean no-ops without a live session", async () => {
  const page = newPage();
  // No goto → no live session; every device call resolves without throwing.
  await page.mouse.move(1, 2);
  await page.mouse.down();
  await page.mouse.up();
  await page.mouse.click(3, 4, { clickCount: 2, delay: 1, button: "middle" });
  await page.mouse.dblclick(5, 6);
  await page.mouse.wheel(0, 10);
  // Direct helper calls hit the session==null guards.
  assert.equal(await page._mouseInput([{ kind: "move", x: 0, y: 0, steps: 1 }]), undefined);
  assert.equal(await page._nativeDrag({ source: "#x" }), undefined);
  assert.equal(await page._reconcileHover(), null);
  // The frame-addressed paths (#570) hit the same session==null guards.
  assert.equal(
    await page._frameMouseInput([0], [{ kind: "move", x: 0, y: 0, steps: 1 }]),
    undefined,
  );
  assert.equal(await page._frameReconcileHover([0]), null);
});

test("page.mouse.move honors the documented steps option with intermediate moves", async () => {
  await withPage(
    `<!doctype html><body style="margin:0"><div id="pad" style="height:400px"></div>
     <script>window.moves=0;addEventListener("mousemove",()=>window.moves++,true);</script></body>`,
    async (page) => {
      await page.mouse.move(0, 0);
      await page.evaluate(() => {
        window.moves = 0;
      });
      await page.mouse.move(120, 160, { steps: 4 });
      assert.equal(
        await page.evaluate(() => window.moves),
        4,
        "native move should fire one event per step",
      );
    },
  );
});

test("page.mouse.wheel commits a real native scroll default", async () => {
  await withPage(
    `<!doctype html><body style="margin:0">
     <div id="box" style="width:120px;height:120px;overflow:auto">
       <div style="height:2000px">tall</div>
     </div></body>`,
    async (page) => {
      await page.mouse.move(60, 60);
      await page.mouse.wheel(0, 240);
      const top = await page.evaluate(() => document.getElementById("box").scrollTop);
      assert.ok(top > 0, `wheel should scroll the hovered container, got scrollTop=${top}`);
    },
  );
});

test("Locator.hover drives a trusted move and reconciles :hover after a mutation", async () => {
  await withPage(
    `<!doctype html><body style="margin:0">
     <style>#t:hover{outline:2px solid red}</style>
     <div id="t" style="width:80px;height:80px">target</div>
     <script>
       window.overs=[];
       document.getElementById("t").addEventListener("mouseover",e=>window.overs.push([e.clientX,e.clientY,e.isTrusted]));
     </script></body>`,
    async (page) => {
      await page.locator("#t").hover({ position: { x: 10, y: 12 } });
      const overs = await page.evaluate(() => window.overs);
      assert.equal(overs.length >= 1, true, "hover should fire mouseover");
      assert.deepEqual(overs.at(-1), [10, 12, true], "hover position honored with a trusted event");
      const matched = await page.evaluate(() => document.getElementById("t").matches(":hover"));
      assert.equal(matched, true, "native shared :hover committed");
      // A reconcile pass over the stationary cursor returns a typed receipt.
      const receipt = await page._reconcileHover();
      assert.equal(typeof receipt.changed, "boolean");
      assert.equal(typeof receipt.revision, "number");
    },
  );
});

test("Locator.hover throws for a hidden target instead of a silent miss", async () => {
  await withPage(`<!doctype html><div id="h" style="display:none">hidden</div>`, async (page) => {
    await assert.rejects(
      page.locator("#h").hover(),
      /matched no elements/,
      "hidden element has no hover point",
    );
  });
});

test("frame-owned Locator.hover routes natively to the child document (#570)", async () => {
  // The iframe is offset (left:40,top:60) and the child target sits at the frame
  // origin; the shim composes the element's top-level-viewport point, the host converts
  // it into frame-local coordinates, and the child receives a trusted mouseover there.
  await withPage(
    `<!doctype html><body style="margin:0">
     <iframe name="inner" style="position:absolute;left:40px;top:60px;border:0;width:120px;height:120px"
       srcdoc='<!doctype html><body style="margin:0"><div id="fh" style="position:absolute;left:0;top:0;width:60px;height:60px">fh</div><script>window.seen=[];document.getElementById("fh").addEventListener("mouseover",e=>window.seen.push([e.clientX,e.clientY,e.isTrusted]));</script></body>'></iframe></body>`,
    async (page) => {
      const frame = page.frame({ name: "inner" });
      await frame.locator("#fh").hover({ position: { x: 10, y: 12 } });
      const seen = await frame.evaluate(() => window.seen);
      assert.equal(seen.length >= 1, true, "frame hover fired a mouseover");
      assert.deepEqual(
        seen.at(-1),
        [10, 12, true],
        "trusted event lands at the frame-local position",
      );
      assert.equal(
        await frame.evaluate(() => document.getElementById("fh").matches(":hover")),
        true,
        "native shared :hover committed inside the frame",
      );
    },
  );
});

test("frame-owned Locator.hover throws for a hidden target instead of a silent miss", async () => {
  await withPage(
    `<!doctype html><body><iframe name="inner" srcdoc='<!doctype html><div id="h" style="display:none">hidden</div>'></iframe></body>`,
    async (page) => {
      const frame = page.frame({ name: "inner" });
      await assert.rejects(frame.locator("#h").hover(), /matched no elements/);
    },
  );
});

test("frame-addressed hover reconcile pass returns a typed receipt (#570)", async () => {
  await withPage(
    `<!doctype html><body style="margin:0">
     <iframe name="inner" style="position:absolute;left:0;top:0;border:0;width:120px;height:120px"
       srcdoc='<!doctype html><body style="margin:0"><div id="fh" style="width:60px;height:60px">fh</div></body>'></iframe></body>`,
    async (page) => {
      const frame = page.frame({ name: "inner" });
      await frame.locator("#fh").hover();
      // The frame-addressed reconcile sibling of page._reconcileHover drives the
      // ReconcileHoverInFrame native path over the child document.
      const receipt = await page._frameReconcileHover(frame._path);
      assert.equal(typeof receipt.changed, "boolean");
      assert.equal(typeof receipt.revision, "number");
    },
  );
});

test("frame-owned Locator.dragTo runs the native lifecycle inside the child document (#570)", async () => {
  await withPage(
    `<!doctype html><body><iframe name="inner" srcdoc='<!doctype html><body><div id="src" draggable="true">drag</div><div id="dst">drop</div><script>window.log=[];const s=document.getElementById("src"),d=document.getElementById("dst");s.addEventListener("dragstart",e=>{window.log.push("start");e.dataTransfer.setData("text/plain","p");});d.addEventListener("dragover",e=>e.preventDefault());d.addEventListener("drop",e=>{window.log.push("drop:"+e.dataTransfer.getData("text/plain"));d.textContent="moved";});s.addEventListener("dragend",()=>window.log.push("end"));</script></body>'></iframe></body>`,
    async (page) => {
      const frame = page.frame({ name: "inner" });
      await frame.locator("#src").dragTo(frame.locator("#dst"));
      assert.deepEqual(await frame.evaluate(() => window.log), ["start", "drop:p", "end"]);
      assert.equal(await frame.locator("#dst").textContent(), "moved");
      // Element-identity markers are cleared in the frame document afterward.
      assert.equal(
        await frame.evaluate(() => document.querySelectorAll("[data-ts-drag]").length),
        0,
      );
    },
  );
});

test("dragTo rejects cross-document locators (same-document contract)", async () => {
  await withPage(
    `<!doctype html><body>
     <div id="a" draggable="true">a</div><div id="b">b</div>
     <iframe name="inner" srcdoc='<div id="c" draggable="true">c</div>'></iframe></body>`,
    async (page) => {
      const other = newPage();
      try {
        await assert.rejects(
          page.locator("#a").dragTo(other.locator("#b")),
          /same document/,
          "cross-page drag is rejected",
        );
        const frame = page.frame({ name: "inner" });
        await assert.rejects(
          frame.locator("#c").dragTo(page.locator("#b")),
          /same document/,
          "a frame source with a host target is rejected",
        );
      } finally {
        await other.close();
      }
    },
  );
});

test("dragTo throws when the source locator matches nothing", async () => {
  await withPage(`<!doctype html><div id="dst">dst</div>`, async (page) => {
    await assert.rejects(
      page.locator("#missing").dragTo(page.locator("#dst")),
      /matched no elements/,
    );
  });
});

test("frame drag by index rejects when the stamped element is gone (#570)", async () => {
  await withPage(
    `<!doctype html><body><iframe name="inner" srcdoc='<!doctype html><div id="only">only</div>'></iframe></body>`,
    async (page) => {
      const frame = page.frame({ name: "inner" });
      await assert.rejects(page._frameNativeDragByIndex(frame, 9999, 9998), /matched no elements/);
    },
  );
});

test("native drag by index rejects when the stamped element is gone", async () => {
  await withPage(`<!doctype html><div id="only">only</div>`, async (page) => {
    // Out-of-range trusted indices resolve to no element → NO_MATCH guard.
    await assert.rejects(page._nativeDragByIndex(9999, 9998), /matched no elements/);
  });
});

test("page.dragAndDrop moves native HTML5 drag payload into the target app", async () => {
  await withPage(
    `<!doctype html><body>
     <div id="src" draggable="true">drag me</div>
     <div id="dst">drop here</div>
     <script>
       window.log=[];
       const s=document.getElementById("src"), d=document.getElementById("dst");
       s.addEventListener("dragstart",e=>{window.log.push("start");e.dataTransfer.setData("text/plain","payload");});
       d.addEventListener("dragover",e=>e.preventDefault());
       d.addEventListener("drop",e=>{window.log.push("drop:"+e.dataTransfer.getData("text/plain"));d.textContent="moved";});
       s.addEventListener("dragend",()=>window.log.push("end"));
     </script></body>`,
    async (page) => {
      await page.dragAndDrop("#src", "#dst");
      assert.deepEqual(await page.evaluate(() => window.log), ["start", "drop:payload", "end"]);
      assert.equal(await page.locator("#dst").textContent(), "moved");
      // Markers used only for element identity are cleaned up.
      assert.equal(
        await page.evaluate(() => document.querySelectorAll("[data-ts-drag]").length),
        0,
      );
    },
  );
});

test("the NAPI binding rejects malformed native-input payloads and unknown sessions", async () => {
  // Drive the addon directly for the Rust validation/dispatch error paths.
  const native = require("../crates/turbo-surf-napi/index.js");
  await withPage(`<!doctype html><div id="x">x</div>`, async (page) => {
    // Validation errors surface synchronously from the binding entry points.
    assert.throws(() => native.liveMouseInput(page._session, "not json"), /Invalid mouse commands/);
    assert.throws(() => native.liveDrag(page._session, "{"), /Invalid drag command/);
    // An unknown session id fails when the queued job dispatches.
    await assert.rejects(native.liveReconcileHover(4294967295), /no such live session/);
  });
});

// --- Locator.selectText over the native DOM selection seam (#569) ------------

test("selectText selects an input's value through the native select() (#569)", async () => {
  await withPage(`<!doctype html><body><input id="f" value="hello world"></body>`, async (page) => {
    await page.locator("#f").selectText();
    // The native control selection spans the whole value.
    assert.deepEqual(
      await page.evaluate(() => {
        const input = document.getElementById("f");
        return [input.selectionStart, input.selectionEnd];
      }),
      [0, "hello world".length],
    );
  });
});

test("selectText selects a non-editable element's text via a native Range (#569)", async () => {
  await withPage(
    `<!doctype html><body><p id="para">pick this text</p><p id="other">not this</p></body>`,
    async (page) => {
      await page.locator("#para").selectText();
      assert.equal(await page.evaluate(() => document.getSelection().toString()), "pick this text");
    },
  );
});

test("selectText honors strict mode on multiple matches (#569)", async () => {
  await withPage(
    `<!doctype html><body><p class="dup">a</p><p class="dup">b</p></body>`,
    async (page) => {
      await assert.rejects(page.locator(".dup").selectText(), /strict mode violation/);
    },
  );
});

test("selectText throws when the locator matches nothing (#569)", async () => {
  await withPage(`<!doctype html><body><p id="only">x</p></body>`, async (page) => {
    await assert.rejects(page.locator("#missing").selectText(), /matched no elements/);
  });
});

test("selectText rejects a frame-owned locator (top-level only) (#569)", async () => {
  await withPage(
    `<!doctype html><body><iframe srcdoc="<p id=t>frame text</p>"></iframe></body>`,
    async (page) => {
      await page.frameLocator("iframe").locator("#t").waitFor();
      const child = page.frames().find((frame) => frame !== page);
      assert.ok(child, "expected a child frame");
      await assert.rejects(
        child.locator("#t").selectText(),
        /native selectText requires a top-level document locator/,
      );
    },
  );
});

test("selectText is a clean no-op without a live session (#569)", async () => {
  const page = newPage();
  // No goto and hydration disabled → the page never goes live; selectText no-ops
  // like the other live-only interactions, and the helper hits its session guard.
  page._autoHydrate = false;
  assert.equal(await page.locator("#x").selectText(), undefined);
  assert.equal(await page._nativeSelectText(0), undefined);
});

test("the liveSelectText binding rejects an unknown session (#569)", async () => {
  const native = require("../crates/turbo-surf-napi/index.js");
  await assert.rejects(native.liveSelectText(4294967295, 0), /no such live session/);
});

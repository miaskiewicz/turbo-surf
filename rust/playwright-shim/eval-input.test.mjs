import assert from "node:assert/strict";
import test from "node:test";
import { createServer } from "node:http";
import { newPage } from "./index.mjs";

test("Locator.evaluate uses indexed live nodes and persists page effects", async () => {
  const page = newPage();
  try {
    await page.setContent(
      '<button id="one">one</button><button id="two">two</button><p id="state">old</p><script>window.probeState=17; document.querySelector("#two").onclick=()=>document.querySelector("#state").textContent="clicked";</script>',
    );
    await page._ensureLive();
    assert.equal(
      await page
        .locator("button")
        .nth(1)
        .evaluate((node) => node.id),
      "two",
    );
    assert.equal(await page.locator("#two").evaluate(() => window.probeState), 17);
    await page.locator("#two").evaluate((node, value) => {
      node.setAttribute("data-probe", value);
      node.click();
    }, "yes");
    assert.equal(await page.locator("#two").getAttribute("data-probe"), "yes");
    assert.equal(await page.locator("#state").textContent(), "clicked");
  } finally {
    await page.close();
  }
});

test("Locator.evaluateAll receives the complete matched collection and optional argument", async () => {
  const page = newPage();
  try {
    await page.setContent("<ul><li>A</li><li>B</li></ul>");
    assert.deepEqual(
      await page
        .locator("li")
        .evaluateAll((nodes, suffix) => nodes.map((node) => node.textContent + suffix), "!"),
      ["A!", "B!"],
    );
    assert.deepEqual(
      await page
        .locator("li")
        .nth(1)
        .evaluateAll((nodes) => nodes.map((node) => node.textContent)),
      ["B"],
    );
    assert.equal(await page.locator(".absent").evaluateAll((nodes) => nodes.length), 0);
  } finally {
    await page.close();
  }
});

test("Page.evaluate awaits async callbacks after ordinary load navigation", async () => {
  const server = createServer((_request, response) => response.end("<!doctype html><p>page</p>"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const page = newPage();
  try {
    await page.goto(`http://127.0.0.1:${server.address().port}`, { waitUntil: "load" });
    assert.equal(await page.evaluate(async () => 42), 42);
  } finally {
    await page.close();
    await new Promise((resolve) => server.close(resolve));
  }
});

test("scrollIntoViewIfNeeded moves an offscreen target into the viewport", async () => {
  const page = newPage();
  try {
    await page.setContent(
      '<style>body{margin:0}#space{height:1600px}</style><div id="space"></div><button id="bottom">Bottom</button>',
    );
    await page._ensureLive();
    await page.locator("#bottom").scrollIntoViewIfNeeded();
    const result = await page.evaluate(() => ({
      y: scrollY,
      top: document.querySelector("#bottom").getBoundingClientRect().top,
      height: innerHeight,
    }));
    assert.ok(result.y > 0);
    assert.ok(result.top >= 0 && result.top < result.height);
  } finally {
    await page.close();
  }
});

test("hover enters newly hovered ancestors and preserves related targets on departure", async () => {
  const page = newPage();
  try {
    // The trusted native hover moves the pointer to the element's geometric center, so
    // the child must cover that center for hovering the parent to enter the child too.
    await page.setContent(
      '<div id="parent" style="width:100px;height:100px"><span id="child" style="display:block;width:100px;height:100px">child</span></div><button id="other">other</button><script>window.hoverLog=[]; for(const id of ["parent","child"]) for(const type of ["pointerenter","mouseenter","pointerleave","mouseleave"]) document.getElementById(id).addEventListener(type,e=>hoverLog.push([id,e.type,e.relatedTarget?.id||null]));</script>',
    );
    await page._ensureLive();
    await page.locator("#parent").hover();
    const first = await page.evaluate(() => hoverLog.slice());
    assert.ok(first.some(([id, type]) => id === "parent" && type === "mouseenter"));
    assert.ok(first.some(([id, type]) => id === "parent" && type === "pointerenter"));
    await page.locator("#parent").hover();
    assert.equal((await page.evaluate(() => hoverLog)).length, first.length);
    await page.locator("#other").hover();
    const last = await page.evaluate(() => hoverLog.slice(-4));
    assert.ok(last.every(([, type, related]) => type.endsWith("leave") && related === "other"));
  } finally {
    await page.close();
  }
});

test("evaluate preserves special primitive values in nested results across page and frame realms", async () => {
  const page = newPage();
  const check = (value) => {
    assert.equal(value[0], undefined);
    assert.ok(Number.isNaN(value[1]));
    assert.equal(value[2], Infinity);
    assert.equal(value[3], -Infinity);
    assert.ok(Object.is(value[4], -0));
    assert.equal(value[5], 42n);
    assert.ok(Object.hasOwn(value[6], "nested"));
  };
  try {
    await page.setContent('<iframe name="child" srcdoc="<p>child</p>"></iframe>');
    const callback = () => [undefined, NaN, Infinity, -Infinity, -0, 42n, { nested: undefined }];
    check(await page.evaluate(callback));
    check(await page.frame({ name: "child" }).evaluate(callback));
    await page.exposeFunction("bindingPresent", () => 0);
    check(await page.evaluate(callback));
  } finally {
    await page.close();
  }
});

test("evaluation codec preserves cyclic objects and special callback arguments", async () => {
  const page = newPage();
  try {
    const value = {
      zero: -0,
      large: 42n,
      date: new Date("2026-01-01T00:00:00Z"),
      pattern: /value/gi,
    };
    value.self = value;
    const result = await page.evaluate((arg) => arg, value);
    assert.equal(result.self, result);
    assert.ok(Object.is(result.zero, -0));
    assert.equal(result.large, 42n);
    assert.equal(result.date.toISOString(), value.date.toISOString());
    assert.equal(result.pattern.flags, "gi");
  } finally {
    await page.close();
  }
});

test("keyboard tracks held modifiers and separates down/up events", async () => {
  const page = newPage();
  try {
    await page.setContent(
      '<input id="input"><script>window.keyLog=[]; for(const type of ["keydown","keyup"]) document.querySelector("#input").addEventListener(type,e=>keyLog.push({type:e.type,key:e.key,code:e.code,shift:e.shiftKey,meta:e.metaKey,ctrl:e.ctrlKey}));</script>',
    );
    await page._ensureLive();
    await page.locator("#input").focus();
    await page.keyboard.down("Shift");
    let events = await page.evaluate(() => keyLog);
    assert.deepEqual(
      events.map((event) => [event.type, event.key, event.shift]),
      [["keydown", "Shift", true]],
    );
    await page.keyboard.press("A");
    await page.keyboard.up("Shift");
    events = await page.evaluate(() => keyLog);
    assert.equal(events[1].code, "KeyA");
    assert.equal(events[1].shift, true);
    assert.equal(events.at(-1).type, "keyup");
    assert.equal(events.at(-1).shift, false);
    await page.keyboard.press("ControlOrMeta+a");
    events = await page.evaluate(() => keyLog.slice(-4));
    assert.equal(events[1].key.toLowerCase(), "a");
    assert.equal(events[1][process.platform === "darwin" ? "meta" : "ctrl"], true);
  } finally {
    await page.close();
  }
});

test("Page.evaluate rejects authored sync and async errors with their types", async () => {
  const page = newPage();
  try {
    await assert.rejects(
      () =>
        page.evaluate(() => {
          throw new TypeError("sync-marker");
        }),
      (error) => error.name === "TypeError" && error.message.includes("sync-marker"),
    );
    await assert.rejects(
      () =>
        page.evaluate(async () => {
          throw new RangeError("async-marker");
        }),
      (error) => error.name === "RangeError" && error.message.includes("async-marker"),
    );
    await page.exposeFunction("errorBindingPresent", () => 0);
    await assert.rejects(
      () =>
        page.evaluate(() => {
          throw new TypeError("binding-marker");
        }),
      (error) => error.name === "TypeError" && error.message.includes("binding-marker"),
    );
  } finally {
    await page.close();
  }
});

test("keyboard applies cancellable text editing and focused button activation defaults", async () => {
  const page = newPage();
  try {
    await page.setContent(
      '<input id="input" value="old"><button id="button">Activate</button><script>window.editLog=[];window.clicks=0;for(const type of ["beforeinput","input"]) document.querySelector("#input").addEventListener(type,e=>editLog.push(type));document.querySelector("#button").onclick=()=>clicks++;</script>',
    );
    await page._ensureLive();
    await page.locator("#input").focus();
    await page.keyboard.press("ControlOrMeta+a");
    await page.evaluate(() => {
      window.selectCount = 0;
      document.querySelector("#input").addEventListener("select", () => selectCount++);
    });
    await page.keyboard.type("new");
    assert.equal(await page.evaluate(() => selectCount), 0);
    assert.equal(await page.evaluate(() => document.querySelector("#input").value), "new");
    assert.deepEqual(await page.evaluate(() => editLog), [
      "beforeinput",
      "input",
      "beforeinput",
      "input",
      "beforeinput",
      "input",
    ]);
    await page.evaluate(() =>
      document
        .querySelector("#input")
        .addEventListener("beforeinput", (event) => event.preventDefault(), { once: true }),
    );
    await page.keyboard.insertText("blocked");
    assert.equal(await page.evaluate(() => document.querySelector("#input").value), "new");
    await page.locator("#button").focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Space");
    assert.equal(await page.evaluate(() => clicks), 2);
    await page.evaluate(() =>
      document
        .querySelector("#button")
        .addEventListener("keydown", (event) => event.preventDefault(), { once: true }),
    );
    await page.keyboard.press("Enter");
    assert.equal(await page.evaluate(() => clicks), 2);
  } finally {
    await page.close();
  }
});

test("keyboard edits selections and Unicode text while respecting readonly controls", async () => {
  const page = newPage();
  try {
    await page.setContent(
      '<input id="input" value="old"><div id="editor" contenteditable="true"></div>',
    );
    await page._ensureLive();
    await page.locator("#input").focus();
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.press("Backspace");
    await page.keyboard.insertText("😀+");
    await page.keyboard.press("Backspace");
    assert.equal(await page.evaluate(() => document.querySelector("#input").value), "😀");
    await page.keyboard.press("Backspace");
    assert.equal(await page.evaluate(() => document.querySelector("#input").value), "");
    await page.evaluate(() => {
      document.querySelector("#input").readOnly = true;
    });
    await page.keyboard.insertText("blocked");
    assert.equal(await page.evaluate(() => document.querySelector("#input").value), "");
    await page.locator("#editor").focus();
    await page.keyboard.insertText("editable");
    assert.equal(
      await page.evaluate(() => document.querySelector("#editor").textContent),
      "editable",
    );
  } finally {
    await page.close();
  }
});

test("frame evaluation awaits exposed host results without blocking the binding pump", async () => {
  const page = newPage();
  try {
    await page.exposeFunction("frameHostAdd", async (a, b) => a + b);
    await page.setContent('<iframe name="child" srcdoc="<p>child</p>"></iframe>');
    await page._ensureLive();
    assert.equal(
      await page.frame({ name: "child" }).evaluate(async () => await frameHostAdd(3, 4)),
      7,
    );
  } finally {
    await page.close();
  }
});

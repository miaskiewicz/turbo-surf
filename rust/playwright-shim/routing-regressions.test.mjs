import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";

let shim;
try {
  shim = await import("./index.mjs");
} catch (error) {
  console.log("shim: native addon not built, skipping —", error.message);
  process.exit(0);
}

test("locator press dispatches key events on its focused element", async () => {
  const page = shim.newPage();
  try {
    await page.setContent(
      "<input id=\"field\" onkeydown=\"document.querySelector('output').textContent+=event.key+':'\"><output></output>",
    );
    await page._ensureLive();
    await page.locator("#field").press("Enter");
    await page.locator("#field").press("Escape");
    assert.equal(
      await page.evaluate(() => document.querySelector("output").textContent),
      "Enter:Escape:",
    );
    assert.equal(await page.evaluate(() => document.activeElement.id), "field");
  } finally {
    await page.close();
  }
});

test("XHR route abort emits an error and continue reaches the real response", async () => {
  const server = createServer((_request, response) => {
    response.setHeader("access-control-allow-origin", "*");
    response.end("upstream");
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const endpoint = `http://127.0.0.1:${server.address().port}/api`;
  try {
    for (const action of ["abort", "continue"]) {
      const page = shim.newPage();
      try {
        if (action === "abort")
          await page.route("**/api", (route) => route.abort("connectionreset"));
        else await page.route("**/api", (route) => route.continue());
        await page.setContent("<body></body>");
        await page._ensureLive();
        const result = await page.evaluate(
          (url) =>
            new Promise((resolve) => {
              const xhr = new XMLHttpRequest();
              xhr.open("GET", url);
              xhr.onload = () =>
                resolve({ event: "load", status: xhr.status, body: xhr.responseText });
              xhr.addEventListener("error", () =>
                resolve({ event: "error", status: xhr.status, body: xhr.responseText }),
              );
              xhr.send();
            }),
          endpoint,
        );
        assert.deepEqual(
          result,
          action === "abort"
            ? { event: "error", status: 0, body: "" }
            : { event: "load", status: 200, body: "upstream" },
        );
      } finally {
        await page.close();
      }
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("route fallback visits older handlers and unroute updates one live wrapper", async () => {
  const server = createServer((_request, response) => {
    response.setHeader("access-control-allow-origin", "*");
    response.end("upstream");
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const endpoint = `http://127.0.0.1:${server.address().port}/api`;
  const page = shim.newPage();
  const older = (route) => route.fulfill({ body: "older" });
  const newer = (route) => route.fallback();
  try {
    await page.route("**/api", older);
    await page.route("**/api", newer);
    await page.setContent("<body></body>");
    await page._ensureLive();
    const read = () => page.evaluate(async (url) => (await fetch(url)).text(), endpoint);
    assert.equal(await read(), "older");
    assert.equal(
      await page.evaluate(
        (url) =>
          new Promise((resolve) => {
            const xhr = new XMLHttpRequest();
            xhr.open("GET", url);
            xhr.onload = () => resolve(xhr.responseText);
            xhr.send();
          }),
        endpoint,
      ),
      "older",
    );
    await page.unroute("**/api", newer);
    assert.equal(await read(), "older");
    await page.unroute("**/api", older);
    assert.equal(await read(), "upstream");
    await page.route("**/api", (route) => route.fulfill({ body: "replaced" }));
    assert.equal(await read(), "replaced");
    await page.unroute("**/api");
    assert.equal(await read(), "upstream");
  } finally {
    await page.close();
    await new Promise((resolve) => server.close(resolve));
  }
});

test("a missed web-first assertion hydrates default navigation while commit stays static", async () => {
  let executions = 0;
  let documents = 0;
  const server = createServer((request, response) => {
    if (request.url === "/favicon.ico") {
      response.writeHead(404).end();
      return;
    }
    if (request.url === "/executed") {
      executions++;
      response.end("executed");
      return;
    }
    documents++;
    response.end(
      '<body><script>fetch("/executed"); setTimeout(()=>{document.body.innerHTML="<input id=ready>"},100)</script></body>',
    );
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const endpoint = `http://127.0.0.1:${server.address().port}/`;
  try {
    // Commit controls the waiting milestone; independent permission controls execution.
    for (const waitUntil of ["load", "commit"]) {
      for (const autoHydrate of [true, false]) {
        const before = { executions, documents };
        const page = shim.newPage();
        page._autoHydrate = autoHydrate;
        try {
          await page.goto(endpoint, { waitUntil });
          assert.equal(page._live, false);
          assert.equal(executions - before.executions, 0);
          assert.equal(documents - before.documents, 1);
          const assertion = shim.expect(page.locator("#ready")).toBeVisible({ timeout: 1000 });
          if (autoHydrate) {
            await assertion;
            assert.equal(page._live, true);
            assert.equal(executions - before.executions, 1);
            const ready = await page.locator("#ready").all();
            assert.equal(ready.length, 1);
            assert.equal(await ready[0].count(), 1);
            assert.equal((await page.locator("input").nth(1).all()).length, 0);
            assert.equal(await page.locator("#ready").count(), 1);
            assert.equal(await page.locator("body").locator("input").count(), 1);
            assert.equal(await page.locator("input").nth(0).count(), 1);
            assert.equal(await page.locator("input").nth(1).count(), 0);
            assert.equal(await page.locator("input").nth(-1).count(), 1);
            assert.equal(await page.evaluate(() => document.querySelectorAll("#ready").length), 1);
          } else {
            await assert.rejects(assertion);
            assert.equal(page._live, false);
            assert.equal(executions - before.executions, 0);
            assert.equal(await page.locator("#ready").count(), 0);
            assert.equal((await page.locator("#ready").all()).length, 0);
          }
          assert.equal(documents - before.documents, 1, "hydration must not refetch its document");
        } finally {
          await page.close();
        }
      }
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("native offline emulation toggles initial and existing context connectivity", async () => {
  const context = new shim.BrowserContext({ offline: true });
  try {
    const page = await context.newPage();
    await page.goto("about:blank");
    assert.equal(await page.evaluate(() => navigator.onLine), false);
    await context.setOffline(false);
    assert.equal(await page.evaluate(() => navigator.onLine), true);
    await context.setOffline(true);
    assert.equal(await page.evaluate(() => navigator.onLine), false);
  } finally {
    await context.close();
  }
});

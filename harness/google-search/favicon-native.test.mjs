import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import test from "node:test";
import { mcpClient } from "./mcp-client.mjs";

const binary = process.env.TURBO_SURF_MCP_BIN;
const skip = !binary || !existsSync(binary) ? "set TURBO_SURF_MCP_BIN" : false;
const png = readFileSync(
  new URL("../../rust/crates/turbo-surf-mcp/src/fixtures/snapshot-red.png", import.meta.url),
);

async function waitForRequest(requests, path) {
  for (let attempt = 0; attempt < 30 && !requests.some((r) => r.path === path); attempt++) {
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

function dataPage(path, response, request) {
  if (path === "/policy-page") {
    response.setHeader("Content-Type", "text/html");
    response.setHeader("Referrer-Policy", "no-referrer");
    response.end("<!doctype html><link rel=icon href=/policy-icon.png>");
    return true;
  }
  if (path === "/revalidate.png") {
    response.setHeader("Cache-Control", "no-cache");
    response.setHeader("ETag", '"v1"');
    response.setHeader("Content-Type", "image/png");
    if (request.headers["if-none-match"] === '"v1"') response.writeHead(304).end();
    else response.end(png);
    return true;
  }
  if (path === "/broken.png") {
    response.setHeader("Content-Type", "image/png");
    response.end("not an image");
    return true;
  }
  if (path === "/cookie.png") {
    response.setHeader("Content-Type", "image/png");
    response.setHeader("Set-Cookie", "icon_response=1; Path=/");
    response.end(png);
    return true;
  }
  const pages = {
    "/data": `<!doctype html><link rel=icon href=/should-not-fetch.png><link rel=icon href=data:image/png;base64,${png.toString("base64")}>`,
    "/revalidate-a": "<!doctype html><link rel=icon href=/revalidate.png>",
    "/revalidate-b": "<!doctype html><link rel=icon href=/revalidate.png>",
    "/media":
      "<!doctype html><link rel=icon href=/media-good.png media=all><link rel=icon href=/media-bad.png media='not all'>",
    "/media-only": "<!doctype html><link rel=icon href=/media-only-bad.png media='not all'>",
    "/invalid-image":
      "<!doctype html><link rel=icon href=/valid-after-broken.png><link rel=icon href=/broken.png>",
    "/cookie": "<!doctype html><link rel=icon href=/cookie.png>",
    "/echo": "<!doctype html><link rel=icon href=data:image/png;base64,AA==>",
    "/dynamic":
      "<!doctype html><link rel=icon href=/before.png><button id=change onclick=\"document.querySelector('link').href='/after.png'\">Change</button>",
    "/bad-data":
      "<!doctype html><link rel=icon href=/good-data-fallback.png><link rel=icon href=data:image/png;base64,AA==>",
  };
  if (!Object.hasOwn(pages, path)) return false;
  response.setHeader("Content-Type", "text/html");
  response.end(pages[path]);
  return true;
}

for (const mode of ["no-js", "secure"]) {
  test(`favicon requests use the ${mode} document context`, { skip, timeout: 60000 }, async (t) => {
    const requests = [];
    const otherRequests = [];
    const other = createServer((request, response) => {
      otherRequests.push({ path: request.url, headers: request.headers });
      response.setHeader("Content-Type", "image/png");
      response.end(png);
    });
    await new Promise((resolve) => other.listen(0, "127.0.0.1", resolve));
    t.after(() => {
      other.closeAllConnections();
      other.close();
    });
    const server = createServer((request, response) => {
      requests.push({
        path: request.url,
        headers: request.headers,
        rawHeaders: request.rawHeaders,
      });
      response.setHeader("Cache-Control", "no-store");
      if (dataPage(request.url, response, request)) return;
      if (request.url === "/page") {
        response.setHeader("Content-Type", "text/html");
        response.setHeader("Set-Cookie", "icon_test=1; Path=/");
        response.end("<!doctype html><link rel=icon href=/assets/icon.png><title>icon</title>");
      } else if (request.url === "/cache-a" || request.url === "/cache-b") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><link rel=icon href=/cache.png>");
      } else if (request.url === "/cache.png") {
        response.setHeader("Cache-Control", "max-age=3600");
        response.setHeader("Content-Type", "image/png");
        response.end(png);
      } else if (request.url === "/cross") {
        response.setHeader("Content-Type", "text/html");
        response.end(
          `<!doctype html><link rel=icon href=http://127.0.0.1:${other.address().port}/cross.png>`,
        );
      } else if (request.url === "/retry") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><link rel=icon href=/good.png><link rel=icon href=/bad.png>");
      } else if (request.url === "/bad.png") {
        response.writeHead(404).end();
      } else if (request.url === "/redirect-page") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><link rel=icon href=/redirect.png>");
      } else if (request.url === "/redirect.png") {
        response.writeHead(302, { Location: "/final.png" }).end();
      } else if (request.url === "/slow") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><link rel=icon href=/late.png><link rel=icon href=/slow.png>");
      } else if (request.url === "/slow.png") {
        response.setHeader("Content-Type", "image/png");
        setTimeout(() => response.end("invalid"), 600);
      } else if (request.url === "/fallback") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><iframe src=/child></iframe>");
      } else if (request.url === "/child") {
        response.setHeader("Content-Type", "text/html");
        response.end("<!doctype html><link rel=icon href=/child-icon.png>");
      } else {
        response.setHeader("Content-Type", "image/png");
        response.end(png);
      }
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    t.after(() => {
      server.closeAllConnections();
      server.close();
    });
    const client = mcpClient(binary);
    t.after(async () => {
      client.end();
      await client.closed();
    });
    assert.ok((await client.call("initialize", {})).result);
    client.text(await client.tool("set_mode", { mode }));
    const base = `http://127.0.0.1:${server.address().port}`;
    client.text(await client.tool("goto", { url: `${base}/page` }));
    await waitForRequest(requests, "/assets/icon.png");
    const icons = requests.filter((r) => r.path === "/assets/icon.png");
    assert.equal(icons.length, 1, "one explicit icon request");
    assert.ok(icons[0].rawHeaders.includes("Referer"), "Chrome HTTP/1 favicon header casing");
    assert.equal(icons[0].headers["sec-fetch-dest"], "image");
    assert.equal(icons[0].headers["sec-fetch-mode"], "no-cors");
    assert.equal(icons[0].headers.referer, `${base}/page`);
    assert.match(icons[0].headers.cookie ?? "", /icon_test=1/);
    assert.equal(requests.filter((r) => r.path === "/favicon.ico").length, 0);
    client.text(await client.tool("goto", { url: `${base}/fallback` }));
    await waitForRequest(requests, "/favicon.ico");
    assert.equal(requests.filter((r) => r.path === "/favicon.ico").length, 1);
    assert.equal(requests.filter((r) => r.path === "/child-icon.png").length, 0);
    client.text(await client.tool("goto", { url: `${base}/slow` }));
    await waitForRequest(requests, "/slow.png");
    assert.ok(requests.some((r) => r.path === "/slow.png"));
    client.text(await client.tool("goto", { url: `${base}/fallback` }));
    await new Promise((resolve) => setTimeout(resolve, 700));
    assert.equal(
      requests.filter((r) => r.path === "/late.png").length,
      0,
      "retired page must not try another icon",
    );
    client.text(await client.tool("goto", { url: `${base}/cache-a` }));
    await waitForRequest(requests, "/cache.png");
    assert.equal(requests.filter((r) => r.path === "/cache.png").length, 1);
    await new Promise((resolve) => setTimeout(resolve, 200));
    client.text(await client.tool("goto", { url: `${base}/cache-b` }));
    await new Promise((resolve) => setTimeout(resolve, 300));
    assert.equal(requests.filter((r) => r.path === "/cache.png").length, 1, "fresh icon is reused");
    client.text(await client.tool("goto", { url: `${base}/retry` }));
    await waitForRequest(requests, "/good.png");
    assert.ok(
      requests.findIndex((r) => r.path === "/bad.png") <
        requests.findIndex((r) => r.path === "/good.png"),
    );
    assert.ok(
      requests.some((r) => r.path === "/good.png"),
      "failed icon falls back to another candidate",
    );
    client.text(await client.tool("goto", { url: `${base}/retry` }));
    await new Promise((resolve) => setTimeout(resolve, 300));
    assert.equal(
      requests.filter((r) => r.path === "/bad.png").length,
      1,
      "missing icons are not retried on navigation",
    );
    client.text(await client.tool("goto", { url: `${base}/redirect-page` }));
    await waitForRequest(requests, "/final.png");
    assert.ok(requests.some((r) => r.path === "/redirect.png"));
    assert.ok(requests.some((r) => r.path === "/final.png"));
    client.text(await client.tool("goto", { url: `${base}/cross` }));
    for (let attempt = 0; attempt < 30 && otherRequests.length === 0; attempt++) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert.equal(otherRequests.length, 1);
    assert.equal(otherRequests[0].path, "/cross.png");
    assert.equal(otherRequests[0].headers["sec-fetch-dest"], "image");
    client.text(await client.tool("goto", { url: `${base}/data` }));
    await new Promise((resolve) => setTimeout(resolve, 300));
    assert.equal(requests.filter((r) => r.path === "/should-not-fetch.png").length, 0);
    client.text(await client.tool("goto", { url: `${base}/bad-data` }));
    await waitForRequest(requests, "/good-data-fallback.png");
    assert.equal(requests.filter((r) => r.path === "/good-data-fallback.png").length, 1);
    client.text(await client.tool("goto", { url: `${base}/media` }));
    await waitForRequest(requests, "/media-good.png");
    assert.equal(requests.filter((r) => r.path === "/media-good.png").length, 1);
    assert.equal(requests.filter((r) => r.path === "/media-bad.png").length, 0);
    const priorFallbacks = requests.filter((r) => r.path === "/favicon.ico").length;
    client.text(await client.tool("goto", { url: `${base}/media-only` }));
    for (
      let attempt = 0;
      attempt < 30 && requests.filter((r) => r.path === "/favicon.ico").length === priorFallbacks;
      attempt++
    ) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert.equal(requests.filter((r) => r.path === "/favicon.ico").length, priorFallbacks + 1);
    assert.equal(requests.filter((r) => r.path === "/media-only-bad.png").length, 0);
    client.text(await client.tool("goto", { url: `${base}/policy-page` }));
    await waitForRequest(requests, "/policy-icon.png");
    assert.equal(requests.find((r) => r.path === "/policy-icon.png").headers.referer, undefined);
    client.text(await client.tool("goto", { url: `${base}/revalidate-a` }));
    await waitForRequest(requests, "/revalidate.png");
    await new Promise((resolve) => setTimeout(resolve, 200));
    client.text(await client.tool("goto", { url: `${base}/revalidate-b` }));
    for (
      let attempt = 0;
      attempt < 30 && requests.filter((r) => r.path === "/revalidate.png").length < 2;
      attempt++
    ) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    const validations = requests.filter((r) => r.path === "/revalidate.png");
    assert.equal(validations.length, 2);
    assert.equal(validations[1].headers["if-none-match"], '"v1"');
    client.text(await client.tool("goto", { url: `${base}/invalid-image` }));
    await waitForRequest(requests, "/valid-after-broken.png");
    assert.ok(requests.some((r) => r.path === "/broken.png"));
    assert.ok(requests.some((r) => r.path === "/valid-after-broken.png"));
    client.text(await client.tool("goto", { url: `${base}/cookie` }));
    await waitForRequest(requests, "/cookie.png");
    await new Promise((resolve) => setTimeout(resolve, 200));
    client.text(await client.tool("goto", { url: `${base}/echo` }));
    const echo = requests.find((r) => r.path === "/echo");
    assert.match(echo.headers.cookie ?? "", /icon_response=1/, "icon response cookie is merged");
    if (mode === "secure") {
      client.text(await client.tool("goto", { url: `${base}/dynamic` }));
      await waitForRequest(requests, "/before.png");
      assert.equal(requests.filter((r) => r.path === "/before.png").length, 1);
      client.text(
        await client.tool("human_interact", {
          steps: [{ click: "#change" }],
          startDelay: 0,
          startJitter: 0,
        }),
      );
      await waitForRequest(requests, "/after.png");
      assert.equal(requests.filter((r) => r.path === "/after.png").length, 1);
    }
  });
}

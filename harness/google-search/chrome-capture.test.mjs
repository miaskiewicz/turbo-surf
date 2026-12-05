// Replays a private Chrome "Webpage, Complete" capture through the real MCP.
import assert from "node:assert/strict";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { createServer } from "node:http";
import { basename, dirname, extname, join, relative, resolve } from "node:path";
import test from "node:test";
import { mcpClient } from "./mcp-client.mjs";

const capture = process.env.GOOGLE_CHROME_CAPTURE;
const binary = process.env.TURBO_SURF_MCP_BIN;
const skip = !capture || !binary ? "set GOOGLE_CHROME_CAPTURE and TURBO_SURF_MCP_BIN" : false;

// Keep the signed-in capture private and the child unable to send it off-host.
const profile =
  '(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip "localhost:*"))';

test("Chrome Google capture survives MCP search typing", { skip, timeout: 90000 }, async (t) => {
  assert.equal(process.platform, "darwin", "capture replay requires macOS network sandbox");
  assert.ok(existsSync(capture));
  assert.ok(existsSync(binary));
  const htmlPath = realpathSync(capture);
  const dir = dirname(htmlPath);
  const assets = resolve(dir, `${basename(htmlPath, extname(htmlPath))}_files`);
  assert.ok(existsSync(assets), "Chrome complete-page assets are required");
  const assetRoot = realpathSync(assets);
  let scriptsServed = 0;
  const server = createServer((request, response) => {
    let path;
    try {
      const pathname = decodeURIComponent(new URL(request.url, "http://localhost").pathname);
      if (pathname === "/") path = htmlPath;
      else {
        const prefix = `/${basename(assets)}/`;
        if (!pathname.startsWith(prefix)) throw new Error("unknown asset");
        path = realpathSync(join(assetRoot, pathname.slice(prefix.length)));
        const rel = relative(assetRoot, path);
        if (rel.startsWith("..") || rel === "") throw new Error("outside capture");
      }
      response.setHeader(
        "Content-Type",
        path === htmlPath ? "text/html; charset=utf-8" : "application/javascript; charset=utf-8",
      );
      const bytes = readFileSync(path);
      if (/^(m|rs)=/.test(basename(path))) scriptsServed++;
      // The current layout engine cannot place fixed descendants of transforms.
      // Keep Google's scripts intact while avoiding that known layout blocker.
      response.end(
        path === htmlPath
          ? bytes
              .toString("utf8")
              .replace(
                /<\/head>/i,
                '<style>* { transform: none !important }</style><script>document.addEventListener("input",e=>{if(e.target.name==="q")document.documentElement.setAttribute("data-repro-query",e.target.value)},true)</script></head>',
              )
          : bytes,
      );
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const client = mcpClient("/usr/bin/sandbox-exec", ["-p", profile, binary], { timeoutMs: 60000 });
  t.after(async () => {
    client.kill();
    await client.closed();
  });
  assert.ok((await client.call("initialize", {})).result);
  client.text(await client.tool("set_mode", { mode: "secure" }));
  client.text(await client.tool("goto", { url: `http://127.0.0.1:${server.address().port}/` }));
  const result = JSON.parse(
    client.text(
      await client.tool("human_interact", {
        steps: [
          { click: "textarea[name=q], input[name=q]" },
          { focus: "textarea[name=q], input[name=q]" },
          { type: "turbo dom rust" },
        ],
        startDelay: 0,
        startJitter: 0,
        timeout_ms: 30000,
      }),
    ),
  );
  t.diagnostic(JSON.stringify({ result }));
  assert.equal(result.ok, true);
  assert.equal(result.completed, true);
  assert.ok(scriptsServed > 0, "captured scripts must be loaded");
  const value = client.text(
    await client.tool("evaluate", {
      script: "document.documentElement.getAttribute('data-repro-query') || ''",
    }),
  );
  assert.equal(value, "turbo dom rust");
  assert.ok((await client.call("tools/list", {})).result);
});

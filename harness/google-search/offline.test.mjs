// Real MCP runner, deterministic local search page. No Google traffic.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { createServer } from "node:http";
import test from "node:test";
import { mcpClient } from "./mcp-client.mjs";

const binary = process.env.TURBO_SURF_MCP_BIN;
const skip = !binary || !existsSync(binary) ? "set TURBO_SURF_MCP_BIN to a built binary" : false;

for (const navigation of ["form", "location", "peer-message"]) {
  test(
    `MCP search typing survives ${navigation} Enter navigation`,
    { skip, timeout: 60000 },
    async (t) => {
      const requests = [];
      const server = createServer((request, response) => {
        requests.push(request.url);
        response.setHeader("Content-Type", "text/html");
        const submit =
          navigation !== "location"
            ? "document.querySelector('form').requestSubmit()"
            : "location.href='/search?q='+encodeURIComponent(event.target.value)";
        response.end(
          request.url.startsWith("/search")
            ? "<h1>Local results</h1>"
            : `<form action=/search role=search><textarea name=q></textarea><button>Search</button></form>
          <script>
          ${navigation === "peer-message" ? `const peer=window.open('about:blank');document.querySelector('textarea').oninput=()=>peer.postMessage('queued','*');` : ""}
          document.querySelector('textarea').onkeydown=event=>{
            if(event.key==='Enter'){event.preventDefault();${submit}}
          }</script>`,
        );
      });
      await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
      t.after(() => {
        server.closeAllConnections();
        server.close();
      });
      const client = mcpClient(binary);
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
            routine: "google-serp",
            params: { query: "turbo dom rust" },
            startDelay: 0,
            startJitter: 0,
          }),
        ),
      );
      assert.equal(result.ok, true);
      assert.equal(result.navigated, true);
      assert.equal(new URL(result.navigated_to).pathname, "/search");
      assert.equal(new URL(result.navigated_to).searchParams.get("q"), "turbo dom rust");
      assert.match(client.text(await client.tool("html", {})), /Local results/);
      assert.equal(requests.filter((url) => url.startsWith("/search?")).length, 1);
      assert.ok((await client.call("tools/list", {})).result);
    },
  );
}

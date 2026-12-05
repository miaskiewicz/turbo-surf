// Opt-in live checks of the real MCP process. No browser or solver is started.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { mcpClient } from "./mcp-client.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const binary =
  process.env.TURBO_SURF_MCP_BIN || resolve(here, "../../rust/target/release/turbo-surf-mcp");
const skip =
  process.env.RUN_LIVE_GOOGLE !== "1"
    ? "set RUN_LIVE_GOOGLE=1 to run (live network)"
    : !existsSync(binary)
      ? "set TURBO_SURF_MCP_BIN to a built binary"
      : false;

async function run(t, body) {
  const client = mcpClient(binary);
  t.after(() => client.kill());
  let stage = "initialize";
  let outcome = "success";
  let health;
  const tool = async (name, args = {}) => {
    stage = name;
    return client.text(await client.tool(name, args));
  };
  try {
    await client.call("initialize", {});
    await tool("set_mode", { mode: "secure" });
    const home = JSON.parse(await tool("goto", { url: "https://www.google.com/" }));
    t.diagnostic(JSON.stringify({ stage: "homepage", url: home.url, status: home.status }));
    assert.match(home.url, /google\.com/);
    await body(tool);
    stage = "runner health";
    assert.ok((await client.call("tools/list", {})).result);
  } catch (error) {
    outcome = error.message;
    // Distinguish an MCP tool error from process death, without retrying input.
    try {
      health = Boolean((await client.call("tools/list", {})).result);
    } catch (healthError) {
      health = healthError.message;
    }
    throw error;
  } finally {
    t.diagnostic(JSON.stringify({ binary, stage, outcome, health, ...client.diagnostics() }));
    client.kill();
    await client.closed();
  }
}

// A challenge redirect is reported as such, with the original query still proved.
function assertSearchNavigation(url) {
  const target = new URL(url);
  const search = target.pathname.startsWith("/sorry/")
    ? new URL(target.searchParams.get("continue"))
    : target;
  assert.match(search.hostname, /(^|\.)google\.com$/);
  assert.equal(search.pathname, "/search");
  assert.equal(search.searchParams.get("q"), "turbo dom rust");
}

test("Google fill and submit survives in MCP", { skip, timeout: 150000 }, async (t) => {
  await run(t, async (tool) => {
    const fill = JSON.parse(
      await tool("fill", {
        selector: "textarea[name=q], input[name=q]",
        value: "turbo dom rust",
      }),
    );
    assert.equal(fill.ok, true);
    const submit = JSON.parse(await tool("submit", { selector: "form[role=search]" }));
    t.diagnostic(JSON.stringify({ stage: "submitted", url: submit.url }));
    assertSearchNavigation(submit.url);
  });
});

// Fresh process: a prior call cannot mask a fatal saved-routine failure.
test("Google SERP routine survives search-box typing", { skip, timeout: 150000 }, async (t) => {
  await run(t, async (tool) => {
    const result = JSON.parse(
      await tool("human_interact", {
        routine: "google-serp",
        params: { query: "turbo dom rust" },
      }),
    );
    t.diagnostic(JSON.stringify({ stage: "typed and Enter", result }));
    assert.equal(result.ok, true);
    assert.equal(result.navigated, true, "search Enter must navigate");
    assertSearchNavigation(result.navigated_to);
  });
});

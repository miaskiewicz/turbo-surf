// Localhost-only Chrome control for authored Priority versus HTTP scheduling.
// node priority-authored-control.mjs <chrome> <output.json>
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { batteryRoute, normalizeRequest, runChrome } from "./chrome-identity-battery.mjs";
import { startIdentityServers } from "./identity-server.mjs";

const [chrome, output] = process.argv.slice(2);
if (!chrome || !output)
  throw new Error("usage: priority-authored-control.mjs <chrome> <output.json>");
const servers = await startIdentityServers((entry) => {
  if (entry.kind?.startsWith("priority-authored")) {
    return {
      status: 200,
      headers: {
        "content-type": "text/plain",
        "access-control-allow-origin": "*",
        "access-control-allow-methods": "GET, OPTIONS",
        "access-control-allow-headers": "priority",
      },
      body: "ok",
    };
  }
  const reply = batteryRoute(entry, servers.origins);
  if (entry.kind === "nav") {
    reply.body = reply.body.replace(
      'window[Symbol.for("batteryDone")] = true;',
      `await step(() => fetch('${servers.origins.A}/t/chrome/k/priority-authored-h2', {headers:{priority:'u=0'}}).then(r=>r.text()));
       await step(() => fetch('${servers.origins.B}/t/chrome/k/priority-authored-h1', {headers:{priority:'u=0'}}).then(r=>r.text()));
       window[Symbol.for("batteryDone")] = true;`,
    );
  }
  return reply;
});
try {
  const run = await runChrome(chrome, servers);
  const result = {
    schemaVersion: 1,
    browser: run.browser,
    collectedAt: new Date().toISOString(),
    collectorSha256: createHash("sha256")
      .update(readFileSync(new URL(import.meta.url)))
      .digest("hex"),
    note: "Localhost-only authored Priority:u=0 fetch over negotiated HTTP/2 and HTTP/1.",
    requests: servers.requests
      .filter((entry) => entry.kind?.startsWith("priority-authored"))
      .map((entry) => normalizeRequest(entry, servers.origins)),
  };
  writeFileSync(output, `${JSON.stringify(result, null, 2)}\n`);
  console.log(JSON.stringify({ output, requests: result.requests.length }));
} finally {
  await servers.close();
}

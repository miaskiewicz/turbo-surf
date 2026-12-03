import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
// A held stylesheet distinguishes network admission from script execution.
import { createServer } from "node:http";
import { cdpConnection } from "./cdp-connection.mjs";
const [executable, output] = process.argv.slice(2);
if (!executable || !output) throw Error("usage: invalid-module-url-chrome.mjs <chrome> <output>");
const html = `<script>globalThis.events=[]</script>
<svg><script type="module" src="http://["></script></svg>
<script type="module">events.push('inline')</script>
<script type="module" src="http://[" onerror="events.push('invalid')"></script>
<script type="module" src="data:text/javascript,events.push('data')"></script>`;
const server = createServer((request, response) => {
  response.writeHead(200, { "content-type": "text/html" });
  response.end(html);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const profile = mkdtempSync("/tmp/turbo-classic-fetch-");
const chrome = spawn(
  executable,
  [
    "--headless=new",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--no-proxy-server",
    "--disable-background-networking",
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", "pipe"] },
);
let stderr = "",
  socket,
  cdp;
chrome.stderr.on("data", (data) => (stderr += data));
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(predicate) {
  for (let i = 0; i < 600; i++) {
    if (predicate()) return;
    await pause(50);
  }
  throw Error("control timed out");
}
try {
  await until(() => /DevTools listening on/.test(stderr));
  socket = new WebSocket(/DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)[1]);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  cdp = cdpConnection(socket, () => {}, 30000);
  const browser = await cdp.call("Browser.getVersion");
  const { targetId } = await cdp.call("Target.createTarget", {
    url: `http://127.0.0.1:${server.address().port}/`,
  });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Runtime.enable", {}, sessionId);
  const evaluate = async (expression) => {
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, returnByValue: true },
      sessionId,
    );
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  let results;
  for (let turn = 0; turn < 100; turn++) {
    results = await evaluate("globalThis.events||[]");
    if (results.length === 3) break;
    await pause(20);
  }
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  writeFileSync(
    output,
    JSON.stringify(
      {
        browser,
        sourceSha256: sha(readFileSync(new URL(import.meta.url))),
        executableSha256: sha(readFileSync(executable)),
        html,
        results,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(JSON.stringify({ results }));
} finally {
  try {
    await cdp?.call("Browser.close");
  } catch {}
  socket?.close();
  chrome.kill();
  server.closeAllConnections();
  server.close();
  await pause(100);
  rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

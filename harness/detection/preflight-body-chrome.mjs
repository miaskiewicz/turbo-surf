// A held OPTIONS body tests when CORS admits the actual request.
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { cdpConnection } from "./cdp-connection.mjs";
const [executable, output] = process.argv.slice(2);
if (!executable || !output) throw Error("usage: preflight-body-chrome.mjs <chrome> <output>");
let preflight,
  released = false,
  putBeforeBody = false;
const requests = [];
const server = createServer((request, response) => {
  requests.push(request.method);
  response.setHeader("access-control-allow-origin", "*");
  response.setHeader("access-control-allow-methods", "PUT");
  if (request.method === "OPTIONS") {
    preflight = response;
    response.writeHead(200, { "content-type": "text/plain", "content-length": "4" });
    response.flushHeaders();
    return;
  }
  putBeforeBody = !released;
  response.end("done");
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const html = `<!doctype html><script>fetch('http://127.0.0.1:${server.address().port}/resource',{method:'PUT',body:'abc'}).then(r=>r.text()).then(value=>globalThis.result=value).catch(error=>globalThis.failure=String(error));</script>`;
const pageServer = createServer((_request, response) => {
  response.setHeader("content-type", "text/html");
  response.end(html);
});
await new Promise((resolve) => pageServer.listen(0, "127.0.0.1", resolve));
const profile = mkdtempSync("/tmp/turbo-preflight-body-");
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
    url: `http://127.0.0.1:${pageServer.address().port}/`,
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
  await until(() => preflight);
  await pause(500);
  const resultBeforeBody = await evaluate(
    "({result:globalThis.result,failure:globalThis.failure})",
  );
  released = true;
  preflight.end("body");
  await until(() => requests.includes("PUT"));
  await pause(100);
  const result = await evaluate("({result:globalThis.result,failure:globalThis.failure})");
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  writeFileSync(
    output,
    JSON.stringify(
      {
        browser,
        sourceSha256: sha(readFileSync(new URL(import.meta.url))),
        executableSha256: sha(readFileSync(executable)),
        html,
        putBeforeBody,
        resultBeforeBody,
        result,
        requests,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(JSON.stringify({ putBeforeBody, resultBeforeBody, result, requests }));
} finally {
  try {
    await cdp?.call("Browser.close");
  } catch {}
  socket?.close();
  chrome.kill();
  pageServer.closeAllConnections();
  pageServer.close();
  server.closeAllConnections();
  server.close();
  await pause(100);
  rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

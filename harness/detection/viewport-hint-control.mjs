// Localhost-only Chrome viewport client-hint control.
import { fileURLToPath } from "node:url";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { cdpConnection } from "./cdp-connection.mjs";
const acceptCH = "sec-ch-viewport-width, sec-ch-viewport-height";
const rows = [];
const server = createServer((req, res) => {
  const id = new URL(req.url, "http://localhost").searchParams.get("case");
  if (id)
    rows.push({
      id,
      method: req.method,
      headers: Array.from({ length: req.rawHeaders.length / 2 }, (_, i) =>
        req.rawHeaders.slice(i * 2, i * 2 + 2),
      ),
    });
  res.writeHead(200, {
    "content-type": id ? "application/json" : "text/html",
    "access-control-allow-origin": "*",
    ...(acceptCH ? { "accept-ch": acceptCH } : {}),
  });
  res.end(id ? "{}" : "<!doctype html><title>header oracle</title>");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;
const profile = mkdtempSync("/tmp/turbo-surf-v088-header-oracle-");
const flags = [
  ...(process.env.ORACLE_PROFILE_LANGUAGE
    ? ["--disable-features=ReduceAcceptLanguage,ReduceAcceptLanguageHTTP"]
    : []),
  ...(process.env.ORACLE_HEADED ? ["--headed"] : []),
  "--remote-debugging-port=0",
  `--user-data-dir=${profile}`,
  "--disable-background-networking",
  "--no-proxy-server",
  "about:blank",
];
const chrome = spawn(
  fileURLToPath(new URL("../../scripts/agent/oracle.sh", import.meta.url)),
  flags,
  {
    env: {
      ...process.env,
      ...(process.env.CHROME_ORACLE ? { TURBO_CHROME_HEADLESS: process.env.CHROME_ORACLE } : {}),
    },
    stdio: ["ignore", "ignore", "pipe"],
  },
);
let stderr = "";
chrome.stderr.on("data", (data) => (stderr += data));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let socket, cdp;
async function waitEndpoint(remaining = 800) {
  const endpoint = /DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)?.[1];
  if (endpoint) return endpoint;
  if (!remaining) throw Error(`Chrome did not start: ${stderr.slice(-1000)}`);
  await sleep(25);
  return waitEndpoint(remaining - 1);
}
try {
  const endpoint = await waitEndpoint();
  socket = new WebSocket(endpoint);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });
  cdp = cdpConnection(socket, () => {}, 30000);
  const version = await cdp.call("Browser.getVersion");
  const { targetId } = await cdp.call("Target.createTarget", { url: origin });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Runtime.enable", {}, sessionId);
  const evaluate = async (expression) => {
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      sessionId,
    );
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  const cases = [];
  for (const [id, width, height] of [
    ["first", 731, 419],
    ["resized", 997, 601],
  ]) {
    await cdp.call(
      "Emulation.setDeviceMetricsOverride",
      { width, height, deviceScaleFactor: 1, mobile: false },
      sessionId,
    );
    if (id === "first")
      await evaluate("Object.defineProperty(window,'innerWidth',{value:42});true");
    await evaluate(`fetch('/?case=${id}').then(r=>r.text())`);
    cases.push({ id, width, height });
  }
  await evaluate(
    "new Promise(resolve=>{const f=document.createElement('iframe');f.id='child';f.style='width:321px;height:123px;border:0';f.src='/frame';f.onload=()=>resolve(true);document.body.appendChild(f);})",
  );
  await evaluate(
    "document.getElementById('child').contentWindow.fetch('/?case=child').then(r=>r.text())",
  );
  cases.push({ id: "child", width: 321, height: 123 });
  await evaluate(
    "new Promise(resolve=>{const f=document.createElement('iframe');f.id='srcdoc';f.srcdoc='<!doctype html><body>child';f.onload=()=>resolve(true);document.body.appendChild(f);})",
  );
  await evaluate(
    "document.getElementById('srcdoc').contentWindow.fetch('/?case=srcdoc').then(r=>r.text())",
  );
  cases.push({ id: "srcdoc", width: null, height: null });
  writeFileSync(
    process.env.ORACLE_OUTPUT || "/tmp/turbo-surf-viewport-hints.json",
    JSON.stringify(
      {
        browser: version,
        accept_ch: acceptCH,
        origin,
        flags: flags.map((f) => (f.startsWith("--user-data-dir=") ? "--user-data-dir=<fresh>" : f)),
        cases,
        rows,
      },
      null,
      2,
    ) + "\n",
  );
} finally {
  cdp?.close();
  socket?.close();
  chrome.kill("SIGTERM");
  server.closeAllConnections();
  server.close();
  await sleep(1000);
  rmSync(profile, { recursive: true, force: true });
}

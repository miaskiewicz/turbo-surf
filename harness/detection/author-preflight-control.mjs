// Loopback Chrome control: real CORS preflight followed by authored PUT headers.
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { cdpConnection } from "./cdp-connection.mjs";

const cases = [
  {
    id: "battery",
    headers: [
      ["Content-Type", "application/json"],
      ["X-Battery", "1"],
    ],
  },
  {
    id: "collision-growth",
    headers: Array.from({ length: 24 }, (_, i) => [`X-Key-${i}`, String(i)]),
  },
  {
    id: "long-token",
    headers: [
      [`X-${"long-token-".repeat(12)}`, "1"],
      ["X-Short", "2"],
    ],
  },
  {
    id: "overrides",
    headers: [
      ["Accept", "custom/type"],
      ["Accept-Language", "fr"],
      ["Priority", "u=0"],
      ["X-Zeta", "z"],
      ["X-Alpha", "a"],
    ],
  },
];
const requests = [];
const target = createServer((req, res) => {
  const id = new URL(req.url, "http://localhost").pathname.slice(1);
  let body = "";
  req.on("data", (part) => {
    body += part;
  });
  req.on("end", () => {
    requests.push({
      id,
      method: req.method,
      headers: Array.from({ length: req.rawHeaders.length / 2 }, (_, i) =>
        req.rawHeaders.slice(i * 2, i * 2 + 2),
      ),
      body,
    });
    res.writeHead(200, {
      "access-control-allow-origin": "*",
      "access-control-allow-methods": "PUT",
      "access-control-allow-headers": req.headers["access-control-request-headers"] || "*",
      "cache-control": "no-store",
      "content-type": "text/plain",
    });
    res.end("ok");
  });
});
const source = createServer((_req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end("<!doctype html><title>author preflight control</title>");
});
await Promise.all(
  [source, target].map(
    (server) => new Promise((resolve) => server.listen(0, "127.0.0.1", resolve)),
  ),
);
const sourceOrigin = `http://127.0.0.1:${source.address().port}`;
const targetOrigin = `http://localhost:${target.address().port}`;
const profile = mkdtempSync("/tmp/turbo-surf-author-preflight-");
const flags = [
  "--disable-features=ReduceAcceptLanguage,ReduceAcceptLanguageHTTP",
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
chrome.stderr.on("data", (part) => {
  stderr += part;
});
let socket, cdp;
try {
  const deadline = Date.now() + 20000;
  let endpoint;
  while (!(endpoint = /DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)?.[1])) {
    if (Date.now() >= deadline) throw Error(`Chrome did not start: ${stderr.slice(-1000)}`);
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  socket = new WebSocket(endpoint);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });
  cdp = cdpConnection(socket, () => {}, 30000);
  const browser = await cdp.call("Browser.getVersion");
  const { targetId } = await cdp.call("Target.createTarget", { url: sourceOrigin });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Runtime.enable", {}, sessionId);
  for (const test of cases) {
    const expression = `fetch(${JSON.stringify(`${targetOrigin}/${test.id}`)},{method:'PUT',body:'{}',headers:${JSON.stringify(test.headers)}}).then(r=>r.text())`;
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      sessionId,
    );
    if (result.exceptionDetails || result.result?.value !== "ok")
      throw Error(JSON.stringify(result));
  }
  writeFileSync(
    process.env.ORACLE_OUTPUT || "/tmp/author_preflight_chrome156.json",
    JSON.stringify(
      {
        browser,
        recorderSha256: createHash("sha256")
          .update(readFileSync(fileURLToPath(import.meta.url)))
          .digest("hex"),
        flags: flags.map((flag) =>
          flag.startsWith("--user-data-dir=") ? "--user-data-dir=<fresh>" : flag,
        ),
        sourceOrigin,
        targetOrigin,
        cases,
        requests,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(JSON.stringify({ browser, requests: requests.length }));
} finally {
  cdp?.close();
  socket?.close();
  chrome.kill("SIGTERM");
  source.closeAllConnections();
  target.closeAllConnections();
  source.close();
  target.close();
  await new Promise((resolve) => setTimeout(resolve, 500));
  rmSync(profile, { recursive: true, force: true });
}

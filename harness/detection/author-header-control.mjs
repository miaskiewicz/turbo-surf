// Localhost-only Chrome control for authored HTTP header ordering.
import { fileURLToPath } from "node:url";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { cdpConnection } from "./cdp-connection.mjs";
const acceptCH = process.env.ORACLE_ACCEPT_CH;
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
  const cases = [
    ["fetch-empty", []],
    [
      "fetch-priority",
      [
        ["Priority", "u=0"],
        ["Accept", "custom/a"],
        ["X-Zeta", "z"],
        ["X-Alpha", "a"],
      ],
    ],
    [
      "xhr-priority",
      [
        ["Priority", "u=0"],
        ["Accept", "custom/a"],
        ["X-Zeta", "z"],
        ["X-Alpha", "a"],
      ],
    ],
    [
      "nocors-language",
      [
        ["Accept-Language", "fr"],
        ["Content-Type", "text/plain"],
      ],
    ],
    [
      "fetch-numeric",
      [
        ["17", "a"],
        ["2", "b"],
        ["9", "c"],
        ["1", "d"],
        ["__proto__", "e"],
        ["constructor", "f"],
      ],
    ],
    [
      "fetch-numeric-reverse",
      [
        ["constructor", "f"],
        ["__proto__", "e"],
        ["1", "d"],
        ["9", "c"],
        ["2", "b"],
        ["17", "a"],
      ],
    ],
    [
      "xhr-numeric",
      [
        ["17", "a"],
        ["2", "b"],
        ["9", "c"],
        ["1", "d"],
        ["__proto__", "e"],
        ["constructor", "f"],
      ],
    ],
    [
      "xhr-numeric-reverse",
      [
        ["constructor", "f"],
        ["__proto__", "e"],
        ["1", "d"],
        ["9", "c"],
        ["2", "b"],
        ["17", "a"],
      ],
    ],
    ["fetch-battery", [["X-Battery", "1"]]],
    [
      "fetch-zab",
      [
        ["X-Zeta", "z"],
        ["X-Alpha", "a"],
        ["X-Battery", "b"],
      ],
    ],
    [
      "fetch-baz",
      [
        ["X-Battery", "b"],
        ["X-Alpha", "a"],
        ["X-Zeta", "z"],
      ],
    ],
    [
      "fetch-content",
      [
        ["Content-Type", "application/json"],
        ["X-Battery", "b"],
      ],
    ],
    [
      "fetch-overrides",
      [
        ["Accept", "custom/accept"],
        ["Accept-Language", "fr"],
        ["Cache-Control", "no-store"],
        ["X-Battery", "b"],
      ],
    ],
    [
      "fetch-small",
      [
        ["A", "a"],
        ["B", "b"],
        ["C", "c"],
        ["D", "d"],
        ["E", "e"],
        ["F", "f"],
        ["G", "g"],
        ["H", "h"],
      ],
    ],
    [
      "fetch-small-reverse",
      [
        ["H", "h"],
        ["G", "g"],
        ["F", "f"],
        ["E", "e"],
        ["D", "d"],
        ["C", "c"],
        ["B", "b"],
        ["A", "a"],
      ],
    ],
    ["fetch-large", Array.from({ length: 24 }, (_, i) => [`X-Key-${i}`, String(i)])],
    [
      "fetch-large-reverse",
      Array.from({ length: 24 }, (_, i) => [`X-Key-${23 - i}`, String(23 - i)]),
    ],
    [
      "post-json",
      [
        ["X-Battery", "b"],
        ["Content-Type", "application/json"],
      ],
    ],
    ["post-text", [["X-Battery", "b"]]],
    [
      "xhr-zab",
      [
        ["X-Zeta", "z"],
        ["X-Alpha", "a"],
        ["X-Battery", "b"],
      ],
    ],
    [
      "xhr-baz",
      [
        ["X-Battery", "b"],
        ["X-Alpha", "a"],
        ["X-Zeta", "z"],
      ],
    ],
    ["xhr-large", Array.from({ length: 24 }, (_, i) => [`X-Key-${i}`, String(i)])],
    [
      "xhr-large-reverse",
      Array.from({ length: 24 }, (_, i) => [`X-Key-${23 - i}`, String(23 - i)]),
    ],
  ];
  await cases.reduce(async (previous, [id, pairs]) => {
    await previous;
    const expression = id.startsWith("xhr")
      ? `new Promise((resolve,reject)=>{const x=new XMLHttpRequest();x.open('GET',${JSON.stringify(origin + "/?case=" + id)});for(const [k,v] of ${JSON.stringify(pairs)})x.setRequestHeader(k,v);x.onload=()=>resolve(x.status);x.onerror=reject;x.send();})`
      : `fetch(${JSON.stringify(origin + "/?case=" + id)},{headers:${JSON.stringify(pairs)}${id.startsWith("nocors") ? ",mode:'no-cors'" : ""}${id.startsWith("post") ? ",method:'POST',body:'{}'" : ""}}).then(r=>r.text())`;
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      sessionId,
    );
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
  }, Promise.resolve());
  const result = {
    browser: version,
    accept_ch: acceptCH,
    origin,
    flags: flags.map((f) => (f.startsWith("--user-data-dir=") ? "--user-data-dir=<fresh>" : f)),
    cases: cases.map(([id, headers]) => ({ id, headers })),
    rows,
  };
  writeFileSync(
    process.env.ORACLE_OUTPUT || "/tmp/turbo-surf-author-headers.json",
    JSON.stringify(result, null, 2) + "\n",
  );
  for (const row of rows) console.log(row.id, JSON.stringify(row.headers.map(([k]) => k)));
} finally {
  cdp?.close();
  socket?.close();
  chrome.kill("SIGTERM");
  server.closeAllConnections();
  server.close();
  await sleep(1000);
  rmSync(profile, { recursive: true, force: true });
}

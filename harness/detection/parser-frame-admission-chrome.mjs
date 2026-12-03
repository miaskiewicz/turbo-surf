import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
// A held stylesheet distinguishes network admission from script execution.
import { createServer } from "node:http";
import { cdpConnection } from "./cdp-connection.mjs";
const [executable, output] = process.argv.slice(2);
if (!executable || !output)
  throw Error("usage: parser-frame-admission-chrome.mjs <chrome> <output>");
const html =
  "<!doctype html><body><div id=q>target</div><link rel=stylesheet href=/style><script src=/script></script><script type=module src=/module></script><script nomodule>globalThis.legacyClassicRan=true</script><script>globalThis.secondClassicRan=true</script><img id=pic src=/image onload=\"globalThis.imageAfterClassic=!!(globalThis.classicRan&&globalThis.secondClassicRan)\"><iframe src=/frame></iframe><script>results.push('after')</script>";
const imageBase64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
let sheet,
  styleReleased = false,
  scriptBeforeStyle = false,
  moduleBeforeStyle = false,
  executedBeforeStyle = false;
const requests = [];
const server = createServer((request, response) => {
  const path = request.url;
  requests.push(path);
  if (path === "/style") {
    sheet = response;
    return;
  }
  if (path === "/image") {
    response.writeHead(200, { "content-type": "image/png" });
    response.end(Buffer.from(imageBase64, "base64"));
    return;
  }
  if (path === "/script") {
    scriptBeforeStyle = !styleReleased;
    response.writeHead(200, { "content-type": "text/javascript" });
    response.end(
      "globalThis.classicRan=true;globalThis.results=[getComputedStyle(document.getElementById('q')).color];fetch('/ran');",
    );
    return;
  }
  if (path === "/module") {
    moduleBeforeStyle = !styleReleased;
    response.writeHead(200, { "content-type": "text/javascript", "cache-control": "no-store" });
    response.end("results.push('module');fetch('/module-ran');");
    return;
  }
  if (path === "/module-ran") executedBeforeStyle = !styleReleased;
  response.writeHead(200, { "content-type": path === "/" ? "text/html" : "text/plain" });
  response.end(path === "/" ? html : "ok");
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
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(predicate, attempts = 600) {
  if (predicate()) return;
  if (!attempts) throw Error("control timed out");
  await pause(50);
  return until(predicate, attempts - 1);
}
try {
  await until(() => /DevTools listening on/.test(stderr));
  socket = new WebSocket(/DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)[1]);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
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
  await until(() => sheet && requests.includes("/script") && requests.includes("/module"));
  await pause(100);
  const iframeBeforeStyle = requests.includes("/frame");
  const imageBeforeStyle = requests.includes("/image");
  const ranWhileStyleHeld = await evaluate("typeof results !== 'undefined'");
  styleReleased = true;
  sheet.writeHead(200, { "content-type": "text/css" });
  sheet.end("#q {color:rgb(12,34,56)}");
  await until(() => requests.includes("/module-ran") && requests.includes("/frame"));
  const results = await evaluate("results");
  await pause(100);
  const imageAfterClassic = await evaluate("globalThis.imageAfterClassic");
  const secondClassicRan = await evaluate("!!globalThis.secondClassicRan");
  const legacyClassicRan = await evaluate("!!globalThis.legacyClassicRan");
  writeFileSync(
    output,
    JSON.stringify(
      {
        browser,
        sourceSha256: sha(readFileSync(new URL(import.meta.url))),
        executableSha256: sha(readFileSync(executable)),
        html,
        scriptBeforeStyle,
        moduleBeforeStyle,
        ranWhileStyleHeld,
        iframeBeforeStyle,
        imageBeforeStyle,
        imageAfterClassic,
        secondClassicRan,
        legacyClassicRan,
        imageBase64,
        executedBeforeStyle,
        results,
        requests,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(
    JSON.stringify({ scriptBeforeStyle, ranWhileStyleHeld, executedBeforeStyle, results }),
  );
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

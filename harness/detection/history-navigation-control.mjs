// History/navigation control: drives the frozen Chrome oracle against a loopback
// HTTPS server over CDP and records the REAL method a reload re-issues after a
// pushState/replaceState entry versus a same-document hash change. This grounds
// the retained-history claim in MCP-RETAINED-PAGES.md with an actual capture
// instead of citing a 156 recording.
//
//   node harness/detection/history-navigation-control.mjs <chrome> [out.json]
//
// The server runs only on loopback; the oracle trusts its cert via the SPKI list.
import { spawn } from "node:child_process";
import { createServer } from "node:https";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { mkdtempSync } from "node:fs";
import { loopbackCertificate } from "./identity-server.mjs";
import { cdpConnection } from "./cdp-connection.mjs";

const [executable, output] = process.argv.slice(2);
if (!executable) throw Error("usage: history-navigation-control.mjs <chrome> [out.json]");

const PAGE = "<!doctype html><title>history control</title>";
const FORM = (action) =>
  `<!doctype html><title>form</title><form id=f method=POST action=${action}>` +
  `<input name=field value=1></form>`;

function startServer(certificate) {
  const requests = [];
  const server = createServer({ key: certificate.key, cert: certificate.cert }, (req, res) => {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      requests.push({ method: req.method, path: req.url, body: Buffer.concat(chunks).length });
      res.writeHead(200, { "content-type": "text/html" });
      res.end(req.url.startsWith("/form") ? FORM(req.url.replace("/form", "/posted")) : PAGE);
    });
  });
  return new Promise((resolve) =>
    server.listen(0, "127.0.0.1", () =>
      resolve({ requests, port: server.address().port, close: () => server.close() }),
    ),
  );
}

async function launchOracle(executable, certificate, url) {
  const profile = mkdtempSync("/tmp/turbo-history-control-");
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
      `--ignore-certificate-errors-spki-list=${certificate.spki}`,
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let stderr = "";
  chrome.stderr.on("data", (data) => (stderr += data));
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  for (let i = 0; i < 600 && !/DevTools listening on/.test(stderr); i++) await pause(50);
  const socket = new WebSocket(/DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)[1]);
  await new Promise((resolve, reject) => ((socket.onopen = resolve), (socket.onerror = reject)));
  const cdp = cdpConnection(socket, () => {}, 30000);
  const browser = await cdp.call("Browser.getVersion");
  const { targetId } = await cdp.call("Target.createTarget", { url });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Page.enable", {}, sessionId);
  await cdp.call("Runtime.enable", {}, sessionId);
  return { cdp, sessionId, browser, close: () => (socket.close(), chrome.kill()) };
}

export async function captureHistoryControl(executable) {
  const certificate = loopbackCertificate();
  const server = await startServer(certificate);
  const base = `https://127.0.0.1:${server.port}`;
  const oracle = await launchOracle(executable, certificate, `${base}/form?a`);
  const { cdp, sessionId } = oracle;
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const until = async (predicate) => {
    for (let i = 0; i < 400; i++) {
      if (predicate()) return true;
      await pause(25);
    }
    return false;
  };
  const evaluate = async (expression) => {
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise: true },
      sessionId,
    );
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  const methodFor = (path) =>
    server.requests.filter((row) => row.path.split("#")[0] === path).map((row) => row.method);

  try {
    await until(() => server.requests.some((row) => row.path === "/form?a"));

    // 1) In-document pushState/replaceState effects (no network).
    const api = await evaluate(
      `(() => { const before = history.length; history.pushState({a:1}, '', '/pushed');` +
        ` const afterPush = { href: location.pathname + location.search, length: history.length };` +
        ` history.replaceState({b:2}, '', '/replaced');` +
        ` const afterReplace = { href: location.pathname + location.search, length: history.length };` +
        ` return { before, afterPush, afterReplace }; })()`,
    );

    // 2) popstate fires on same-document traversal.
    const popstate = await evaluate(
      `new Promise((resolve) => { let seen = false;` +
        ` addEventListener('popstate', () => { seen = true; }, { once: true });` +
        ` history.pushState({}, '', '/step2'); history.back();` +
        ` setTimeout(() => resolve({ popstate: seen, href: location.pathname }), 150); })`,
    );

    // 3) POST, then pushState, then reload -> method the server re-issues.
    await evaluate(`document.getElementById('f').submit()`);
    await until(() => methodFor("/posted").length > 0);
    await evaluate(`history.pushState({}, '', '/pushed-after-post')`);
    await cdp.call("Page.reload", { ignoreCache: true }, sessionId);
    await until(() => methodFor("/pushed-after-post").length > 0);
    const pushReloadMethod = methodFor("/pushed-after-post");

    // 4) POST, then same-document hash change, then reload -> method re-issued.
    await cdp.call("Page.navigate", { url: `${base}/form?b` }, sessionId);
    await until(() => server.requests.some((row) => row.path === "/form?b"));
    await evaluate(`document.getElementById('f').submit()`);
    await until(() => methodFor("/posted?b").length > 0 || methodFor("/posted").length > 1);
    const postedHashPath = server.requests.filter((r) => r.method === "POST").at(-1).path;
    await evaluate(`location.hash = 'frag'`);
    const before = methodFor(postedHashPath).length;
    await cdp.call("Page.reload", { ignoreCache: true }, sessionId);
    await until(() => methodFor(postedHashPath).length > before);
    const hashReloadMethod = methodFor(postedHashPath);

    return {
      browser: oracle.browser.product,
      jsVersion: oracle.browser.jsVersion,
      pushState: api,
      popstate,
      pushEntryReloadMethods: pushReloadMethod,
      hashChangeReloadMethods: hashReloadMethod,
      requests: server.requests,
    };
  } finally {
    oracle.close();
    server.close();
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const data = await captureHistoryControl(executable);
  const source = readFileSync(new URL(import.meta.url)).toString();
  data.collectorSha256 = createHash("sha256").update(source).digest("hex");
  const json = JSON.stringify(data, null, 2);
  if (output) writeFileSync(output, json + "\n");
  console.log(json);
  process.exit(0);
}

// Native server barriers prove font admission without page timers or layout reads.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cdpConnection } from "./cdp-connection.mjs";

const [chrome, output] = process.argv.slice(2);
if (!chrome || !output) throw Error("usage: font-resource-admission-chrome.mjs <chrome> <output>");
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const font = readFileSync(
  new URL("./fixtures/fonts/ibm-plex-mono/IBMPlexMono-Regular.woff2", import.meta.url),
);
const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
  "base64",
);
const css = "@font-face{font-family:Admission;src:url('font.woff2') format('woff2')}";
const html = (used) =>
  `<!doctype html><script>document.addEventListener('DOMContentLoaded',()=>fetch('parsed'));addEventListener('load',()=>window[Symbol.for('fontAdmissionDone')]=true)</script><link rel=stylesheet href=font.css><img src=image.png><p style='font-family:${used ? "Admission" : "serif"}'>font</p>`;
const cases = new Map(
  [true, false].map((used) => [
    used ? "used" : "unused",
    {
      used,
      parsed: false,
      imageReleased: false,
      fontBeforeImage: false,
      fontRequests: 0,
      requests: [],
    },
  ]),
);
function releaseImage(state) {
  state.imageReleased = true;
  state.imageResponse?.end(png);
  state.imageResponse = null;
}
function routeAsset(state, asset, response) {
  if (asset === "font.css") {
    response.setHeader("content-type", "text/css");
    if (state.parsed) response.end(css);
    else {
      response.flushHeaders();
      state.sheetResponse = response;
    }
  } else if (asset === "image.png") {
    response.setHeader("content-type", "image/png");
    if (state.imageReleased) response.end(png);
    else {
      response.flushHeaders();
      state.imageResponse = response;
    }
  } else if (asset === "parsed") {
    state.parsed = true;
    state.sheetResponse?.end(css);
    state.sheetResponse = null;
    if (!state.used) releaseImage(state);
    response.end("parsed");
  } else if (asset === "font.woff2") {
    state.fontRequests++;
    state.fontBeforeImage = !state.imageReleased;
    releaseImage(state);
    response.setHeader("content-type", "font/woff2");
    response.end(font);
  } else {
    response.statusCode = 404;
    response.end();
  }
}
const server = createServer((request, response) => {
  const [, name, asset] = request.url.split("/");
  const state = cases.get(name);
  if (!state) {
    response.statusCode = 404;
    response.end();
    return;
  }
  state.requests.push(asset || "page");
  response.setHeader("cache-control", "no-store");
  if (!asset) {
    response.setHeader("content-type", "text/html");
    response.end(html(state.used));
  } else routeAsset(state, asset, response);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;
const scratch = mkdtempSync(join(tmpdir(), "font-admission-chrome-"));
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(predicate, attempts = 500) {
  if (await predicate()) return;
  if (!attempts) throw Error("font admission control timed out");
  await pause(20);
  return until(predicate, attempts - 1);
}
let child, socket, cdp;
try {
  child = spawn(
    chrome,
    [
      "--remote-debugging-port=0",
      `--user-data-dir=${scratch}/profile`,
      "--no-first-run",
      "--no-default-browser-check",
      "--no-proxy-server",
      "--disable-background-networking",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let stderr = "";
  child.stderr.on("data", (bytes) => (stderr += bytes));
  await until(() => /DevTools listening on/.test(stderr));
  socket = new WebSocket(/DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)[1]);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });
  cdp = cdpConnection(socket, () => {}, 30000);
  const browser = await cdp.call("Browser.getVersion");
  const result = {};
  // Keep each case in the foreground until its load event.
  async function captureCases(entries) {
    const next = entries.next();
    if (next.done) return;
    const [name, state] = next.value;
    const { targetId } = await cdp.call("Target.createTarget", { url: `${base}/${name}/` });
    const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
    await cdp.call("Runtime.enable", {}, sessionId);
    await until(async () => {
      const read = await cdp.call(
        "Runtime.evaluate",
        { expression: "window[Symbol.for('fontAdmissionDone')]===true", returnByValue: true },
        sessionId,
      );
      return read.result.value === true;
    });
    const read = await cdp.call(
      "Runtime.evaluate",
      {
        expression:
          "({ready:document.readyState,faces:[...document.fonts].map(face=>face.status)})",
        returnByValue: true,
      },
      sessionId,
    );
    result[name] = {
      used: state.used,
      parsed: state.parsed,
      fontBeforeImage: state.fontBeforeImage,
      fontRequests: state.fontRequests,
      requests: state.requests,
      document: read.result.value,
    };
    if (state.fontRequests !== Number(state.used) || state.fontBeforeImage !== state.used)
      throw Error(`Unexpected admission: ${JSON.stringify(result[name])}`);
    await cdp.call("Target.closeTarget", { targetId });
    await captureCases(entries);
  }
  await captureCases(cases.entries());
  const proof = {
    sourceSha256: hash(readFileSync(new URL(import.meta.url))),
    fontSha256: hash(font),
    html: { used: html(true), unused: html(false) },
    css,
    browser,
    executableSha256: hash(readFileSync(chrome)),
    result,
  };
  writeFileSync(output, `${JSON.stringify(proof, null, 2)}\n`);
  console.log(JSON.stringify({ browser: browser.product, result }));
} finally {
  try {
    await cdp?.call("Browser.close");
  } catch {}
  socket?.close();
  child?.kill();
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  rmSync(scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

// Hold each response so priority choices do not depend on network timing.
import { createServer } from "node:http2";
import { createServer as createTlsServer } from "node:tls";
import { Duplex } from "node:stream";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { loopbackCertificate } from "./identity-server.mjs";
import { H2FrameTap } from "./identity-wire.mjs";
import { cdpConnection } from "./cdp-connection.mjs";
const [executable, output] = process.argv.slice(2);
if (!executable || !output) throw Error("usage: h2-priority-band-control.mjs <chrome> <output>");
class Tee extends Duplex {
  constructor(socket, tap) {
    super();
    this.socket = socket;
    this.encrypted = true;
    this.alpnProtocol = "h2";
    socket.on("data", (chunk) => {
      tap.push(chunk);
      if (!this.push(chunk)) socket.pause();
    });
    socket.on("end", () => this.push(null));
    socket.on("error", (error) => this.destroy(error));
    socket.on("close", () => this.destroy());
  }
  _read() {
    this.socket.resume();
  }
  _write(chunk, encoding, done) {
    this.socket.write(chunk, encoding, done);
  }
  _final(done) {
    this.socket.end(done);
  }
  _destroy(error, done) {
    this.socket.destroy();
    done(error);
  }
}
const certificate = loopbackCertificate();
const h2 = createServer();
const sessions = new Set(),
  connections = new Set(),
  sessionIds = new Map(),
  rows = [],
  taps = [];
h2.on("session", (session) => {
  sessionIds.set(session, sessions.size);
  sessions.add(session);
  session.on("error", () => {});
});
h2.on("stream", (stream, headers) => {
  const path = headers[":path"];
  rows.push({ path, connection: sessionIds.get(stream.session), streamId: stream.id });
  stream.on("error", () => {});
  if (path === "/" || path === "/favicon.ico") {
    stream.respond({ ":status": 200, "content-type": "text/html" });
    stream.end("<!doctype html><title>held priority bands</title>");
  }
});
const tls = createTlsServer(
  { key: certificate.key, cert: certificate.cert, ALPNProtocols: ["h2"] },
  (socket) => {
    connections.add(socket);
    const tap = new H2FrameTap();
    taps.push(tap);
    h2.emit("connection", new Tee(socket, tap));
  },
);
await new Promise((resolve) => tls.listen(0, "127.0.0.1", resolve));
const profile = mkdtempSync("/tmp/turbo-priority-control-");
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
    url: `https://127.0.0.1:${tls.address().port}/`,
  });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Runtime.enable", {}, sessionId);
  await until(() => rows.some((row) => row.path === "/"));
  await pause(100);
  const actions = [
    ["/medium1", "void fetch('/medium1')"],
    [
      "/high1",
      "{const l=document.createElement('link');l.rel='stylesheet';l.href='/high1';document.head.append(l)}",
    ],
    ["/medium2", "void fetch('/medium2')"],
    [
      "/high2",
      "{const l=document.createElement('link');l.rel='stylesheet';l.href='/high2';document.head.append(l)}",
    ],
    ["/medium3", "void fetch('/medium3')"],
  ];
  for (const [path, expression] of actions) {
    const result = await cdp.call(
      "Runtime.evaluate",
      { expression, awaitPromise: false },
      sessionId,
    );
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
    await until(() => rows.some((row) => row.path === path));
  }
  const requests = rows.map((row) => ({
    ...row,
    priority: taps[row.connection].frames.find(
      (frame) => frame.type === "HEADERS" && frame.streamId === row.streamId,
    )?.priority,
  }));
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  writeFileSync(
    output,
    JSON.stringify(
      {
        browser,
        sourceSha256: sha(readFileSync(new URL(import.meta.url))),
        executableSha256: sha(readFileSync(executable)),
        policy: "Responses remain open; each request is admitted before next action.",
        requests,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(JSON.stringify(requests));
} finally {
  try {
    await cdp?.call("Browser.close");
  } catch {}
  socket?.close();
  chrome.kill();
  for (const session of sessions) session.destroy();
  for (const connection of connections) connection.destroy();
  tls.close();
  await pause(100);
  rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

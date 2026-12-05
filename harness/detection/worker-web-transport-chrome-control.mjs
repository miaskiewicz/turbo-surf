// Run the shared HTTP/3 probe inside a real Chrome dedicated worker.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const { values } = parseArgs({
  options: { server: { type: "string" }, out: { type: "string" }, chrome: { type: "string" } },
});
if (!values.server || !values.out || !values.chrome)
  throw Error("Pass --server BINARY --out FIXTURE --chrome CHROME");
const peer = spawn(resolve(values.server), [], { stdio: ["ignore", "pipe", "inherit"] });
const lines = createInterface({ input: peer.stdout })[Symbol.asyncIterator]();
const config = JSON.parse((await lines.next()).value);
const http = createServer((_request, response) => response.end("<!doctype html>"));
await new Promise((done) => http.listen(0, "127.0.0.1", done));
const profile = mkdtempSync(join(tmpdir(), "surf-webtransport-oracle-"));
const chrome = spawn(
  join(root, "scripts/agent/oracle.sh"),
  ["--remote-debugging-pipe", `--user-data-dir=${profile}`, "about:blank"],
  {
    env: { ...process.env, TURBO_CHROME_HEADLESS: resolve(values.chrome) },
    stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"],
  },
);
const pending = new Map();
let nextId = 0;
let buffer = Buffer.alloc(0);
chrome.stdio[4].on("data", (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  for (let end = buffer.indexOf(0); end >= 0; end = buffer.indexOf(0)) {
    const message = JSON.parse(buffer.subarray(0, end));
    buffer = buffer.subarray(end + 1);
    const waiter = pending.get(message.id);
    if (!waiter) continue;
    pending.delete(message.id);
    clearTimeout(waiter.timer);
    if (message.error) waiter.reject(Error(JSON.stringify(message.error)));
    else waiter.resolve(message.result);
  }
});
const call = (method, params = {}, sessionId) =>
  new Promise((resolveCall, reject) => {
    const id = ++nextId;
    const timer = setTimeout(() => reject(Error(`${method} timed out`)), 30000);
    pending.set(id, { resolve: resolveCall, reject, timer });
    chrome.stdio[3].write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
  });
const sha = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");
try {
  const version = await call("Browser.getVersion");
  const { targetId } = await call("Target.createTarget", {
    url: `http://127.0.0.1:${http.address().port}/`,
  });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  await new Promise((done) => setTimeout(done, 500));
  const probe = join(here, "worker-web-transport-probe.js");
  const sessionProbe = join(here, "web-transport-session-probe.js");
  const expression = `globalThis.__workerWebTransportFixture=${JSON.stringify({ config, probe: readFileSync(sessionProbe, "utf8") })};\n${readFileSync(probe, "utf8")}`;
  const evaluated = await call(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true },
    sessionId,
  );
  if (evaluated.exceptionDetails) throw Error(JSON.stringify(evaluated.exceptionDetails));
  const observation = JSON.parse((await lines.next()).value);
  observation.origin = observation.origin.replace(/:\d+$/, ":<port>");
  const fixture = {
    browser: version.product,
    v8: version.jsVersion,
    probeSha256: sha(probe),
    sessionProbeSha256: sha(sessionProbe),
    collectorSha256: sha(fileURLToPath(import.meta.url)),
    serverSha256: sha(
      join(root, "rust/crates/turbo-surf-render/tests/support/web_transport_server.rs"),
    ),
    result: evaluated.result.value,
    server: observation,
  };
  writeFileSync(resolve(values.out), `${JSON.stringify(fixture, null, 2)}\n`);
  console.log(JSON.stringify({ browser: fixture.browser, result: fixture.result }));
} finally {
  const exited = once(chrome, "exit");
  chrome.kill();
  await exited;
  peer.kill();
  http.close();
  for (const waiter of pending.values()) clearTimeout(waiter.timer);
  rmSync(profile, { recursive: true, force: true, maxRetries: 10 });
}

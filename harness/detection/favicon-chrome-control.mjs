import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
const exe = process.env.CHROME_BIN;
if (!exe) throw new Error("set CHROME_BIN to a branded Chrome executable");
const profile = mkdtempSync("/private/tmp/icon-chrome-");
let requests = [];
const cases = {
  fallback: "",
  icon: '<link rel="icon" href="/icon.png">',
  two: '<link rel="icon" href="/one.png" sizes="16x16"><link rel="icon" href="/two.png" sizes="32x32">',
  sized:
    '<link rel="icon" href="/big.png" sizes="32x32"><link rel="icon" href="/small.png" sizes="16x16">',
  media:
    '<link rel="icon" href="/excluded.png" media="not all"><link rel="icon" href="/included.png" media="all">',
  media_only_not: '<link rel="icon" href="/excluded.png" media="not all">',
  media_last_not:
    '<link rel="icon" href="/included.png" media="all"><link rel="icon" href="/excluded.png" media="not all">',
  unsupported: '<link rel="icon" href="/unknown.bin" type="image/not-real">',
  shortcut: '<link rel="shortcut icon" href="/shortcut.ico">',
  invalid: '<link rel="apple-touch-icon" href="/touch.png">',
  frame: '<iframe src="/child"></iframe>',
  child: '<link rel="icon" href="/child-icon.png">',
  data: '<link rel="icon" href="data:image/png;base64,iVBORw0KGgo=">',
  bad: '<link rel="icon" href="javascript:alert(1)">',
  missing: '<link rel="icon" href="/missing.png">',
  relative: '<base href="/assets/"><link rel="icon" href="relative.png">',
};
const png = readFileSync(
  new URL("../../rust/crates/turbo-surf-mcp/src/fixtures/snapshot-red.png", import.meta.url),
);
const server = createServer((req, res) => {
  requests.push({ path: req.url, headers: req.headers });
  const path = new URL(req.url, "http://x").pathname.slice(1);
  if (path in cases) {
    res.setHeader("content-type", "text/html");
    res.end("<!doctype html><head>" + cases[path] + "</head><body>test</body>");
  } else if (path === "missing.png") {
    res.writeHead(404);
    res.end();
  } else {
    res.setHeader("content-type", "image/png");
    res.setHeader("cache-control", "no-store");
    res.end(png);
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const child = spawn(
  exe,
  [
    "--headless=new",
    "--remote-debugging-port=0",
    "--no-first-run",
    "--no-default-browser-check",
    "--use-mock-keychain",
    "--password-store=basic",
    `--user-data-dir=${profile}`,
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", "pipe"] },
);
let err = "";
child.stderr.on("data", (d) => (err += d));
try {
  let port;
  for (let i = 0; i < 100; i++) {
    try {
      port = readFileSync(profile + "/DevToolsActivePort", "utf8").split("\n")[0];
      break;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  if (!port) throw Error(err);
  const tabs = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(tabs.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener("open", r, { once: true }));
  let id = 0;
  const pending = new Map();
  ws.onmessage = (e) => {
    const x = JSON.parse(e.data);
    if (x.id) {
      pending.get(x.id)?.(x);
      pending.delete(x.id);
    }
  };
  const send = (method, params = {}) =>
    new Promise((r) => {
      const n = ++id;
      pending.set(n, r);
      ws.send(JSON.stringify({ id: n, method, params }));
    });
  let out = {
    sourceSha256: createHash("sha256")
      .update(readFileSync(new URL(import.meta.url)))
      .digest("hex"),
    imageSha256: createHash("sha256").update(png).digest("hex"),
    version: (await send("Browser.getVersion")).result,
    sha256: createHash("sha256").update(readFileSync(exe)).digest("hex"),
    cases: {},
  };
  for (const name of [
    "fallback",
    "icon",
    "two",
    "sized",
    "media",
    "media_only_not",
    "media_last_not",
    "unsupported",
    "shortcut",
    "invalid",
    "frame",
    "data",
    "bad",
    "missing",
    "relative",
  ]) {
    requests = [];
    await send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/${name}` });
    await new Promise((r) => setTimeout(r, 1500));
    out.cases[name] = requests;
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  }
  writeFileSync(
    process.env.ICON_CONTROL_OUT || "/private/tmp/favicon-chrome-control.json",
    JSON.stringify(out, null, 2),
  );
  console.log(
    JSON.stringify(
      {
        version: out.version,
        sha256: out.sha256,
        cases: Object.fromEntries(
          Object.entries(out.cases).map(([k, v]) => [k, v.map((x) => x.path)]),
        ),
      },
      null,
      2,
    ),
  );
  ws.close();
} finally {
  child.kill();
  server.close();
}

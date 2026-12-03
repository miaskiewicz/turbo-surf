import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { createHash } from "node:crypto";
import { cdpConnection } from "./cdp-connection.mjs";
const [executable, output] = process.argv.slice(2);
if (!executable || !output)
  throw new Error("usage: held-modifiers-chrome-control.mjs <chrome> <output>");
const probe = readFileSync(new URL("./held-modifiers-probe.js", import.meta.url), "utf8");
const html =
  '<body style="margin:0"><button id=t style="position:absolute;left:10px;top:10px;width:100px;height:40px">target</button><input id=q style="position:absolute;top:70px">';
const server = createServer((req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end(html);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const profile = mkdtempSync("/tmp/turbo-held-modifiers-");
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
let stderr = "";
chrome.stderr.on("data", (d) => (stderr += d));
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let socket, cdp;
try {
  let endpoint;
  for (let i = 0; i < 600 && !endpoint; i++) {
    endpoint = /DevTools listening on (ws:\/\/[^\s]+)/.exec(stderr)?.[1];
    if (!endpoint) await pause(50);
  }
  if (!endpoint) throw Error("Chrome startup failed");
  socket = new WebSocket(endpoint);
  await new Promise((ok, no) => {
    socket.onopen = ok;
    socket.onerror = no;
  });
  cdp = cdpConnection(socket, () => {}, 30000);
  const browser = await cdp.call("Browser.getVersion");
  const { targetId } = await cdp.call("Target.createTarget", {
    url: `http://127.0.0.1:${server.address().port}/`,
  });
  const { sessionId } = await cdp.call("Target.attachToTarget", { targetId, flatten: true });
  await cdp.call("Runtime.enable", {}, sessionId);
  const evaluate = async (expression) => {
    const r = await cdp.call(
      "Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise: true },
      sessionId,
    );
    if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
  for (let i = 0; i < 100; i++) {
    if (await evaluate('Boolean(document.querySelector("#t"))')) break;
    await pause(20);
  }
  await evaluate(probe + ';document.querySelector("#t").focus();');
  await cdp.call(
    "Input.dispatchMouseEvent",
    { type: "mouseMoved", x: 25, y: 25, modifiers: 0 },
    sessionId,
  );
  await evaluate("modifierRows=[]");
  const actions = [
    ["up", "Shift", 0, false],
    ["down", "Shift", 8, false],
    ["down", "Shift", 8, true],
    ["down", "Control", 10, false],
    ["move", 25, 10],
    ["mouseDown", 25, 10],
    ["mouseUp", 25, 10],
    ["move", 30, 0],
    ["move", 35, 10],
    ["up", "Shift", 2, false],
    ["up", "Control", 0, false],
    ["down", "Alt", 1, false],
    ["down", "Meta", 5, false],
    ["up", "Alt", 4, false],
    ["up", "Meta", 0, false],
  ];
  const codes = { Alt: 18, Control: 17, Meta: 91, Shift: 16 };
  const key = async (kind, name, modifiers, repeat) =>
    cdp.call(
      "Input.dispatchKeyEvent",
      {
        type: kind === "down" ? "rawKeyDown" : "keyUp",
        key: name,
        code: name + "Left",
        windowsVirtualKeyCode: codes[name],
        location: 1,
        modifiers,
        autoRepeat: repeat,
      },
      sessionId,
    );
  const activation = {
    before: await evaluate(
      "[navigator.userActivation.isActive,navigator.userActivation.hasBeenActive]",
    ),
    modifiers: {},
  };
  for (const [name, mask] of [
    ["Alt", 1],
    ["Control", 2],
    ["Meta", 4],
    ["Shift", 8],
  ]) {
    await key("down", name, mask, false);
    activation.modifiers[name] = await evaluate(
      "[navigator.userActivation.isActive,navigator.userActivation.hasBeenActive]",
    );
    await key("up", name, 0, false);
  }
  await evaluate("modifierRows=[]");
  for (const a of actions) {
    if (a[0] === "down" || a[0] === "up") await key(...a);
    else
      await cdp.call(
        "Input.dispatchMouseEvent",
        {
          type: { move: "mouseMoved", mouseDown: "mousePressed", mouseUp: "mouseReleased" }[a[0]],
          x: a[1],
          y: 25,
          modifiers: a[2],
          button: a[0] === "move" ? "none" : "left",
          clickCount: a[0] === "move" ? 0 : 1,
        },
        sessionId,
      );
  }
  const rows = await evaluate("modifierRows");
  await evaluate('modifierRows=[];cancelModifier="Shift";document.querySelector("#t").focus()');
  await key("down", "Shift", 8, false);
  await cdp.call(
    "Input.dispatchMouseEvent",
    { type: "mouseMoved", x: 40, y: 25, modifiers: 8 },
    sessionId,
  );
  await evaluate('document.querySelector("#q").focus()');
  await key("up", "Shift", 0, false);
  const canceled = await evaluate("modifierRows");
  const out = {
    browser,
    activation,
    collectorSha256: createHash("sha256")
      .update(readFileSync(new URL(import.meta.url)))
      .digest("hex"),
    probeSha256: createHash("sha256").update(probe).digest("hex"),
    html,
    actions,
    rows,
    canceled,
  };
  writeFileSync(output, JSON.stringify(out, null, 2) + "\n");
  console.log(JSON.stringify({ rows, canceled }));
} finally {
  cdp?.close();
  socket?.close();
  chrome.kill("SIGTERM");
  server.closeAllConnections();
  server.close();
  await pause(500);
  rmSync(profile, { recursive: true, force: true });
}

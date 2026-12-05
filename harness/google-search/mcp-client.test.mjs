import assert from "node:assert/strict";
import test from "node:test";
import { mcpClient } from "./mcp-client.mjs";

function fixture(source, timeoutMs = 1000) {
  return mcpClient(process.execPath, ["-e", source], { timeoutMs });
}

test("captures fatal exit and stderr instead of hanging", async () => {
  const c = fixture(
    "process.stdin.once('data',()=>{process.stderr.write('fatal fixture\\n');process.exit(23)})",
  );
  try {
    await assert.rejects(c.call("initialize", {}), /exit=23.*fatal fixture/s);
    await assert.rejects(c.call("tools/list", {}), /exit=23/);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("bounds a runner that never replies", async () => {
  const c = fixture("process.stdin.resume()", 50);
  try {
    await assert.rejects(c.call("initialize", {}), /initialize.*timed out/s);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("matches response ids and surfaces malformed output", async () => {
  const c = fixture(
    "process.stdin.once('data',()=>{console.log(JSON.stringify({id:99,result:{}}));console.log('not json')})",
  );
  try {
    await assert.rejects(c.call("initialize", {}), /invalid JSON/);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("reports spawn failure", async () => {
  const c = mcpClient("/no-such-google-repro-binary");
  try {
    await assert.rejects(c.call("initialize", {}), /ENOENT/);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("returns successful response and captures signal exit", async () => {
  const c = fixture(
    "process.stdin.once('data',d=>{console.log(JSON.stringify({id:JSON.parse(d).id,result:{ok:true}}));setTimeout(()=>process.kill(process.pid,'SIGTERM'),10)})",
  );
  try {
    assert.deepEqual((await c.call("initialize", {})).result, { ok: true });
    await assert.rejects(c.call("tools/list", {}), /signal=SIGTERM/);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("extracts tool text and reports tool errors", async () => {
  const c = fixture(
    "process.stdin.once('data',d=>{const r=JSON.parse(d);console.log('');console.log(JSON.stringify({id:r.id,result:{content:[{text:r.params.name}]}}))})",
  );
  try {
    assert.equal(c.text(await c.tool("snapshot")), "snapshot");
    assert.equal(c.text({ result: {} }), "");
    assert.throws(() => c.text({ error: { message: "failed" } }), /failed/);
    assert.throws(() => c.text({ result: { isError: true } }), /isError/);
    assert.equal(typeof c.diagnostics().pid, "number");
  } finally {
    c.kill();
    await c.closed();
  }
});

test("rejects output beyond the diagnostic bound", async () => {
  const c = fixture(
    "process.stdin.once('data',()=>process.stdout.write('x'.repeat(17*1024*1024)))",
    10000,
  );
  try {
    await assert.rejects(c.call("initialize", {}), /output exceeded 16 MiB/);
  } finally {
    c.kill();
    await c.closed();
  }
});

test("matches concurrent calls across split and reversed replies", async () => {
  const c = fixture(`
    const requests=[];
    require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
      requests.push(JSON.parse(line));
      if(requests.length===2){
        const reply=requests.reverse().map(r=>JSON.stringify({id:r.id,result:r.method})).join('\\n')+'\\n';
        process.stdout.write(reply.slice(0,7));
        setTimeout(()=>process.stdout.write(reply.slice(7)),10);
      }
    });
  `);
  try {
    const replies = await Promise.all([c.call("first", {}), c.call("second", {})]);
    assert.deepEqual(
      replies.map((reply) => reply.result),
      ["first", "second"],
    );
  } finally {
    c.kill();
    await c.closed();
  }
});

test("timeout stops a runner that ignores SIGTERM and rejects all calls", async () => {
  const c = fixture("process.on('SIGTERM',()=>{});process.stdin.resume()", 100);
  const replies = await Promise.allSettled([c.call("first", {}), c.call("second", {})]);
  await c.closed();
  assert.ok(replies.every((reply) => reply.status === "rejected"));
  assert.match(replies[0].reason.message, /first timed out/);
  assert.equal(c.diagnostics().signalCode, "SIGKILL");
});

test("end closes the runner cleanly on stdin EOF", async () => {
  const client = fixture("process.stdin.resume(); process.stdin.on('end', () => process.exit(0))");
  client.end();
  await client.closed();
  assert.equal(client.diagnostics().exitCode, 0);
  assert.equal(client.diagnostics().signalCode, null);
});

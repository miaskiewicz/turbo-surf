import { spawn } from "node:child_process";

// Keep a bounded diagnostic tail; a fatal runner must reject all pending calls.
export function mcpClient(binary, args = [], { timeoutMs = 30000 } = {}) {
  const child = spawn(binary, args, { stdio: ["pipe", "pipe", "pipe"] });
  const pending = new Map();
  let id = 0;
  let buffer = "";
  let stderr = "";
  let failure;
  const closed = new Promise((resolve) => child.once("close", resolve));
  const fail = (message) => {
    failure ??= new Error(`${message}; stderr: ${stderr}`);
    for (const entry of pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(failure);
    }
    pending.clear();
  };
  child.stderr.on("data", (data) => {
    stderr = (stderr + data.toString()).slice(-16384);
  });
  child.on("error", (error) => fail(`runner spawn: ${error.message}`));
  // close follows drained stderr, unlike exit.
  child.on("close", (code, signal) => fail(`runner closed: exit=${code} signal=${signal}`));
  child.stdin.on("error", (error) => fail(`runner stdin: ${error.message}`));
  child.stdout.on("data", (data) => {
    buffer += data.toString();
    if (buffer.length > 16 * 1024 * 1024) {
      fail("runner output exceeded 16 MiB");
      child.kill("SIGKILL");
      return;
    }
    let newline;
    while ((newline = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, newline);
      buffer = buffer.slice(newline + 1);
      if (!line.trim()) continue;
      let reply;
      try {
        reply = JSON.parse(line);
      } catch {
        fail(`runner invalid JSON: ${line.slice(0, 256)}`);
        child.kill("SIGKILL");
        return;
      }
      const entry = pending.get(reply.id);
      if (entry) {
        pending.delete(reply.id);
        clearTimeout(entry.timer);
        entry.resolve(reply);
      }
    }
  });
  const call = (method, params) =>
    new Promise((resolve, reject) => {
      if (failure) {
        reject(failure);
        return;
      }
      const requestId = ++id;
      const timer = setTimeout(() => {
        fail(`${method} timed out after ${timeoutMs}ms`);
        child.kill("SIGKILL");
      }, timeoutMs);
      pending.set(requestId, { resolve, reject, timer });
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: requestId, method, params })}\n`);
    });
  return {
    call,
    tool: (name, args = {}) => call("tools/call", { name, arguments: args }),
    text: (reply) => {
      if (reply.error || reply.result?.isError) throw new Error(JSON.stringify(reply));
      return reply.result?.content?.[0]?.text ?? "";
    },
    diagnostics: () => ({
      pid: child.pid,
      exitCode: child.exitCode,
      signalCode: child.signalCode,
      stderr,
    }),
    kill: () => {
      fail("runner stopped");
      child.kill("SIGKILL");
    },
    end: () => child.stdin.end(),
    closed: () => closed,
  };
}

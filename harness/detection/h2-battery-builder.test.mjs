import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { test } from "node:test";
import { buildExample, nativeBinary, ROOT } from "./reversion-chrome.mjs";

// Contract tests for orchestration, not a substitute for the genuine clean build.
function operations() {
  const log = [],
    source = { sha256: "source", fileCount: 1 };
  const buildOps = {
    source: () => source,
    verify: async (args) => {
      log.push(["verify", args]);
      return {
        targetDirectory: "/tmp/surf-builder-target",
        binarySha256: "binary",
        archiveSha256: "archive",
      };
    },
    run: async (...args) => {
      log.push(["clean", ...args]);
    },
    spawn: (...args) => {
      log.push(["spawn", ...args]);
      const child = new EventEmitter();
      queueMicrotask(() => child.emit("close", 0));
      return child;
    },
    write: (...args) => log.push(["write", ...args]),
  };
  return { log, buildOps };
}
test("builder authenticates and cleans actual backend and own units before source-attested compile", async () => {
  const { log, buildOps } = operations();
  const binary = await buildExample("turbo-surf-mcp", "identity_battery", {
    cargoConfig: "/config",
    buildOps,
  });
  assert.equal(binary, "/tmp/surf-builder-target/debug/examples/identity_battery");
  assert.deepEqual(
    log.map(([kind]) => kind),
    ["verify", "clean", "spawn", "verify", "write"],
  );
  const clean = log[1],
    spawn = log[2];
  for (const command of [clean, spawn]) {
    assert.equal(command[1], "cargo");
    assert.ok(command[2].includes("--config"));
    assert.equal(command[3].cwd, ROOT);
  }
  assert.ok(clean[2].includes("turbo-surf-http2"));
  assert.equal(clean[2].filter((arg) => arg === "-p").length, 7);
  assert.equal(spawn[3].env.TURBO_SURF_NATIVE_SOURCE_SHA256, "source");
  assert.ok(spawn[2].includes("--locked"));
  assert.equal(log[4][2].cleanBuild, true);
  assert.equal(log[4][2].binarySha256, "binary");
});
test("failed source auth, cleaning, compile, source stability or postauth cannot write provenance", async () => {
  for (const change of [
    (ops) => {
      ops.verify = async () => {
        throw Error("archive");
      };
    },
    (ops) => {
      ops.run = async () => {
        throw Error("clean");
      };
    },
    (ops) => {
      ops.spawn = () => {
        const child = new EventEmitter();
        queueMicrotask(() => child.emit("error", Error("spawn")));
        return child;
      };
    },
    (ops) => {
      ops.spawn = () => {
        const child = new EventEmitter();
        queueMicrotask(() => child.emit("close", 1));
        return child;
      };
    },
    (ops) => {
      let calls = 0;
      const original = ops.verify;
      ops.verify = (...args) =>
        ++calls === 2 ? Promise.reject(Error("postauth")) : original(...args);
    },
    (ops) => {
      let calls = 0;
      ops.source = () => ({ sha256: ++calls === 1 ? "before" : "after" });
    },
  ]) {
    const { log, buildOps } = operations();
    change(buildOps);
    await assert.rejects(buildExample("turbo-surf-mcp", "identity_battery", { buildOps }));
    assert.equal(
      log.some(([kind]) => kind === "write"),
      false,
    );
  }
});
test("non-identity examples skip provenance and explicit native path never rebuilds", async () => {
  const { log, buildOps } = operations();
  const old = process.env.CARGO_TARGET_DIR;
  process.env.CARGO_TARGET_DIR = "relative-target";
  try {
    const binary = await buildExample("turbo-surf-core", "wss_hello", { buildOps });
    assert.equal(binary, ROOT + "/relative-target/debug/examples/wss_hello");
    assert.deepEqual(
      log.map(([kind]) => kind),
      ["spawn"],
    );
    assert.equal(await nativeBinary("/tmp/provided-binary"), "/tmp/provided-binary");
    delete process.env.CARGO_TARGET_DIR;
    assert.equal(
      await buildExample("turbo-surf-core", "wss_hello", { buildOps }),
      ROOT + "/rust/target/debug/examples/wss_hello",
    );
  } finally {
    if (old === undefined) delete process.env.CARGO_TARGET_DIR;
    else process.env.CARGO_TARGET_DIR = old;
  }
});

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmod,
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rename,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { verifyPublishedH2Backend, verifyResolvedH2Package } from "./h2-published-backend.mjs";

// Test-only original crates.io artifact, MIT licensed; never a runtime dependency.
// https://crates.io/api/v1/crates/turbo-surf-http2/0.5.23/download
const archive = fileURLToPath(new URL("./fixtures/turbo-surf-http2-0.5.23.crate", import.meta.url));
const checksum = "35c6eaea88a827a5599a17ac99ca897ba169f56906e30a65946f6cbd311ef055";
const source = "registry+https://github.com/rust-lang/crates.io-index";
const hash = (value) => createHash("sha256").update(value).digest("hex");
const streams = "src/proto/streams/streams.rs";

async function allFiles(root, prefix = "") {
  const files = [];
  for (const entry of await readdir(root, { withFileTypes: true })) {
    const relative = `${prefix}${entry.name}`;
    if (entry.isDirectory())
      files.push(...(await allFiles(path.join(root, entry.name), `${relative}/`)));
    else files.push(relative);
  }
  return files;
}

async function fixture(t) {
  const root = await mkdtemp(path.join(tmpdir(), "h2-published-proof-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync("tar", ["-xzf", archive, "-C", root]);
  const packageRoot = path.join(root, "turbo-surf-http2-0.5.23");
  const files = {};
  for (const name of await allFiles(packageRoot))
    files[name] = hash(await readFile(path.join(packageRoot, name)));
  const manifest = { files, package: checksum };
  const checksumPath = path.join(packageRoot, ".cargo-checksum.json");
  await writeFile(checksumPath, JSON.stringify(manifest));
  const pkg = {
    name: "turbo-surf-http2",
    version: "0.5.23",
    source,
    id: "resolved-http2",
    manifest_path: path.join(packageRoot, "Cargo.toml"),
  };
  const transport = ["turbo-surf-core", "turbo-surf-wreq", "turbo-surf-wreq-proto"].map((name) => ({
    name,
    id: name,
  }));
  const edge = (name, to) => ({ name, pkg: to.id, dep_kinds: [{ kind: null, target: null }] });
  const [core, wreq, proto] = transport;
  const metadata = {
    target_directory: path.join(root, "target"),
    packages: [pkg, ...transport],
    resolve: {
      nodes: [
        { id: pkg.id, deps: [] },
        { id: core.id, deps: [edge("wreq", wreq)] },
        { id: wreq.id, deps: [edge("wreq_proto", proto), edge("http2", pkg)] },
        { id: proto.id, deps: [edge("http2", pkg)] },
      ],
    },
  };
  const lock = `version = 4\n\n[[package]]\nname = "turbo-surf-http2"\nversion = "0.5.23"\nsource = "${source}"\nchecksum = "${checksum}"\n`;
  const rootManifest = Buffer.from("[workspace]\nmembers = []\n");
  const options = { metadata, lock, rootManifest, packageArchive: archive };
  await mkdir(path.join(root, "rust"));
  await writeFile(path.join(root, "rust/Cargo.toml"), rootManifest);
  await writeFile(path.join(root, "rust/Cargo.lock"), lock);
  return { root, packageRoot, checksumPath, manifest, pkg, options };
}

async function saveManifest(ctx) {
  await writeFile(ctx.checksumPath, JSON.stringify(ctx.manifest));
}

test("authenticates original archive, every source file, manifests, lock and optional binary", async (t) => {
  const ctx = await fixture(t);
  const binaryPath = path.join(ctx.root, "engine");
  await writeFile(binaryPath, "native engine bytes");
  const proof = await verifyResolvedH2Package({ ...ctx.options, binaryPath });
  assert.equal(proof.verified, true);
  assert.equal(proof.kind, "production");
  assert.equal(proof.packageChecksum, checksum);
  assert.equal(proof.archiveSha256, checksum);
  assert.equal(proof.verifiedFileCount, 67);
  assert.equal(
    proof.backendSourceSha256,
    "9b5ff9f142913750dee4e0e6edda35e1a71fcd6631e71215e8041b58d2706d41",
  );
  assert.equal(proof.backendSourceSha256, proof.publishedBackendSourceSha256);
  assert.equal(proof.manifestSha256, hash(await readFile(ctx.pkg.manifest_path)));
  assert.equal(proof.rootManifestSha256, hash(ctx.options.rootManifest));
  assert.equal(proof.lockSha256, hash(ctx.options.lock));
  assert.equal(proof.binarySha256, hash("native engine bytes"));
  await writeFile(path.join(ctx.packageRoot, ".cargo-ok"), "{}");
  const noBinary = await verifyResolvedH2Package(ctx.options);
  assert.equal(noBinary.binarySha256, undefined);
});

const identityMutations = [
  [
    "missing package",
    (c) => {
      c.options.metadata.packages = [];
    },
    /one resolved/,
  ],
  [
    "duplicate package",
    (c) => {
      c.options.metadata.packages.push(c.pkg);
    },
    /one resolved/,
  ],
  [
    "wrong package name",
    (c) => {
      c.pkg.name = "http2";
    },
    /one resolved/,
  ],
  [
    "wrong version",
    (c) => {
      c.pkg.version = "0.5.24";
    },
    /wrong package/,
  ],
  [
    "path patch",
    (c) => {
      c.pkg.source = null;
    },
    /wrong package/,
  ],
  [
    "foreign registry",
    (c) => {
      c.pkg.source = "registry+https://evil.invalid";
    },
    /wrong package/,
  ],
  [
    "missing resolve",
    (c) => {
      delete c.options.metadata.resolve;
    },
    /resolved dependency/,
  ],
  [
    "wrong resolved node",
    (c) => {
      c.options.metadata.resolve.nodes[0].id = "unrelated";
    },
    /resolved dependency/,
  ],
  [
    "missing locked package",
    (c) => {
      c.options.lock = "version = 4\n";
    },
    /one locked/,
  ],
  [
    "duplicate locked package",
    (c) => {
      c.options.lock += c.options.lock;
    },
    /one locked/,
  ],
  [
    "wrong locked version",
    (c) => {
      c.options.lock = c.options.lock.replace('version = "0.5.23"', 'version = "0.5.24"');
    },
    /locked version/,
  ],
  [
    "wrong locked source",
    (c) => {
      c.options.lock = c.options.lock.replace(source, "path+file:///tmp/patch");
    },
    /locked source/,
  ],
  [
    "wrong locked checksum",
    (c) => {
      c.options.lock = c.options.lock.replace(checksum, "0".repeat(64));
    },
    /locked checksum/,
  ],
  [
    "wrong resolved manifest",
    (c) => {
      c.pkg.manifest_path = path.join(c.packageRoot, "Cargo.toml.orig");
    },
    /manifest path/,
  ],
  [
    "invalid resolved root",
    async (c) => {
      const name = `${c.packageRoot}-link`;
      await symlink(c.packageRoot, name);
      c.pkg.manifest_path = path.join(name, "Cargo.toml");
    },
    /root is not a directory/,
  ],
];
for (const [name, mutate, reason] of identityMutations) {
  test(`rejects ${name}`, async (t) => {
    const ctx = await fixture(t);
    await mutate(ctx);
    await assert.rejects(verifyResolvedH2Package(ctx.options), reason);
  });
}

const sourceMutations = [
  [
    "corrupt archive",
    async (c) => {
      c.options.packageArchive = path.join(c.root, "bad.crate");
      await writeFile(c.options.packageArchive, "false archive");
    },
    /archive checksum/,
  ],
  [
    "missing archive",
    async (c) => {
      c.options.packageArchive = path.join(c.root, "absent.crate");
    },
    /ENOENT/,
  ],
  [
    "wrong staged package checksum",
    async (c) => {
      c.manifest.package = "0".repeat(64);
      await saveManifest(c);
    },
    /staged registry checksum/,
  ],
  [
    "false checksum entry",
    async (c) => {
      c.manifest.files[streams] = "0".repeat(64);
      await saveManifest(c);
    },
    /false staged checksum/,
  ],
  [
    "incomplete checksum entries",
    async (c) => {
      delete c.manifest.files[streams];
      await saveManifest(c);
    },
    /incomplete staged/,
  ],
  [
    "renamed checksum entry",
    async (c) => {
      c.manifest.files["../evil.rs"] = c.manifest.files[streams];
      delete c.manifest.files[streams];
      await saveManifest(c);
    },
    /false staged/,
  ],
  [
    "missing source",
    async (c) => {
      await rm(path.join(c.packageRoot, streams));
    },
    /missing or extra/,
  ],
  [
    "extra source",
    async (c) => {
      await writeFile(path.join(c.packageRoot, "injected.rs"), "injected");
    },
    /missing or extra/,
  ],
  [
    "renamed source",
    async (c) => {
      await rename(path.join(c.packageRoot, streams), path.join(c.packageRoot, "renamed.rs"));
    },
    /unpublished source/,
  ],
  [
    "modified other source",
    async (c) => {
      await writeFile(path.join(c.packageRoot, "src/lib.rs"), "altered");
    },
    /modified source/,
  ],
  [
    "modified streams",
    async (c) => {
      await writeFile(path.join(c.packageRoot, streams), "altered");
    },
    /modified source/,
  ],
  [
    "modified manifest",
    async (c) => {
      await writeFile(c.pkg.manifest_path, "[package]\nname = 'evil'");
    },
    /modified source/,
  ],
  [
    "source plus forged matching manifest",
    async (c) => {
      const bytes = "forged source";
      await writeFile(path.join(c.packageRoot, streams), bytes);
      c.manifest.files[streams] = hash(bytes);
      await saveManifest(c);
    },
    /false staged/,
  ],
  [
    "empty self-declared manifest",
    async (c) => {
      c.manifest.files = {};
      await saveManifest(c);
    },
    /incomplete staged/,
  ],
  [
    "missing checksum manifest",
    async (c) => {
      await rm(c.checksumPath);
    },
    /ENOENT/,
  ],
  [
    "malformed checksum manifest",
    async (c) => {
      await writeFile(c.checksumPath, "invalid json");
    },
    /JSON/,
  ],
  [
    "symlinked source",
    async (c) => {
      const target = path.join(c.packageRoot, streams);
      await rename(target, path.join(c.root, "original"));
      await symlink(path.join(c.root, "original"), target);
    },
    /non-regular/,
  ],
];
for (const [name, mutate, reason] of sourceMutations) {
  test(`rejects ${name}`, async (t) => {
    const ctx = await fixture(t);
    await mutate(ctx);
    await assert.rejects(verifyResolvedH2Package(ctx.options), reason);
  });
}

async function fakeCargo(ctx, script = "") {
  const bin = path.join(ctx.root, "bin");
  await mkdir(bin);
  const metadataPath = path.join(ctx.root, "metadata.json");
  await writeFile(metadataPath, JSON.stringify(ctx.options.metadata));
  const command = `#!${process.execPath}\nconst fs = require('node:fs');\nfs.writeFileSync(${JSON.stringify(path.join(ctx.root, "cargo-args.json"))}, JSON.stringify(process.argv.slice(2)));\n${script}\nprocess.stdout.write(fs.readFileSync(${JSON.stringify(metadataPath)}));\n`;
  await writeFile(path.join(bin, "cargo"), command);
  await chmod(path.join(bin, "cargo"), 0o755);
  const oldPath = process.env.PATH;
  process.env.PATH = `${bin}${path.delimiter}${oldPath}`;
  return () => {
    process.env.PATH = oldPath;
  };
}

test("production entry resolves Cargo offline and locked; supports explicit config and archive", async (t) => {
  const ctx = await fixture(t);
  const restore = await fakeCargo(ctx);
  t.after(restore);
  const result = await verifyPublishedH2Backend({
    root: ctx.root,
    cargoConfig: "stage.toml",
    packageArchive: archive,
  });
  assert.equal(result.verified, true);
  assert.equal(result.targetDirectory, path.join(ctx.root, "target"));
  assert.deepEqual(JSON.parse(await readFile(path.join(ctx.root, "cargo-args.json"))), [
    "metadata",
    "--offline",
    "--locked",
    "--format-version",
    "1",
    "--manifest-path",
    path.join(ctx.root, "rust/Cargo.toml"),
    "--config",
    "stage.toml",
  ]);
});

test("discovers cached archive and skips non-directories and absent cache entries", async (t) => {
  const ctx = await fixture(t);
  const cargoHome = path.join(ctx.root, "cargo-home");
  const cache = path.join(cargoHome, "registry/cache");
  await mkdir(path.join(cache, "a-empty"), { recursive: true });
  await mkdir(path.join(cache, "b-registry"));
  await writeFile(path.join(cache, "a-file"), "ignore");
  await copyFile(archive, path.join(cache, "b-registry/turbo-surf-http2-0.5.23.crate"));
  const restore = await fakeCargo(ctx);
  t.after(restore);
  const result = await verifyPublishedH2Backend({ root: ctx.root, cargoHome });
  assert.equal(result.archiveSha256, checksum);
  assert.ok(result.packageArchive.includes("b-registry"));
  await rm(path.join(cache, "b-registry/turbo-surf-http2-0.5.23.crate"));
  await assert.rejects(verifyPublishedH2Backend({ root: ctx.root, cargoHome }), /not cached/);
});

test("propagates cache errors without claiming production identity", async (t) => {
  const ctx = await fixture(t);
  const cargoHome = path.join(ctx.root, "cargo-home");
  const cache = path.join(cargoHome, "registry/cache");
  await mkdir(path.join(cache, "bad"), { recursive: true });
  await symlink(
    "turbo-surf-http2-0.5.23.crate",
    path.join(cache, "bad/turbo-surf-http2-0.5.23.crate"),
  );
  const restore = await fakeCargo(ctx);
  t.after(restore);
  // A broken cache entry must fail closed, never hide the error as a cache miss.
  await assert.rejects(verifyPublishedH2Backend({ root: ctx.root, cargoHome }), /ELOOP/);
});

for (const [name, target] of [
  ["manifest", "Cargo.toml"],
  ["lock", "Cargo.lock"],
]) {
  test(`rejects ${name} edits while Cargo resolves`, async (t) => {
    const ctx = await fixture(t);
    const restore = await fakeCargo(
      ctx,
      `fs.appendFileSync(${JSON.stringify(path.join(ctx.root, "rust", target))}, '\\n# changed');`,
    );
    t.after(restore);
    await assert.rejects(
      verifyPublishedH2Backend({ root: ctx.root, packageArchive: archive }),
      /changed during/,
    );
  });
}

test("Cargo failure cannot produce an attestation", async (t) => {
  const ctx = await fixture(t);
  const restore = await fakeCargo(ctx, "process.exit(1);");
  t.after(restore);
  await assert.rejects(
    verifyPublishedH2Backend({ root: ctx.root, packageArchive: archive }),
    /Command failed/,
  );
});

const transportMutations = [
  [
    "missing transport package",
    (m) => {
      m.packages = m.packages.filter((p) => p.name !== "turbo-surf-wreq");
    },
  ],
  [
    "duplicate transport package",
    (m) => {
      m.packages.push(m.packages.find((p) => p.name === "turbo-surf-wreq"));
    },
  ],
  [
    "missing transport node",
    (m) => {
      m.resolve.nodes = m.resolve.nodes.filter((n) => n.id !== "turbo-surf-core");
    },
  ],
  [
    "missing transport deps",
    (m) => {
      delete m.resolve.nodes.find((n) => n.id === "turbo-surf-core").deps;
    },
  ],
  [
    "detached H2 node",
    (m) => {
      for (const n of m.resolve.nodes) n.deps = n.deps.filter((d) => d.pkg !== "resolved-http2");
    },
  ],
  [
    "dev-only H2 node",
    (m) => {
      for (const n of m.resolve.nodes)
        for (const d of n.deps)
          if (d.pkg === "resolved-http2") d.dep_kinds = [{ kind: "dev", target: null }];
    },
  ],
  [
    "wrong transport alias",
    (m) => {
      m.resolve.nodes.find((n) => n.id === "turbo-surf-core").deps[0].name = "other";
    },
  ],
  [
    "target-only transport",
    (m) => {
      m.resolve.nodes.find((n) => n.id === "turbo-surf-core").deps[0].dep_kinds[0].target =
        "cfg(windows)";
    },
  ],
  [
    "wrong backend ID",
    (m) => {
      m.resolve.nodes.find((n) => n.id === "turbo-surf-wreq-proto").deps[0].pkg =
        "another-http2-version";
    },
  ],
];
for (const name of ["turbo-surf-core", "turbo-surf-wreq", "turbo-surf-wreq-proto"]) {
  transportMutations.push([
    `missing ${name} dependency edge`,
    (m) => {
      m.resolve.nodes.find((n) => n.id === name).deps = [];
    },
  ]);
}
for (const [name, mutate] of transportMutations) {
  test(`rejects ${name} despite intact published package`, async (t) => {
    const ctx = await fixture(t);
    mutate(ctx.options.metadata);
    await assert.rejects(verifyResolvedH2Package(ctx.options), /transport/);
  });
}

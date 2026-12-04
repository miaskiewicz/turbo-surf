import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { lstat, readFile, readdir } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { gunzipSync } from "node:zlib";

const run = promisify(execFile);
const NAME = "turbo-surf-http2";
const VERSION = "0.5.22";
const SOURCE = "registry+https://github.com/rust-lang/crates.io-index";
// Published crates.io archive checksum. Never trust a staged checksum manifest alone.
const CHECKSUM = "86f157837e90adabaab98cd02e39afb717464b01b57d772fa4745a8a9d8bfdd7";
const STREAMS = "src/proto/streams/streams.rs";
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const requireProof = (valid, message) => {
  if (!valid) throw new Error(`Published H2 backend: ${message}`);
};

async function findArchive(cargoHome) {
  const cache = path.join(cargoHome, "registry/cache");
  for (const entry of await readdir(cache, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const candidate = path.join(cache, entry.name, `${NAME}-${VERSION}.crate`);
    try {
      await readFile(candidate);
      return candidate;
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
  }
  throw new Error("Published H2 backend: published archive not cached");
}

// Parse only the exact, hash-authenticated published archive, never untrusted tar.
function archiveFiles(archive) {
  const tar = gunzipSync(archive);
  const files = new Map();
  for (let offset = 0; tar[offset]; ) {
    const header = tar.subarray(offset, offset + 512);
    const name = header.subarray(0, 100).toString().split("\0")[0];
    const size = Number.parseInt(header.subarray(124, 136).toString(), 8);
    const relative = name.slice(`${NAME}-${VERSION}/`.length);
    files.set(relative, sha256(tar.subarray(offset + 512, offset + 512 + size)));
    offset += 512 + Math.ceil(size / 512) * 512;
  }
  return files;
}

async function sourceFiles(directory, prefix = "") {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const relative = `${prefix}${entry.name}`;
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...(await sourceFiles(full, `${relative}/`)));
    else {
      requireProof(entry.isFile(), `non-regular source file ${relative}`);
      files.push(relative);
    }
  }
  return files;
}

function transportPackage(metadata, name) {
  const packages = metadata.packages.filter((pkg) => pkg.name === name);
  requireProof(packages.length === 1, `expected one transport package ${name}`);
  return packages[0];
}

function requireTransportEdge(metadata, from, to, alias) {
  const node = metadata.resolve.nodes.find((item) => item.id === from.id);
  const linked = node?.deps?.some(
    (dep) =>
      dep.pkg === to.id &&
      dep.name === alias &&
      dep.dep_kinds.some((kind) => kind.kind === null && kind.target === null),
  );
  requireProof(linked, `missing normal transport edge ${from.name} -> ${to.name}`);
}

function verifyTransportGraph(metadata, http2) {
  const core = transportPackage(metadata, "turbo-surf-core");
  const wreq = transportPackage(metadata, "turbo-surf-wreq");
  const proto = transportPackage(metadata, "turbo-surf-wreq-proto");
  requireTransportEdge(metadata, core, wreq, "wreq");
  requireTransportEdge(metadata, wreq, proto, "wreq_proto");
  requireTransportEdge(metadata, wreq, http2, "http2");
  requireTransportEdge(metadata, proto, http2, "http2");
}

function resolvedPackage(metadata, lock) {
  const packages = metadata.packages.filter((item) => item.name === NAME);
  requireProof(packages.length === 1, "expected one resolved HTTP/2 package");
  const pkg = packages[0];
  requireProof(
    pkg.version === VERSION && pkg.source === SOURCE,
    "wrong package version or registry source",
  );
  requireProof(
    metadata.resolve?.nodes.some((node) => node.id === pkg.id),
    "package absent from resolved dependency graph",
  );
  verifyTransportGraph(metadata, pkg);
  const blocks = lock.split(/^\[\[package\]\]\s*$/m).slice(1);
  const matching = blocks.filter((block) => /^name = "turbo-surf-http2"$/m.test(block));
  requireProof(matching.length === 1, "expected one locked HTTP/2 package");
  const block = matching[0];
  for (const [key, value] of Object.entries({
    version: VERSION,
    source: SOURCE,
    checksum: CHECKSUM,
  })) {
    requireProof(block.includes(`\n${key} = "${value}"\n`), `wrong locked ${key}`);
  }
  return pkg;
}

async function verifyFiles(packageRoot, expected) {
  const checksumPath = path.join(packageRoot, ".cargo-checksum.json");
  const manifest = JSON.parse(await readFile(checksumPath, "utf8"));
  requireProof(manifest.package === CHECKSUM, "wrong staged registry checksum");
  const entries = Object.entries(manifest.files);
  requireProof(entries.length === expected.size, "incomplete staged checksum manifest");
  for (const [name, hash] of entries) {
    requireProof(expected.get(name) === hash, `false staged checksum for ${name}`);
  }
  const actual = (await sourceFiles(packageRoot)).filter(
    (name) => ![".cargo-checksum.json", ".cargo-ok"].includes(name),
  );
  requireProof(actual.length === expected.size, "missing or extra staged source files");
  for (const name of actual) {
    requireProof(expected.has(name), `unpublished source file ${name}`);
    requireProof(
      sha256(await readFile(path.join(packageRoot, name))) === expected.get(name),
      `modified source file ${name}`,
    );
  }
}

// Export the verifier seam for deterministic offline tests. Production calls resolve Cargo first.
export async function verifyResolvedH2Package({
  metadata,
  lock,
  packageArchive,
  rootManifest,
  binaryPath,
}) {
  const pkg = resolvedPackage(metadata, lock);
  const archive = await readFile(packageArchive);
  requireProof(sha256(archive) === CHECKSUM, "published archive checksum mismatch");
  const expected = archiveFiles(archive);
  const packageRoot = path.dirname(pkg.manifest_path);
  requireProof(path.basename(pkg.manifest_path) === "Cargo.toml", "wrong resolved manifest path");
  requireProof(
    (await lstat(packageRoot)).isDirectory(),
    "resolved package root is not a directory",
  );
  await verifyFiles(packageRoot, expected);
  const manifestSha256 = sha256(await readFile(pkg.manifest_path));
  const result = {
    kind: "production",
    verified: true,
    source: pkg.source,
    version: pkg.version,
    targetDirectory: metadata.target_directory,
    packageId: pkg.id,
    packageChecksum: CHECKSUM,
    archiveSha256: CHECKSUM,
    packageArchive,
    manifestPath: pkg.manifest_path,
    manifestSha256,
    rootManifestSha256: sha256(rootManifest),
    lockSha256: sha256(lock),
    backendSourceSha256: expected.get(STREAMS),
    publishedBackendSourceSha256: expected.get(STREAMS),
    verifiedFileCount: expected.size,
  };
  if (binaryPath) {
    result.binaryPath = binaryPath;
    result.binarySha256 = sha256(await readFile(binaryPath));
  }
  return result;
}

export async function verifyPublishedH2Backend({
  root,
  cargoConfig,
  packageArchive,
  binaryPath,
  cargoHome = process.env.CARGO_HOME || path.join(homedir(), ".cargo"),
}) {
  const manifestPath = path.join(root, "rust/Cargo.toml");
  const lockPath = path.join(root, "rust/Cargo.lock");
  const args = [
    "metadata",
    "--offline",
    "--locked",
    "--format-version",
    "1",
    "--manifest-path",
    manifestPath,
  ];
  if (cargoConfig) args.push("--config", cargoConfig);
  const before = await Promise.all([readFile(manifestPath), readFile(lockPath, "utf8")]);
  const { stdout } = await run("cargo", args, { cwd: root, maxBuffer: 64 * 1024 * 1024 });
  const result = await verifyResolvedH2Package({
    metadata: JSON.parse(stdout),
    lock: before[1],
    rootManifest: before[0],
    binaryPath,
    packageArchive: packageArchive || (await findArchive(cargoHome)),
  });
  const after = await Promise.all([readFile(manifestPath), readFile(lockPath, "utf8")]);
  requireProof(
    before[0].equals(after[0]) && before[1] === after[1],
    "manifest or lock changed during verification",
  );
  return result;
}

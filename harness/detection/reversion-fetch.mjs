// Fetch a pinned Chrome-for-Testing build to serve as the DISTINCT capture
// producer for a reversion (see CHROME-REVERSION.md). The branded stable that
// becomes the frozen parity ORACLE is snapshotted from an installed app by
// freeze-chrome.mjs; this tool downloads the matching Chrome-for-Testing
// headless-shell (or chrome) so captured oracle evidence is cross-validated by
// a second, independently built binary rather than the oracle itself.
//
//   node harness/detection/reversion-fetch.mjs --version 158.0.8127.88 \
//     --kind chrome-headless-shell --out .native-builds/producers
//
// Prints {version, kind, platform, executable, sha256}. The download is a big
// binary: keep it under .native-builds/ (gitignored) and never commit it.
import { createHash } from "node:crypto";
import { execFile } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";

const run = promisify(execFile);
const CATALOG =
  "https://googlechromelabs.github.io/chrome-for-testing/known-good-versions-with-downloads.json";
const sha256 = (buffer) => createHash("sha256").update(buffer).digest("hex");

/** Resolve the mac-arm64 download URL for a Chrome-for-Testing version + kind. */
export async function resolveDownload(version, kind, platform = "mac-arm64", catalog = CATALOG) {
  const response = await fetch(catalog);
  if (!response.ok) throw new Error(`catalog fetch failed: ${response.status}`);
  const { versions } = await response.json();
  const entry = versions.find((item) => item.version === version);
  if (!entry) throw new Error(`version ${version} is not a known-good Chrome-for-Testing build`);
  const download = (entry.downloads[kind] ?? []).find((item) => item.platform === platform);
  if (!download) throw new Error(`no ${kind} ${platform} download for ${version}`);
  return download.url;
}

/** The single executable inside an unzipped Chrome-for-Testing distribution. */
function locateExecutable(root, kind) {
  const leaf = kind === "chrome" ? "Google Chrome for Testing" : "chrome-headless-shell";
  const stack = [root];
  while (stack.length) {
    const directory = stack.pop();
    for (const name of readdirSync(directory)) {
      const path = join(directory, name);
      if (statSync(path).isDirectory()) stack.push(path);
      else if (name === leaf) return path;
    }
  }
  throw new Error(`no ${leaf} executable under ${root}`);
}

/** Download + unzip a Chrome-for-Testing build; return the verified executable. */
export async function fetchProducer(version, kind, outDir, platform = "mac-arm64") {
  const url = await resolveDownload(version, kind, platform);
  const destination = resolve(outDir, `${kind}-${version}-${platform}`);
  rmSync(destination, { recursive: true, force: true });
  mkdirSync(destination, { recursive: true });
  const archive = join(destination, "download.zip");
  const bytes = Buffer.from(await (await fetch(url)).arrayBuffer());
  writeFileSync(archive, bytes);
  await run("unzip", ["-q", archive, "-d", destination]);
  rmSync(archive, { force: true });
  const executable = locateExecutable(destination, kind);
  return { version, kind, platform, url, executable, sha256: sha256(readFileSync(executable)) };
}

async function main(argv) {
  const flag = (name) => {
    const index = argv.indexOf(name);
    return index >= 0 ? argv[index + 1] : undefined;
  };
  const version = flag("--version");
  const kind = flag("--kind") ?? "chrome-headless-shell";
  const out = flag("--out") ?? ".native-builds/producers";
  if (!version)
    throw new Error(
      "usage: reversion-fetch.mjs --version <X.Y.Z.W> [--kind chrome-headless-shell|chrome] [--out dir]",
    );
  const expected = flag("--expect-sha256");
  const result = await fetchProducer(version, kind, out);
  if (expected && result.sha256 !== expected)
    throw new Error(`sha256 mismatch: got ${result.sha256}, expected ${expected}`);
  process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}

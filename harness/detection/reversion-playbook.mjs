// Drive the producer-side of a Chrome reversion (see CHROME-REVERSION.md for the
// full every-2-weeks runbook). Given a target version and the branded stable to
// freeze as the parity ORACLE, this:
//   1. fetches the matching Chrome-for-Testing headless-shell DISTINCT PRODUCER,
//   2. re-records the Chrome-side controls from that producer (identity battery,
//      transport-identity rust control, H2 priority bands),
//   3. reports a cross-version fixture diff (git, vs HEAD) so you see exactly
//      what changed, and prints a REVERSION-LOG.md entry template.
//
//   node harness/detection/reversion-playbook.mjs --version 158.0.8127.88 \
//     --oracle "/Applications/Google Chrome.app"
//
// It does NOT run the native-engine parity + H2 behavior gate (those need the
// built turbo-surf binary); run `reversion-chrome.mjs --chrome <frozen oracle>`
// for that, as the runbook documents. Nothing here is committed automatically.
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";
import { fetchProducer } from "./reversion-fetch.mjs";

const run = promisify(execFile);
const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "../..");
const log = (line) => process.stdout.write(`${line}\n`);

async function node(script, args) {
  const { stdout } = await run("node", [join(HERE, script), ...args], {
    cwd: ROOT,
    maxBuffer: 64 << 20,
  });
  return stdout.trim();
}

/** Re-record the producer-side controls into their fixtures. */
async function recapture(producer, scratch) {
  const battery = join(scratch, "battery.json");
  await node("chrome-identity-battery.mjs", ["--chrome", producer, "--out", battery]);
  await node("transport-identity-control.mjs", [
    "--battery",
    battery,
    "--out",
    "rust/crates/turbo-surf-core/tests/fixtures/transport_identity_chrome156.json",
  ]);
  await node("h2-priority-band-control.mjs", [
    producer,
    "harness/detection/fixtures/h2-priority-bands-chrome158.json",
  ]);
  return battery;
}

/** git diff --stat of the fixture trees vs HEAD: the cross-version change set. */
async function fixtureDiff() {
  const { stdout } = await run(
    "git",
    [
      "-C",
      ROOT,
      "diff",
      "--stat",
      "--",
      "harness/detection/fixtures",
      "harness/detection/TRANSPORT-158.json",
      "rust/crates/turbo-surf-core/tests/fixtures",
    ],
    { maxBuffer: 16 << 20 },
  );
  return stdout.trim() || "(no fixture changes)";
}

async function main(argv) {
  const flag = (name) => {
    const i = argv.indexOf(name);
    return i >= 0 ? argv[i + 1] : undefined;
  };
  const version = flag("--version");
  const oracle = flag("--oracle");
  if (!version)
    throw new Error("usage: reversion-playbook.mjs --version <X.Y.Z.W> [--oracle <app>]");
  const scratch = join(ROOT, ".native-builds", `reversion-${version}`);
  await run("mkdir", ["-p", scratch]);

  log(`# Reversion ${version}`);
  log("## 1. Distinct producer (Chrome-for-Testing headless-shell)");
  const fetched = await fetchProducer(
    version,
    "chrome-headless-shell",
    join(ROOT, ".native-builds/producers"),
  );
  log(`   ${fetched.executable}\n   sha256 ${fetched.sha256}`);

  log("## 2. Re-record Chrome-side controls from the producer");
  await recapture(fetched.executable, scratch);
  log("   identity battery, transport_identity, h2 bands re-recorded");

  log("## 3. Cross-version fixture diff (vs HEAD)");
  log(await fixtureDiff());

  log("## 4. Native parity + H2 gate (run separately, needs the built binary)");
  log(`   node harness/detection/reversion-chrome.mjs --chrome ${oracle ?? "<frozen oracle>"}`);

  log("## 5. REVERSION-LOG.md entry template");
  log(`   ## ${new Date().toISOString().slice(0, 10)} — Chrome <prev> → ${version}`);
  log(
    `   - Oracle: <frozen branded stable>  Producer: ${version} (sha ${fetched.sha256.slice(0, 8)}…)`,
  );
  log("   - Outcome: <identity-only | fixtures changed: …>");
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}

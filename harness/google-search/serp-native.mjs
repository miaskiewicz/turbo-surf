// Live Google SERP collection driven by the v0.8.9 discrete MCP controls.
//
// Unlike search.test.mjs (which drives the baked-in `human_interact`
// `google-serp` routine), this runner composes the RETAINED-tier perception +
// input tools end to end, the way an agent would:
//
//   create_page -> goto -> frame_map -> scan_affordances(include_geometry)
//     -> set_of_mark_screenshot -> input_profile(set human-v1)
//     -> gestures (human motion + click consent) -> mouse_actions (focus box)
//     -> keyboard (type query) -> keyboard (press Enter) -> verify navigation.
//
// No browser or solver is started; the retained Page is turbo-surf's own native
// V8 live tier. This is live network and opt-in: set RUN_LIVE_GOOGLE=1.
//
//   TURBO_SURF_MCP_BIN=/abs/path/to/turbo-surf-mcp RUN_LIVE_GOOGLE=1 \
//     node harness/google-search/serp-native.mjs
//
// Privacy: a live Google session URL can carry per-session values. This runner
// never prints raw navigation URLs or child stderr; it reports only the host,
// the /search (or /sorry/) pathname, and whether the query round-tripped.
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { mcpClient } from "./mcp-client.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const QUERY = process.env.SERP_QUERY || "turbo dom rust";
const HOMEPAGE = "https://www.google.com/";
const binary =
  process.env.TURBO_SURF_MCP_BIN || resolve(here, "../../rust/target/release/turbo-surf-mcp");

// A rect's clickable center in top-level viewport CSS pixels, or null if it has
// no positive-area live-layout box.
const center = (geo) => {
  const rect = geo?.rect;
  if (!rect || !(rect.width > 0) || !(rect.height > 0)) return null;
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
};

// Flatten every affordance entry (buttons, links, overlays, and the controls
// nested under each form) into one document-order list.
function flatten(report) {
  const out = [];
  for (const [name, value] of Object.entries(report.groups || {})) {
    if (name === "form_controls") {
      for (const form of value || []) out.push(...(form.controls || []));
    } else if (Array.isArray(value)) {
      out.push(...value);
    }
  }
  out.push(...(report.overlays || []));
  return out;
}

const textOf = (el) => `${el?.name ?? ""} ${el?.ref ?? ""}`.toLowerCase();

// Consent keywords across the locales Google serves by geo-IP (en/pt/es/de/fr).
const REJECT = /reject all|reject|decline|rejeitar|rechazar|ablehnen|refuser/i;
const ACCEPT = /accept all|accept|agree|consent|aceitar|aceptar|akzeptieren|accepter|tudo/i;

// Prefer a clickable "Reject all" (most privacy-preserving), else any clickable
// consent affordance with live geometry. `dialog` reports a detected consent
// interstitial even when its buttons carry no live-layout box to click.
function findConsent(report) {
  const items = flatten(report).filter((el) => center(el.geometry) && el.visible !== false);
  const reject = items.find((el) => REJECT.test(textOf(el)));
  const accept = items.find((el) => ACCEPT.test(textOf(el)));
  const overlays = report.overlays || [];
  // The consent interstitial is the aria-modal; fall back to any dialog overlay.
  const dialog =
    overlays.find((o) => o.kind === "consent" || o.reason === "aria-modal") ||
    overlays.find((o) => o.role === "dialog") ||
    null;
  return { el: reject || accept || null, preferredReject: Boolean(reject), dialog };
}

// The search box is a textarea/input named q (Google's current markup). Google
// ships several hidden decoy inputs/textareas (hidden tokens, a duplicate search
// field), so require a visible element with a live-layout box and prefer the
// combobox/searchbox role — otherwise a 0x0 decoy would be "found" and unclickable.
const isSearchBox = (el) =>
  /name:q|combobox|searchbox|pesq|search/i.test(textOf(el)) || el.tag === "textarea";
const findSearchBox = (report) => {
  const boxed = flatten(report).filter((el) => center(el.geometry) && el.visible !== false);
  return (
    boxed.find((el) => el.role === "combobox" || el.role === "searchbox") ||
    boxed.find(isSearchBox) ||
    null
  );
};

// Classify a (possibly session-bearing) navigation URL without printing it:
// accept a google.com /search, or a /sorry/ challenge whose continue= proves the
// same query (same rule as search.test.mjs assertSearchNavigation).
function classifyNavigation(rawUrl) {
  let url;
  try {
    url = new URL(rawUrl);
  } catch {
    return { ok: false, reason: "no-url" };
  }
  const challenge = url.pathname.startsWith("/sorry/");
  const search = challenge ? new URL(url.searchParams.get("continue")) : url;
  const host = search.hostname;
  const queryMatches = search.searchParams.get("q") === QUERY;
  const ok = /(^|\.)google\.com$/.test(host) && search.pathname === "/search" && queryMatches;
  return { ok, challenge, host, pathname: search.pathname, queryMatches };
}

// A small session wrapper: typed tool calls plus a running step log.
function driver(client) {
  const steps = [];
  return {
    steps,
    record(tool, note) {
      steps.push(tool);
      console.log(`  [${tool}] ${note}`);
    },
    async json(name, args = {}) {
      return JSON.parse(client.text(await client.tool(name, args)));
    },
    async maybeJson(name, args = {}) {
      return client
        .tool(name, args)
        .then((r) => JSON.parse(client.text(r)))
        .catch(() => null);
    },
  };
}

// 1) Retained owner (required first for every RETAINED-tier tool), then goto.
async function openPage(d) {
  // One-step create_page(url): its initial fetch runs no-js, and google serves the
  // ungated homepage (the search box is laid out). create_page({}) then goto(url)
  // instead pulls google's consent interstitial, where the homepage — and its search
  // box — are display:none behind a modal the headless run never reveals.
  const page = await d.json("create_page", { url: HOMEPAGE });
  d.record(
    "create_page",
    `retained owner target=${page.target} host=${new URL(page.url).hostname}`,
  );
}

// 2) Perceive: frame tree, affordances with live geometry, and a marked capture.
async function perceive(d) {
  const frames = await d.json("frame_map", {});
  d.record("frame_map", `frame_count=${frames.frame_count} loaded=${frames.loaded_count}`);
  const scan = await d.json("scan_affordances", { view: "all", include_geometry: true });
  d.record(
    "scan_affordances",
    `returned=${scan.returned} overlays=${(scan.overlays || []).length} (include_geometry)`,
  );
  const usable = flatten(scan).filter((el) => center(el.geometry)).length;
  const marks = await d.json("set_of_mark_screenshot", { view: "all" });
  const dim = `${marks.image?.width}x${marks.image?.height}`;
  d.record(
    "set_of_mark_screenshot",
    `marks=${marks.count} image=${dim} (live-geometry elems=${usable})`,
  );
  return scan;
}

// 3) Set a human profile, then click the consent dialog with planned motion.
async function handleConsent(d, scan) {
  await d.json("input_profile", {
    operation: "set",
    profile: {
      mode: "human-v1",
      path: "curved",
      velocity: "eased",
      jitter_amplitude: 0.5,
      overshoot_px: 4,
    },
  });
  d.record("input_profile", "set session default mode=human-v1 path=curved");

  const consent = findConsent(scan);
  if (!consent.el) {
    // A consent interstitial with no clickable live geometry cannot be driven by
    // a coordinate gesture; report it honestly rather than pretending to click.
    const seen = consent.dialog
      ? `detected dialog "${consent.dialog.name}" (no live geometry)`
      : "none";
    d.record("gestures", `consent skipped: ${seen}`);
    return { consent, scan };
  }
  const c = center(consent.el.geometry);
  await d.json("gestures", {
    seed: 7,
    profile: { mode: "human-v1" },
    actions: [
      { action: "move_to", x: c.x, y: c.y },
      { action: "click", x: c.x, y: c.y, button: "left" },
      { action: "wait", ms: 300 },
    ],
  });
  d.record(
    "gestures",
    `consent ${consent.preferredReject ? "reject" : "accept/other"} clicked (human-v1)`,
  );
  // The dialog may have torn down; re-scan for fresh search-box geometry.
  const refreshed = await d.json("scan_affordances", { view: "all", include_geometry: true });
  return { consent, scan: refreshed };
}

// 4) Focus the search box (native mouse), type the query and press Enter.
async function runSearch(d, scan) {
  await d.maybeJson("wait_for_selector", {
    selector: "textarea[name=q], input[name=q]",
    state: "visible",
  });
  const boxCenter = (() => {
    const box = findSearchBox(scan);
    return box && center(box.geometry);
  })();
  if (boxCenter) {
    await d.json("mouse_actions", {
      actions: [
        { action: "move", x: boxCenter.x, y: boxCenter.y, steps: 6 },
        { action: "click", x: boxCenter.x, y: boxCenter.y },
      ],
    });
    d.record("mouse_actions", "focused search box at live rect");
  } else {
    // No live-layout box to click: focus by selector through the gestures tool,
    // which still routes a trusted native focus to the box.
    await d.maybeJson("gestures", {
      actions: [{ action: "focus", selector: "textarea[name=q], input[name=q]" }],
    });
    d.record("mouse_actions", "no search-box geometry; gestures focus-by-selector fallback");
  }
  await d.json("keyboard", { action: "type", text: QUERY, hold_ms: 35, interval_ms: 60 });
  d.record("keyboard", `typed query (${QUERY.length} chars) at human cadence`);
  const afterEnter = await d.json("keyboard", { action: "press", code: "Enter" });
  d.record("keyboard", "pressed Enter");
  // Google's search box is a <textarea>, which does not implicitly submit on
  // Enter; the real submit runs from a JS keydown handler. When Enter did not
  // navigate (or the box had no clickable box on a consent-gated layout), fall
  // back to a native form submit, which reaches /search or the /sorry/ challenge.
  if (!classifyNavigation(afterEnter.url).ok) {
    const submitted = await d.maybeJson("submit", {
      selector: "form[role=search], form[action*=search], form",
    });
    if (submitted?.url) {
      d.record("submit", "native form submit (Enter did not navigate)");
      return submitted;
    }
  }
  return afterEnter;
}

// 5) Resolve the navigation URL, waiting for /search if the snapshot lagged.
async function verify(d, afterEnter) {
  let navUrl = afterEnter.url;
  if (!classifyNavigation(navUrl).ok) {
    const settled = await d.maybeJson("wait_for_url", { url: "**/search**" });
    if (settled?.url) navUrl = settled.url;
  }
  const nav = classifyNavigation(navUrl);
  d.record(
    "verify",
    nav.challenge
      ? `/sorry/ challenge -> continue host=${nav.host} path=${nav.pathname} queryMatches=${nav.queryMatches}`
      : `host=${nav.host} path=${nav.pathname} queryMatches=${nav.queryMatches}`,
  );
  return nav;
}

function skipReason() {
  if (process.env.RUN_LIVE_GOOGLE !== "1") return "set RUN_LIVE_GOOGLE=1 to run (live network)";
  if (!existsSync(binary)) return `set TURBO_SURF_MCP_BIN to a built binary (looked at ${binary})`;
  return null;
}

async function main() {
  const skip = skipReason();
  if (skip) {
    console.log(`skip: ${skip}`);
    return 0;
  }
  const client = mcpClient(binary, [], { timeoutMs: 45000 });
  const d = driver(client);
  try {
    await client.call("initialize", {});
    await client.tool("set_mode", { mode: "secure" });
    await openPage(d);
    const scan = await perceive(d);
    const { consent, scan: afterConsent } = await handleConsent(d, scan);
    const afterEnter = await runSearch(d, afterConsent);
    const nav = await verify(d, afterEnter);

    const outcome = nav.ok
      ? nav.challenge
        ? "/sorry/ challenge (query proved, no organic SERP)"
        : "SERP reached (/search, query proved)"
      : `no SERP: host=${nav.host} path=${nav.pathname}`;
    const consentNote = consent.el
      ? "clicked"
      : consent.dialog
        ? "dialog detected, not clickable (no live geometry)"
        : "none present";
    console.log(`\nRESULT: ${outcome}`);
    console.log(`consent: ${consentNote}`);
    return nav.ok ? 0 : 1;
  } catch (error) {
    // Report the stage without leaking child stderr or live URLs.
    console.log(`\nERROR: ${error.message.slice(0, 200)}`);
    console.log(`steps completed: ${d.steps.join(" -> ")}`);
    return 2;
  } finally {
    client.kill();
    await client.closed();
  }
}

main().then((code) => process.exit(code));

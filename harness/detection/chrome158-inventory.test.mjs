// Offline regression for the Chrome 158 browser-API inventory (turbo-surf#556). The committed
// branded-Chrome-158 capture is the ground truth for what branded 158.0.8127.107 exposes; this
// pins the exact Navigator-member and global-interface deltas against the Chrome 156 fixture so a
// future profile edit cannot silently re-add the ad-auction surface, drop `install`, or resurrect
// XSLTProcessor. Pure data: reads two committed fixtures, launches nothing.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url)));
const chrome156 = read("./fixtures/chrome-identity-156.json");
const chrome158 = read("./fixtures/chrome-identity-158-branded-os-control-2026-12-04.capture");

const navigatorMembers = (fixture) => new Set(fixture.js.features.prototypes.Navigator);
const globals = (fixture) => new Set(fixture.js.features.globals);
const diff = (from, to) => ({
  added: [...to].filter((name) => !from.has(name)).toSorted(),
  removed: [...from].filter((name) => !to.has(name)).toSorted(),
});

// The 13 ad-auction / Protected-Audience Navigator members Chrome 158 dropped (present ≤ 156).
const AD_AUCTION_MEMBERS = [
  "adAuctionComponents",
  "canLoadAdAuctionFencedFrame",
  "clearOriginJoinedAdInterestGroups",
  "createAuctionNonce",
  "deprecatedReplaceInURN",
  "deprecatedRunAdAuctionEnforcesKAnonymity",
  "deprecatedURNToURL",
  "getInterestGroupAdAuctionData",
  "joinAdInterestGroup",
  "leaveAdInterestGroup",
  "protectedAudience",
  "runAdAuction",
  "updateAdInterestGroups",
];

// The Chrome 158 install surface the producer binding (turbo-dom#598/#599/#600) now exposes.
const INSTALL_SURFACE_GLOBALS = [
  "CanvasPaintEvent",
  "ElementGeometryUpdateEvent",
  "ElementImage",
  "HTMLInstallElement",
  "InstallResultEvent",
  "TrustedHTMLParserOptions",
  "oninstallresult",
];

test("the branded Chrome 158 capture is the measured 158.0.8127.107 build", () => {
  assert.equal(chrome158.browser.product, "Chrome/158.0.8127.107");
  assert.match(chrome158.browser.v8, /^15\.8\./);
});

test("Chrome 158 drops exactly the 13 ad-auction Navigator members and adds navigator.install", () => {
  const delta = diff(navigatorMembers(chrome156), navigatorMembers(chrome158));
  assert.deepEqual(delta.added, ["install"]);
  assert.deepEqual(delta.removed, AD_AUCTION_MEMBERS.toSorted());
});

test("the Chrome 158 Navigator prototype is 72 own names (71 members + constructor)", () => {
  const members = navigatorMembers(chrome158);
  assert.equal(members.size, 72);
  assert.ok(members.has("install"), "navigator.install is present");
  assert.ok(members.has("constructor"));
  for (const gone of AD_AUCTION_MEMBERS) assert.ok(!members.has(gone), `${gone} must be absent`);
});

test("Chrome 158 drops the XSLTProcessor global and adds the install-surface interfaces", () => {
  const delta = diff(globals(chrome156), globals(chrome158));
  assert.deepEqual(delta.removed, ["XSLTProcessor"]);
  assert.deepEqual(delta.added, INSTALL_SURFACE_GLOBALS.toSorted());
});

test("the ProtectedAudience interface constructor survives (only the Navigator members went)", () => {
  assert.ok(globals(chrome156).has("ProtectedAudience"));
  assert.ok(globals(chrome158).has("ProtectedAudience"));
  assert.ok(!globals(chrome158).has("XSLTProcessor"));
  for (const added of INSTALL_SURFACE_GLOBALS) {
    assert.ok(globals(chrome158).has(added), `${added} must be present in Chrome 158`);
  }
});

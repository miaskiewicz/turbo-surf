import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";

test("held Chrome streams choose the nearest eligible band", () => {
  const fixture = JSON.parse(
    readFileSync(new URL("./fixtures/h2-priority-bands-chrome156.json", import.meta.url)),
  );
  const source = readFileSync(new URL("./h2-priority-band-control.mjs", import.meta.url));
  assert.equal(fixture.sourceSha256, createHash("sha256").update(source).digest("hex"));
  assert.equal(fixture.browser.product, "Chrome/156.0.8078.80");
  const held = fixture.requests.filter(
    (row) => row.path.startsWith("/medium") || row.path.startsWith("/high"),
  );
  assert.equal(new Set(held.map((row) => row.connection)).size, 1);
  assert.deepEqual(
    held.map((row) => [
      row.path,
      row.streamId,
      row.priority.dependency,
      row.priority.weight,
      row.priority.exclusive,
    ]),
    [
      ["/medium1", 3, 0, 220, true],
      ["/high1", 5, 0, 256, true],
      ["/medium2", 7, 3, 220, true],
      ["/high2", 9, 5, 256, true],
      ["/medium3", 11, 7, 220, true],
    ],
  );
});

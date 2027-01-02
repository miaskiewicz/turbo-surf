// Pure-JS unit coverage of storage-state encode/decode: runs without the native addon.
import assert from "node:assert/strict";
import test from "node:test";
import { decodeStorageOrigins, encodeStorageOrigins } from "./storage-state.mjs";

test("storage-state survives empty localStorage lists and multiple origins", () => {
  const origins = [
    { origin: "https://a.example", localStorage: [] },
    {
      origin: "https://b.example",
      localStorage: [
        { name: "k", value: "v" },
        { name: "", value: "" },
      ],
    },
  ];
  assert.deepEqual(decodeStorageOrigins(encodeStorageOrigins(origins)), origins);
});

test("storage-state rejects non-string names or values", () => {
  assert.throws(
    () =>
      encodeStorageOrigins([{ origin: "https://x", localStorage: [{ name: "key", value: 42 }] }]),
    /must be strings/,
  );
  assert.throws(
    () =>
      encodeStorageOrigins([{ origin: "https://x", localStorage: [{ name: null, value: "v" }] }]),
    /must be strings/,
  );
});

test("storage-state rechunks large values through fromUnits without truncation", () => {
  // The decoder slices fromCharCode into 8192-unit chunks; exercise three chunks.
  const length = 8192 * 2 + 100;
  const value = "z".repeat(length);
  const origins = [
    {
      origin: "https://long.example",
      localStorage: [{ name: "big", value }],
    },
  ];
  const decoded = decodeStorageOrigins(encodeStorageOrigins(origins));
  assert.equal(decoded[0].localStorage[0].value.length, length);
  assert.equal(decoded[0].localStorage[0].value, value);
});

import assert from "node:assert/strict";
import test from "node:test";
import { deflateSync } from "node:zlib";
import { assertPixels, layoutRects } from "./layout-0811-fixtures.mjs";

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
  }
  return (crc ^ 0xffffffff) >>> 0;
}
function chunk(kind, body) {
  const type = Buffer.from(kind);
  const header = Buffer.alloc(4);
  header.writeUInt32BE(body.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(Buffer.concat([type, body])));
  return Buffer.concat([header, type, body, checksum]);
}
function image(width = 400, height = 220) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  const rows = Buffer.alloc(height * (width * 3 + 1), 255);
  for (let y = 0; y < height; y++) rows[y * (width * 3 + 1)] = 0;
  rows.set([255, 0, 0], 1);
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("layoutRects reads actual probe order and each fractional rectangle", () => {
  const oldDocument = Object.getOwnPropertyDescriptor(globalThis, "document");
  const elements = [
    { name: "outer", rect: { x: 1.5, y: -2, width: 30, height: 4.25 } },
    { name: "child", rect: { x: 3, y: 5, width: 7, height: 9 } },
  ];
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: {
      querySelectorAll(selector) {
        assert.equal(selector, "[data-probe]");
        return elements.map(({ name, rect }) => ({
          getBoundingClientRect: () => rect,
          getAttribute(attribute) {
            assert.equal(attribute, "data-probe");
            return name;
          },
        }));
      },
    },
  });
  try {
    assert.deepEqual(layoutRects(), [
      ["outer", 1.5, -2, 30, 4.25],
      ["child", 3, 5, 7, 9],
    ]);
    elements.length = 0;
    assert.deepEqual(layoutRects(), []);
  } finally {
    delete globalThis.document;
    if (oldDocument) Object.defineProperty(globalThis, "document", oldDocument);
  }
});

test("pixel gate decodes RGB, checks bounds and returns actual observations", () => {
  const png = image();
  assert.deepEqual(
    assertPixels(png, {
      name: "colors",
      pixels: [
        [0, 0, [255, 0, 0]],
        [399, 219, [255, 255, 255]],
      ],
    }),
    {
      width: 400,
      height: 220,
      pixels: [
        { x: 0, y: 0, rgb: [255, 0, 0] },
        { x: 399, y: 219, rgb: [255, 255, 255] },
      ],
    },
  );
  assert.deepEqual(assertPixels(png, { name: "empty", pixels: [] }).pixels, []);
  assert.throws(
    () => assertPixels(png, { name: "wrong-pixel", pixels: [[0, 0, [0, 0, 0]]] }),
    /wrong-pixel/,
  );
  for (const [x, y] of [
    [-1, 0],
    [0, -1],
    [400, 0],
    [0, 220],
  ]) {
    assert.throws(
      () => assertPixels(png, { name: "outside", pixels: [[x, y, []]] }),
      /sample must be in image/,
    );
  }
});

test("pixel gate rejects invalid PNG signature and wrong viewport dimensions", () => {
  assert.throws(() => assertPixels(Buffer.alloc(8), { name: "bad-signature", pixels: [] }));
  assert.throws(
    () => assertPixels(image(399, 220), { name: "wrong-width", pixels: [] }),
    /wrong-width/,
  );
  assert.throws(
    () => assertPixels(image(400, 219), { name: "wrong-height", pixels: [] }),
    /wrong-height/,
  );
});

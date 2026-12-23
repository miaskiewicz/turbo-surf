import assert from "node:assert/strict";
import { pngPixels } from "../hotpath/png-pixels.mjs";

export { requireFooterAddon as requireLayoutAddon } from "./footer-layout-fixtures.mjs";
export const LAYOUT_VIEWPORT = { width: 400, height: 220 };
const WHITE = [255, 255, 255];
const RED = [255, 0, 0];
const base =
  "body{margin:0;background:white}#parent{position:absolute;left:40px;top:30px;width:100px;height:80px;transform:translate(10px,20px)}#child{position:fixed;left:5px;top:7px;width:20px;height:10px;background:red}";
const nodes =
  '<div id="parent" data-probe="parent"><div id="child" data-probe="child"></div></div><div data-probe="unrelated">text</div>';
const pinned = `<style>${base}body{font:16px/18px Arial}</style>${nodes}`;
export const FIXED_CONTAINING_CASES = [
  {
    name: "original-normal-font",
    html: `<style>${base}</style>${nodes}`,
    rects: [
      ["parent", 50, 50, 100, 80],
      ["child", 55, 57, 20, 10],
      ["unrelated", 0, 0, 400, 18.5],
    ],
    chromeRects: [
      ["parent", 50, 50, 100, 80],
      ["child", 55, 57, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ],
    pixels: [
      [60, 60, RED],
      [80, 60, WHITE],
    ],
  },
  {
    name: "pinned-font-translate",
    html: pinned,
    rects: [
      ["parent", 50, 50, 100, 80],
      ["child", 55, 57, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ],
    chromeRects: [
      ["parent", 50, 50, 100, 80],
      ["child", 55, 57, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ],
    pixels: [
      [60, 60, RED],
      [80, 60, WHITE],
    ],
  },
  {
    name: "scale-origin-zero",
    html: `<style>${base}body{font:16px/18px Arial}#parent{transform:scale(2);transform-origin:0 0}</style>${nodes}`,
    rects: [
      ["parent", 40, 30, 200, 160],
      ["child", 50, 44, 40, 20],
      ["unrelated", 0, 0, 400, 18],
    ],
    chromeRects: [
      ["parent", 40, 30, 200, 160],
      ["child", 50, 44, 40, 20],
      ["unrelated", 0, 0, 400, 18],
    ],
    pixels: [
      [60, 50, RED],
      [95, 50, WHITE],
    ],
  },
  {
    name: "nearest-nested-transformed-owner",
    html: `<style>${base}body{font:16px/18px Arial}#inner{position:absolute;left:8px;top:9px;width:60px;height:40px;transform:translate(3px,4px)}</style><div id="parent" data-probe="parent"><div id="inner" data-probe="inner"><div id="child" data-probe="child"></div></div></div><div data-probe="unrelated">text</div>`,
    rects: [
      ["parent", 50, 50, 100, 80],
      ["inner", 61, 63, 60, 40],
      ["child", 66, 70, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ],
    chromeRects: [
      ["parent", 50, 50, 100, 80],
      ["inner", 61, 63, 60, 40],
      ["child", 66, 70, 20, 10],
      ["unrelated", 0, 0, 400, 18],
    ],
    pixels: [
      [70, 75, RED],
      [90, 75, WHITE],
    ],
  },
];
export const FIXED_SCROLL_HTML = `<style>${base}body{font:16px/18px Arial}#parent{overflow:hidden}#child{left:90px;top:47px}</style><div id="parent" data-probe="parent"><div style="height:200px"></div><div id="child" data-probe="child"></div></div>`;
export const FIXED_UNSUPPORTED_HTML = `<style>${base}#parent{transform:none;perspective:100px}</style>${nodes}`;
export const FIXED_UNSUPPORTED_ERROR =
  /fixed descendants of transformed ancestors require an unsupported containing block/;

export function layoutRects() {
  return Array.from(document.querySelectorAll("[data-probe]"), (element) => {
    const rect = element.getBoundingClientRect();
    return [element.getAttribute("data-probe"), rect.x, rect.y, rect.width, rect.height];
  });
}

export function assertPixels(png, fixture) {
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  const image = pngPixels(png);
  assert.equal(image.width, LAYOUT_VIEWPORT.width, fixture.name);
  assert.equal(image.height, LAYOUT_VIEWPORT.height, fixture.name);
  const observations = [];
  for (const [x, y, expected] of fixture.pixels) {
    assert.ok(x >= 0 && y >= 0 && x < image.width && y < image.height, "sample must be in image");
    const actual = image.pixel(x, y).slice(0, 3);
    assert.deepEqual(actual, expected, `${fixture.name} pixel(${x},${y})`);
    observations.push({ x, y, rgb: actual });
  }
  return { width: image.width, height: image.height, pixels: observations };
}

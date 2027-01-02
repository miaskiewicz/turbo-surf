import assert from "node:assert/strict";
import { pngPixels } from "../hotpath/png-pixels.mjs";
export { requireFooterAddon as requireMediaAddon } from "./footer-layout-fixtures.mjs";
export const MEDIA_VIEWPORT = { width: 120, height: 60 };
export const FORCED_BUTTON =
  "<style>html,body{margin:0;background:white}button{border:0;background:white;width:100px;height:36px}@media(forced-colors:active){button{border:1px solid black}}</style><button></button>";
export function assertForcedButton(png, active) {
  const pixels = pngPixels(png);
  assert.equal(pixels.width, 120);
  assert.equal(pixels.height, 60);
  assert.deepEqual(pixels.pixel(0, 18).slice(0, 3), active ? [0, 0, 0] : [255, 255, 255]);
  assert.deepEqual(pixels.pixel(2, 18).slice(0, 3), [255, 255, 255]);
  assert.deepEqual(pixels.pixel(100, 18).slice(0, 3), [255, 255, 255]);
}

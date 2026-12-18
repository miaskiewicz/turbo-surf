// Canonical records keep diagnostic aliases and guest hooks out of owned snapshots.
const __canvasHost = ops.op_interface_record_get(__document).canvasHost;
const __canvasSnapshotImageData = ImageData;
const __canvasSnapshotClamped = Uint8ClampedArray;
const __canvasSnapshotBytes = Uint8Array;
const __canvasSnapshotTrunc = Math.trunc;
const __canvasSnapshotAtob = atob.bind(globalThis);
const __canvasSnapshotParse = JSON.parse;
const __canvasSnapshotKeys = Object.keys;
const __canvasSnapshotOwn = Object.getOwnPropertyDescriptor;
const __canvasSnapshotIsArray = Array.isArray;
const __canvasSnapshotError = TypeError;
function __canvasSnapshotTargets() {
  const canvases = __resourceListApply(__resourceDocumentQuery, __document, ["canvas"]);
  const count = __resourceListApply(__resourceListLength, canvases, []);
  const result = { __proto__: null };
  let index = 0;
  for (let item = 0; item < count; item++) {
    const canvas = __resourceListApply(__resourceListItem, canvases, [item]);
    // SVG/MathML elements named canvas do not occupy HTML bitmap indexes.
    if (__canvasHost.size(canvas) !== null) result[index++] = canvas;
  }
  return result;
}
function __canvasSnapshots(frames) {
  const targets = __canvasSnapshotTargets(),
    keys = __canvasSnapshotKeys(targets);
  const result = { __proto__: null };
  for (let item = 0; item < keys.length; item++) {
    const index = keys[item],
      canvas = targets[index],
      context = __canvasHost.readContext(canvas);
    if (!context) continue;
    const snapshot = __canvasHost.snapshotJSON(context);
    const size = __canvasHost.size(canvas);
    result[index] = frames
      ? { __proto__: null, width: size[0], height: size[1], ops: snapshot }
      : snapshot;
  }
  return result;
}
__G.screenshotCanvasOps = () => __canvasSnapshots(false);
__G.screenshotCanvasFrames = () => __canvasSnapshots(true);
__G.restoreScreenshotCanvases = (json) => {
  if (typeof json !== "string")
    throw new __canvasSnapshotError("Canvas restoration requires an owned JSON snapshot");
  const snapshot = __canvasSnapshotParse(json);
  if (snapshot === null || typeof snapshot !== "object" || __canvasSnapshotIsArray(snapshot))
    throw new __canvasSnapshotError("Canvas restoration requires an indexed snapshot map");
  const targets = __canvasSnapshotTargets(),
    keys = __canvasSnapshotKeys(snapshot);
  for (let item = 0; item < keys.length; item++) {
    const key = keys[item],
      descriptor = __canvasSnapshotOwn(snapshot, key);
    if (!targets[key] || typeof descriptor.value !== "string")
      throw new __canvasSnapshotError("Canvas snapshot does not match the current document");
  }
  for (let item = 0; item < keys.length; item++) {
    const key = keys[item];
    // Targets are native-owned and no guest callback runs during this synchronous turn.
    __canvasHost.restoreJSON(targets[key], __canvasSnapshotOwn(snapshot, key).value);
  }
  return true;
};

// Asset export uses the producer's exact pixel proof, never the legacy draw log.
__G.exactCanvasAssetFrames = __createExactCanvasAssetSnapshot(
  __canvasHost,
  () => __resourceListApply(__resourceDocumentQuery, __document, ["canvas"]),
  (nodes) => __resourceListApply(__resourceListLength, nodes, []),
  (nodes, index) => __resourceListApply(__resourceListItem, nodes, [index]),
);

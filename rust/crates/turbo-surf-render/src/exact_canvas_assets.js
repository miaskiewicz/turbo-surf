// Private native readback only; drawing logs cannot prove complete paint state.
function __createExactCanvasAssetSnapshot(
  host,
  query,
  length,
  item,
  limits = {
    sourceBytes: 16777216,
    rgbaBytes: 67108864,
    perSourceBytes: 4194304,
    records: 256,
  },
) {
  const create = Object.create;
  const setPrototype = Object.setPrototypeOf;
  const array = Array.isArray;
  const integer = Number.isSafeInteger;
  const Failure = TypeError;
  const sizeOf = host.size;
  const contextOf = host.readContext;
  const snapshot = host.snapshotPatternSource;
  const { sourceBytes, rgbaBytes: aggregateBytes, perSourceBytes, records } = limits;
  const list = () => setPrototype([], null);
  const read = (plan) => {
    const pixels = snapshot(plan.canvas);
    if (pixels === null)
      throw new Failure(
        "Unsupported exact canvas asset readback: tainted or unproved drawing state",
      );
    if (
      pixels.width !== plan.width ||
      pixels.height !== plan.height ||
      !array(pixels.rgba) ||
      pixels.rgba.length !== plan.bytes
    )
      throw new Failure("Invalid native exact canvas asset readback");
    const record = create(null);
    record.index = plan.index;
    record.width = plan.width;
    record.height = plan.height;
    record.rgba = setPrototype(pixels.rgba, null);
    return record;
  };
  return () => {
    const nodes = query();
    const plans = list();
    let source = 128;
    let bytes = 0;
    let index = 0;
    for (let at = 0, count = length(nodes); at < count; at++) {
      const canvas = item(nodes, at);
      const size = sizeOf(canvas);
      if (size === null) continue;
      const canvasIndex = index++;
      if (contextOf(canvas) === null) continue;
      if (plans.length >= records)
        throw new Failure("Exact canvas asset capture exceeds the initialized-canvas limit");
      const width = size[0],
        height = size[1];
      const pixelBytes = width * height * 4;
      if (!integer(pixelBytes) || pixelBytes < 0 || pixelBytes > perSourceBytes)
        throw new Failure("Exact canvas asset readback exceeds the 4 MiB per-source limit");
      bytes += pixelBytes;
      if (bytes > aggregateBytes)
        throw new Failure("Exact canvas asset capture exceeds its aggregate RGBA budget");
      // Every RGBA number needs at most three digits plus a comma in JSON.
      source += pixelBytes * 4 + 256;
      if (source > sourceBytes)
        throw new Failure("Exact canvas asset source exceeds its JSON byte budget before readback");
      const plan = create(null);
      plan.canvas = canvas;
      plan.index = canvasIndex;
      plan.width = width;
      plan.height = height;
      plan.bytes = pixelBytes;
      plans[plans.length] = plan;
    }
    const canvases = list();
    const zeroSizedCanvases = list();
    for (let at = 0; at < plans.length; at++) {
      const plan = plans[at];
      if (plan.width === 0 || plan.height === 0) {
        zeroSizedCanvases[zeroSizedCanvases.length] = plan.index;
        continue;
      }
      canvases[canvases.length] = read(plan);
    }
    const result = create(null);
    result.canvases = canvases;
    result.zeroSizedCanvases = zeroSizedCanvases;
    return result;
  };
}

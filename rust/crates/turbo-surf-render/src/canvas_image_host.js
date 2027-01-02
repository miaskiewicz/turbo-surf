// Producer requests pixels only for a ready native image whose source still matches.
function __createCanvasImageResolver(readState, networkPixels, dataPixels, Bytes) {
  return (image, currentSrc) => {
    const state = readState(image);
    if (!state || state.currentSrc !== currentSrc) return null;
    const pixels =
      state.dataSource === null
        ? networkPixels(image, state.assetToken, currentSrc)
        : dataPixels(state.dataSource);
    if (!pixels) return null;
    // Native decode returns dense own indices; never call a guest Array iterator.
    const source = pixels.rgba,
      length = source.length,
      rgba = new Bytes(length);
    for (let index = 0; index < length; index++) rgba[index] = source[index];
    return {
      __proto__: null,
      width: pixels.width,
      height: pixels.height,
      rgba,
    };
  };
}

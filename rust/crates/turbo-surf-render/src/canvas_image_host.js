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
    return {
      __proto__: null,
      width: pixels.width,
      height: pixels.height,
      rgba: new Bytes(pixels.rgba),
    };
  };
}

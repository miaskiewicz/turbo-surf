/* eslint-disable no-underscore-dangle */
// Fonts start when parsing and applied styles are ready, independently of images.
let __fontStyleUpdated = false;
const __fontQueueMicrotask = queueMicrotask;
let __fontUpdateQueued = false;
let __fontPendingStyles = new __resourceSetConstructor();
const __resetFontReadiness = () => {
  __fontStyleUpdated = false;
  __fontUpdateQueued = false;
  __fontPendingStyles = new __resourceSetConstructor();
};
const __fontLoadResources = () => {
  if (
    !ops.op_window_active(__document) ||
    __documentRuntimeState.readyState === "loading" ||
    __setSize(__fontPendingStyles) !== 0 ||
    __fontStyleUpdated ||
    typeof __G.fontStyleUpdate !== "function"
  )
    return;
  __fontStyleUpdated = true;
  const loads = __G.fontStyleUpdate();
  for (let index = 0; index < loads.length; index++) __trackResource(loads[index]);
};
const __fontResourceStyleChanged = () => {
  __fontStyleUpdated = false;
  __fontLoadResources();
};
const __fontResourceInputsChanged = () => {
  __fontStyleUpdated = false;
  if (__fontUpdateQueued) return;
  __fontUpdateQueued = true;
  const generation = __fontPendingStyles;
  __fontQueueMicrotask(() => {
    if (generation !== __fontPendingStyles) return;
    __fontUpdateQueued = false;
    __fontLoadResources();
  });
};
const __trackStyleResource = (promise) => {
  const generation = __fontPendingStyles;
  __intrinsicApply(__intrinsicSetAdd, generation, [promise]);
  const finish = () => {
    __intrinsicApply(__intrinsicSetDelete, generation, [promise]);
    if (generation === __fontPendingStyles) __fontResourceStyleChanged();
  };
  __resourceThen(promise, finish, finish);
  return __trackResource(promise);
};

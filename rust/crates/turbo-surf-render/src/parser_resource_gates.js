/* eslint-disable no-underscore-dangle */
// The parsed snapshot contains later resources before the parser has reached them.
let __parserResourceScripts = new __resourceMapConstructor();
let __parserResourceElements = new __resourceMapConstructor();
const __parserResourcePending = __list();
function __finishParserResourceScript(element, skipped = false) {
  const state = __intrinsicApply(__intrinsicWeakGet, __parserResourceScripts, [element]);
  if (state && !state.done && (!skipped || !state.started)) {
    state.done = true;
    state.resolve();
  }
}
function __finishParserResourcePass(retired = false) {
  let pending = 0;
  for (let index = 0; index < __parserResourcePending.length; index++) {
    const state = __parserResourcePending[index];
    if (!state.done && (retired || !state.started)) {
      state.done = true;
      state.resolve();
    }
    if (!state.done) __parserResourcePending[pending++] = state;
  }
  __parserResourcePending.length = pending;
}
function __parserResourceScriptState(element) {
  let state = __intrinsicApply(__intrinsicWeakGet, __parserResourceScripts, [element]);
  if (!state) {
    state = { done: false, started: false, resolve: null, promise: null };
    state.promise = new __FetchPromise((resolve) => {
      state.resolve = resolve;
    });
    __intrinsicApply(__intrinsicWeakSet, __parserResourceScripts, [element, state]);
    __listPush(__parserResourcePending, state);
  }
  return state;
}
function __parserScriptPrecedesResource(script, resource) {
  if (!__htmlPolicyElement(script, "script")) return false;
  if ((__intrinsicApply(__resourceCompare, script, [resource]) & 5) !== 4) return false;
  const attribute = (name) => __intrinsicApply(__resourceAttribute, script, [name]);
  const kind = __lower(__trim(attribute("type") || ""));
  if (kind === "module" || kind === "importmap" || kind === "speculationrules") return false;
  if (attribute("nomodule") !== null) return false;
  return (
    attribute("src") === null ||
    (!__intrinsicApply(__resourceScriptAsync, script, []) && attribute("defer") === null)
  );
}
function __resetParserResourceGates(scripts) {
  __finishParserResourcePass(true);
  __parserResourceScripts = new __resourceMapConstructor();
  __parserResourceElements = new __resourceMapConstructor();
  const elements = __intrinsicApply(__resourceDocumentQuery, __document, ["iframe,img"]);
  const count = __intrinsicApply(__resourceListLength, elements, []);
  for (let index = 0; index < count; index++) {
    const resource = __intrinsicApply(__resourceListItem, elements, [index]);
    let pending = null;
    for (let at = 0; at < scripts.length; at++) {
      if (!__parserScriptPrecedesResource(scripts[at], resource)) continue;
      const state = __parserResourceScriptState(scripts[at]);
      pending = pending ? __resourceThen(pending, () => state.promise) : state.promise;
    }
    if (pending)
      __intrinsicApply(__intrinsicWeakSet, __parserResourceElements, [resource, pending]);
  }
}
function __parserElementResourceGate(frame) {
  return __intrinsicApply(__intrinsicWeakGet, __parserResourceElements, [frame]);
}
__resetParserResourceGates(__initialResourceScripts);

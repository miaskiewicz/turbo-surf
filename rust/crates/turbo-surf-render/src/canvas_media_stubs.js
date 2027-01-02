// PiP needs a platform window. Capture and OffscreenCanvas belong to turbo-dom.
(() => {
  "use strict";
  const owner = globalThis.HTMLVideoElement?.prototype;
  if (!owner || "requestPictureInPicture" in owner) return;
  const define = Object.defineProperty;
  const Exception = DOMException;
  const reject = Promise.reject.bind(Promise);
  function requestPictureInPicture() {
    return reject(
      new Exception("Metadata for the video element are not loaded yet.", "InvalidStateError"),
    );
  }
  define(owner, "requestPictureInPicture", {
    __proto__: null,
    value: requestPictureInPicture,
    writable: true,
    configurable: true,
    enumerable: true,
  });
})();

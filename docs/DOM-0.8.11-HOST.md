# Turbo-DOM 0.8.11 host integration

## Trusted single taps

The Playwright facade's `await page.touchscreen.tap(x, y)` uses native trusted
pointer and touch events. Coordinates are CSS pixels. Same-origin child frames
receive frame-local client coordinates, with native page scroll coordinates.
Focus, sticky user activation, touch cancellation, disabled controls, inert
content and modal/popover dismissal use the native host policy.

This path recognizes one tap. It does not expose a multi-contact or pan gesture
API. Initial shadow-tree hits remain explicitly unsupported. Synthetic
`dispatchEvent(new TouchEvent(...))` remains untrusted.

## Canvas capture and media sinks

Canvas capture uses the producer's `captureStream()` and
`transferControlToOffscreen()` implementations. A source document's render clock
captures a track once and fans the same frame out to its active video sinks.
Registrations are weak and stop on retirement. Track changes in an existing
stream can move playback to a same-origin source document.

Use a muted video for autoplay without user activation:

```js
video.muted = true;
video.srcObject = canvas.captureStream(0);
await video.play();
const track = video.srcObject.getVideoTracks()[0];
// Draw, then request the next manually captured frame.
track.requestFrame();
```

This work does not add a compositor, arbitrary media decoding, worker-side
OffscreenCanvas transfer or general graph transfer. Direct OffscreenCanvas
transfer is supported; unsupported mixed transfers reject before detaching
other objects. Picture-in-Picture remains unsupported.

The exact capture/VideoFrame path supports selected full-surface fills and
same-size image/video draws at `(0, 0)` with default drawing state. Other valid
draw calls remain callable, but exact capture readback can be unavailable until
a reset or a supported full replacement. These limits do not claim complete
Canvas 2D or media conformance.

## Image pixels and origin policy

Ordinary image loads keep header-only sizing. The private pixel resolver decodes
only when a ready, origin-clean native image needs pixels for a supported canvas
operation. It checks the current source and request generation, including for
detached images. Cross-origin redirects remain tainted without successful CORS;
a foreign `<base>` does not change the document's security origin. Opaque frame
origins remain restricted.

Decoded RGBA is limited to 4 MiB per source. Encoded resident image bodies share
a bounded cache of 60 weak image records and 64 MiB. Unsupported or evicted
sources can reject exact capture; the host does not invent replacement pixels.

## Source-scoped validation

The release branch selects verified local Turbo-DOM archives from exact source
`4ad6519a211d9ac2b7e0b31e2d207eead64fe99d`. The separate
[final-pin build receipt](evidence/dom-0811-final-pin.json) records the ordinary
addon build against that graph. Earlier functional controls and strict JS helper
coverage remain attributed to producer `790e72a5f` in the
[host integration receipt](evidence/dom-0811-host.json).

This pin includes reviewed producer layout performance improvements and native
UTF-16 fatal stream recovery. The dependency-only consumer validation checks
build and actual addon loading; it does not repeat the full suite or claim all
changed producer behavior was retested in Surf. Earlier functional and coverage
controls retain their exact source. The [previous1729 build](evidence/dom-0811-1729-build.json)
and artifacts remain saved. Producer full CI and registry availability remain separate.

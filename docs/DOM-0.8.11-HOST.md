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

The current lockfile selects the published crates.io Turbo-DOM 0.8.11 archives,
whose package VCS source is `e3b04b9aa37568f809c7b235343d30e0ee8a509c`.
The published tag and verified main head resolve to that same commit.
The [published-pin receipt](evidence/dom-0811-published-pin.json) records archive
checksums and the bounded consumer build/smoke against the stock registry graph.
This dependency-only update changes no Surf runtime source.

Earlier proof keeps its exact source. The [4ad final-pin receipt](evidence/dom-0811-final-pin.json)
records the prior ordinary addon build. Earlier host functional controls and
strict JS helper coverage remain attributed to producer `790e72a5f` in the
[host integration receipt](evidence/dom-0811-host.json). The
[previous 1729 build](evidence/dom-0811-1729-build.json) also remains saved.
The first-three feature receipt, [MCP evidence](evidence/mcp-first3-0811.json),
measures its recorded 4ad graph; it is not a new full-suite or coverage run on the
published graph. No Surf publication is claimed by this repin.

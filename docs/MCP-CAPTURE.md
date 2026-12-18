# MCP capture and content tools

These tools use the native Surf engine. The screenshot is a synthetic native
layout/paint result, not a browser compositor capture.

## Pixel density

`screenshot` accepts `deviceScale`, the number of output pixels per CSS pixel.
The CSS viewport stays fixed. PNG and SVG output report their actual pixel
width and height. Fractional products round to the nearest pixel with half-pixel
ties rounding up. A 3×5 CSS-pixel viewport at scale 1.5 produces 5×8 pixels.

```json
{"width":400,"height":220,"deviceScale":2,"format":"png"}
```

The scale must be positive and representable by the native painter. The scaled
surface must fit the screenshot pixel budget. `full_page` still grows to the
native content height; the returned height reflects the final scaled image.
History screenshots use the same scale option on their owned HTML/canvas state.

## Resident images and canvas assets

After `create_page`, call `capture_assets`:

```json
{"refs":["/logo.png"],"canvases":true}
```

`images` maps each found reference to base64 bytes of the original encoded
resource. `imageEncoding` is `base64-original-resource`; a PNG remains PNG and
an SVG remains SVG. This operation does not fetch a missing resource or claim
that arbitrary image formats have been decoded into RGBA. `generation` identifies
the native resident-image source state. Missing or evicted references are absent.
Image references are resolved by the existing resident-asset store, including
its original request reference, requested URL and final redirected URL.

Use `decoded:true` to export the selected resident images as PNGs instead:

```json
{"refs":["/photo.jpg"],"canvases":false,"decoded":true}
```

Here `imageEncoding` is `base64-decoded-png`. The existing native decoder checks
nonzero header dimensions against its 4 MiB RGBA limit before decoding, rejects
bad/unsupported data or size-only placeholders, applies EXIF orientation, and
encodes the real pixels as PNG. It does not refetch images or manufacture pixels
for unavailable decoders. Missing refs remain absent; an existing resident that
cannot decode rejects the operation. Decode and PNG encode run once per selected
resident, including when several aliases name it. Generation tokens distinguish
decoded PNG output from original resources.

Decoded export preflights a conservative PNG envelope before decoding:
`2 * (RGBA_bytes + max(width, height)) + 65536` bytes. The maximum source dimension
bounds the oriented row count and its filter bytes; 65536 bytes reserve PNG/zlib
framing. The envelope is charged as base64 once per output key, plus escaped JSON
keys and metadata. This can reject compressible images whose eventual PNG would fit.
Select fewer distinct aliases or images in that case. The native decoded response
is capped at 16 MiB even when `maxBytes` is omitted; omission preserves the prior
unrestricted native response only for the default original-resource mode.

`canvases` contains PNGs encoded directly from the producer's native exact
RGBA readback. This path does not replay a drawing log. Records carry their
document index, width, height, `mimeType: image/png` and base64 PNG bytes.
Initialized canvases with a zero width or height have no image pixels and appear
in `zeroSizedCanvases`. Uninitialized canvases have no retained 2D context to export.

The native readback supports blank contexts, its proved opaque integer rectangle
fills, and native pixel uploads/compositions for which exact pixels remain
available. Tainted or unproved drawing states reject. In particular, clipping,
shadowed fills and unsupported compositions cannot return guessed pixels. Canvas
reset/replacement can restore a supported state. Native readback is limited to
4 MiB RGBA per source and at most 256 initialized canvases per capture.

At most 60 image references, each 1–8192 bytes, may be selected. The encoded
response is limited to 16 MiB. Image selection deduplicates exact requested refs
and keeps the newest live resident matching each output key. Before base64
allocation, the native collector charges generation metadata, escaped JSON keys,
aliases and exact encoded lengths against the response budget. Each selected
resident is encoded once; aliases borrow that encoding. MCP reserves its own
response fields before passing the native `maxBytes` limit. Native API callers
using original-resource mode who omit `maxBytes` keep their previous response-size
behavior. The JS helper preflights every canvas's size, a 64 MiB aggregate RGBA
budget, and a conservative 16 MiB raw JSON source budget before any pixel readback.
Rust also rejects raw canvas source JSON above 16 MiB before parsing, validates
the exact frame dimensions and byte counts, then charges PNG/base64 output to
the remaining response budget one record at a time. A valid 4 MiB native source
can still exceed the JSON budget. Set `canvases:false` or select fewer image
references when a capture exceeds its budget. Unsupported states reject before
encoding; no raster-log fallback masks an unavailable native readback.

## Replacing content

`set_content` replaces the selected retained Page's HTML through its native
parser and resource lifecycle:

```json
{"html":"<h1>Ready</h1>","wait_until":"load","timeout_ms":5000}
```

`wait_until` is `load` (default), `domcontentloaded` or `networkidle`. Scripts and
resources follow the selected native lifecycle. The existing Window and its
state remain; the old document contents and resident image data retire. Scoped
snapshot refs are revalidated before use and removed controls cannot be reused.
HTML is capped at 16 MiB. Errors and deadlines reject; a rejected call can have
already changed the document, so inspect its current state before retrying a
non-idempotent application action.

`set_content` and `capture_assets` require a retained Page, and accept its
`target`, optional `document_generation`, `session_name` and `timeout_ms`.
Root Pages and popup targets are supported. These APIs do not expose child-frame
content replacement or child-frame resident image capture; a child-frame address
rejects instead of reading or mutating its parent.

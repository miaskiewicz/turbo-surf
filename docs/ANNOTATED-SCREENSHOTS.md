# Annotated synthetic screenshots

> WIP for #621. Preserved for later work; not validated or released.


Use `annotated_screenshot`, or `screenshot {annotate:true}`, after opening a
retained Page with `create_page`. The response contains a PNG as `base64`, its
physical `width` and `height`, and a `legend`. Each numbered legend entry has a
cached opaque semantic-snapshot `ref`, role, name and visible CSS-pixel `bbox`.
The refs can be used immediately by `click`, `fill`, `get_box` and the existing
ref-aware tools. A reference retains its Page/frame/generation: omitting address
arguments uses that captured scope; explicitly conflicting addresses reject.
Navigation, removal, target closure and the usual snapshot-cache expiry retire
refs. Names never substitute for native control identity.

`deviceScale` changes PNG density and label coordinates without changing CSS
layout. `full_page` includes lower document content. Controls outside the actual
capture surface are not labeled; partially visible boxes are clipped to that
surface. `max_marks` defaults to 50 and accepts 1 through 200. `max_bytes`
bounds semantic snapshot metadata, from 512 through 65536 (default 32768).
`count`, `total` and `truncated` describe the admitted marks and omitted controls.
A truncated result never claims it labeled every control.

The native actor captures serialized HTML, control identities, source indices,
and physical document scope in one turn. Before using source indices, the host
verifies that parsing the serialization preserved element tags and parent
structure. The screenshot and its boxes then use exactly the same immutable HTML,
CSS, resources, fonts, IDL form state, canvas state, viewport and native raster
options. Labels reuse the existing deterministic native PNG overlay.

Canvas pixels come from the existing private native exact RGBA readback. The
host seeds one canonical `putImageData` operation per nonzero initialized canvas;
it never replays authored draw logs for this mode. Native taint or unproved
drawing state rejects the whole capture, including clips or shadows that the
current native proof cannot certify. There is no fallback to approximate pixels.
Readback keeps the asset collector's 256 initialized canvas, 4 MiB RGBA per
source and 16 MiB source JSON limits. Zero-sized canvases contribute no pixels.

This is the synthetic screenshot tier, not a browser-compositor capture or a
promise of full live CSSOM fidelity. Stylesheet edits or other live state that
the existing serialized screenshot path does not represent retain that path's
limits. Box positions here describe the actual synthetic paint, so they do not
silently borrow geometry from a different live scene. No page-wide monkeypatch
or fabricated DOM element is used to align it.

The temporary selected-document projection is restored on success, error,
timeout and cancellation. References are committed only after the labeled PNG
and final deadline check succeed. A failed finalization preserves prior cached
refs. The existing cache keeps at most eight semantic snapshots; transactionally
staging it adds a bounded copy of those records.

Only PNG and the current document are supported. SVG annotations and history
snapshot images reject because their pixels cannot name current controls.
Scene capture accepts at most 16384 elements, 1024 retained controls and 65536
UTF-16 units of control metadata before serialization. Raw scene JSON is capped
at 16 MiB. Painting is capped at 16 × 1024 × 1024 physical pixels and 8 MiB of
encoded PNG, before and after labels. Native synchronous painting is bounded by
these sizes; an elapsed deadline is checked after painting and after complete
finalization as well as around asynchronous resource work. It does not claim
that a Tokio timeout can preempt synchronous native painting.

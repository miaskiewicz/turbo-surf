# Native layer-stack inspection

`layer_stack` reads an owned native page made with `create_page`. It does not
click, dismiss overlays, run a browser, or infer stacking order from HTML.
Static parsed pages return an explicit unsupported-mode error. A capture describes
the current committed documents; it does not wait for a future navigation. Old
document handles become stale when navigation commits.

## Root and selected frames

The default retained document and its descendants are included. Existing
`frame_select` state also applies; `frame_main` restores the main document.
Use the returned MCP `scope.frame` and `scope.document_generation` to address an
explicit nested frame. Physical decimal `frame_id` values are evidence IDs,
not MCP frame selector strings.

```json
{"name":"layer_stack","arguments":{"detail":"content"}}
```

```json
{"name":"layer_stack","arguments":{"frame":"frame-<owned-frame-id>","document_generation":1,"include_descendant_frames":false,"detail":"geometry"}}
```

Ancestor embedding metadata remains available for coordinate conversion.
Unrelated frame content is excluded. Cross-origin data uses existing trusted
host document ownership; this does not grant page JavaScript cross-origin DOM
access. Foreign, removed, navigated or stale frame/ref identities fail.

## Point and ref diagnostics

An existing snapshot or locator ref can identify the target in the same capture.
The result joins its actual native source ID and fragment IDs before returning
that ref. Inspection IDs alone are not action refs. Use existing scoped action
refs with `click`, `get_box` and other retained tools.

```json
{"name":"layer_stack","arguments":{"ref":"<existing-scoped-ref>","point":{"x":60,"y":60,"coordinate_space":"root_viewport"},"detail":"content"}}
```

Point evidence keeps native layout candidates separate from the trusted touch
policy target (`trusted_target_source_id`). The target uses the same existing
modal/inert policy as trusted input, without creating an input run or dispatching
an event. Raw candidates are labeled as preceding that policy. It is specific to that
point. It does not establish full-area pixel occlusion, enabled interaction, or
that no other reachable point exists. Unsupported hit or transform profiles have
explicit reasons. Published DOM 0.8.11 marks top-layer paint order unavailable.
When a tracked popover or fullscreen participant is active, point target evidence
is therefore unavailable. Native lifecycle membership and its capability flags
remain in `top_layer_membership`. This does not claim browser paint parity. Rectangle overlap and large z-index values do not prove a
blocker. Child paint stays inside its iframe embedding context.

## Bounds and content

| Input | Default | Maximum |
| --- | ---: | ---: |
| `max_items` | 2048 | 10000 |
| `max_content_units` | 16384 | 65536 |
| `max_bytes` | 4194304 | 16777216 |
| `timeout_ms` (MCP) | 5000 | 30000 |

`complete` describes the retained native graph. It does not override separate
point, coordinate, content or top-layer capability limits.

Native admission also bounds registered frame metadata to 1024 entries, selected
documents to 64, frame ancestry to 64, and the shared DOM preflight to 50000 node
visits and 2 MiB of estimated source bytes. DOM walk depth is capped at 256.
`max_content_units` is shared: retained native text, glyph records, raw HTML/text
UTF-16 units and raw-source node visits consume it. It is a conservative cap,
not a promise of a minimum text length.

`max_bytes` bounds the structured result, including added MCP scope/ref fields.
The separate process output policy also bounds the encoded tool envelope:
`TURBO_SURF_MAX_OUTPUT_BYTES` defaults to 1 MiB and allows up to 16 MiB. An oversized
envelope returns an explicit error; it does not return a partial graph.

Structural/geometry/content detail uses native producer records. Source records
report native `matches_disabled` and raw `inert_attribute` separately. General
per-source inherited/modal/shadow inertness is explicitly unavailable; point
targets apply the trusted native policy. Raw DOM HTML and
text are labeled separately from native rendered text. Content omissions must be
explicit. Graph/item/byte limits fail atomically rather than cutting parent,
context or clip links. There is no continuation token in schema version 1.
One absolute deadline covers reference resolution, capture and final structured-result encoding.
Native Rust work checks cancellation/deadlines between phases; a running layout
call is not interrupted halfway through. Source caps limit admitted input. Attribute
scanning can spend work before a source is rejected.

Deferred integration is tracked in [Surf #641](https://github.com/miaskiewicz/turbo-surf/issues/641),
linked to [DOM #670](https://github.com/miaskiewicz/turbo-dom/issues/670).

## Public Rust API

The typed options are `LayerCaptureOptions`, `LayerDetail`, `LayerPoint` and
`LayerCoordinateSpace`. Call `PageSession::capture_layer_stack(&document, &options)`
with an owned `DocumentHandle`; the result is immutable owned JSON. Use the existing
`PageSession::documents(target_id)` discovery API for root or child handles.
`capture_layer_stack_for_handle` additionally accepts an existing retained native
node handle; it validates the physical owner/source/fragment join in the same
capture. Native source IDs and capture-local inspection IDs are not retained node
handles.

## Validation

Validated with 53 focused native/MCP and related regression tests, 45 real main
stdio requests and a separate 5-request transport-cap process. All passed.
Strict touched-crate all-target Clippy, fmt, CC≤15, Biome, version, whitespace and
single-V8 checks passed. Authored mapped Rust coverage is 1293/1320 lines (97.95%)
and 168/196 emitted branch arms (85.71%); remaining gaps are listed explicitly.
See the [validation receipt](evidence/layer-stack-0811.json) for exact source,
artifact identities, coverage scope and limits. Published DOM stays at 0.8.11.

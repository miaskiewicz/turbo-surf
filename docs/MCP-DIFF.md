# Visual and URL comparisons

`screenshot_diff` compares a session PNG artifact (`baseline`) with the current
retained document. Open it with `create_page` first. Supply `selector` to crop
its captured document rectangle, or `full_page:true` to include document overflow.
The selector uses a trusted native capture transaction; missing/empty/outside
regions reject. Regions intersect the captured image and are never padded.
`target` and `document_generation` retain normal owner checks. Visual capture
currently requires a main-frame document; child-frame capture rejects explicitly.

```json
{"baseline":"artifact-id","threshold":0.02,"selector":"#main"}
```

The published Turbo-DOM 0.8.11 `compare_screenshots` implementation compares
straight-alpha RGBA, including stored RGB under alpha zero. Surf projects its
maximum absolute channel delta into a threshold: a pixel changes only when
`max(abs(RGBA difference))/255 > threshold`. Threshold accepts finite numbers
0 through 1, default zero. This is a numerical tolerance, not perceptual matching.
There is no resampling, alignment or antialiasing exception. Different dimensions
return `comparable:false` with both sizes, without a mismatch percentage or image.

Equal-sized comparisons return `changed_pixels`, `compared_pixels`,
`mismatch_percent`, and a PNG artifact descriptor `diff_image`. Changed pixels
are opaque magenta; unchanged RGB channels are divided by three and made opaque.
Read the bytes through `artifact_read`. Decoded images are limited to 16 megapixels;
encoded PNG input/output is limited to 16 MiB. Resident and inline images are
admitted before decoding: at most 4 MiB RGBA per source and 16 MiB RGBA total,
with at most 60 image sources. Unsupported or unbounded image metadata rejects.
Normal session artifact caps apply.
The existing exact `snapshot_compare` behavior is unchanged.

`url_diff` accepts `before_url`, `after_url`, `wait_until` (`load`,
`domcontentloaded`, `networkidle`; default load), and optional `screenshot:true`.
It opens two fresh isolated native pages. It imports no caller cookies, headers,
page, navigation history or references. Both captures use the caller viewport.
Only HTTP(S) URLs are supported. Target/frame/generation addresses do not apply.
The caller page remains usable after success, failure or cancellation.

A semantic comparison is always returned, using the existing bounded interactive
control snapshot/diff machinery (256 controls, 64 KiB projection). Independent
native handles have no cross-document identity: controls are matched by their
position in each captured control list. This exposes changes/additions/removals
without claiming stable DOM identity across URLs. Incomplete snapshots retain
`complete:false`; missing truncated content is not reported as removed.
With `screenshot:true`, the `visual` field returns the same pixel comparison;
`selector`, `full_page` and threshold apply to both independent captures.

`timeout_ms` accepts integers 1 through 30000 (default 30000). One absolute
outer deadline covers the entire command, both URL captures and comparison.
Work that finishes after its deadline rejects rather than reporting success.
All temporary pages and their owner handles are dropped on exit. Rendering is
synthetic; these results claim same-engine comparisons, not Chrome parity.

Capture reuses actual native CSSHost rules in cascade order, resident image bytes,
loaded native web-font registry, canvas pixels and IDL control paint state. It does
not refetch linked stylesheets, images or fonts. Missing/evicted resident images
reject. Shadow/container-scoped styles and relative stylesheet image provenance
that cannot be proved from the current host snapshot reject explicitly; they do
not fall back to a fresh network request or blank placeholder.

# Bounded snapshots and comparisons

`snapshot` without a `view` keeps the existing URL/title/link/element response.
Use `view: "interactive"` for compact visible controls or `view: "forms"` for
visible inputs, textareas, selects, and buttons. A forms view includes controls
outside a form. Each record contains its role, accessible name, value, checked
state, disabled state, form owner, and an opaque `ref`.

```json
{"view":"forms","max_controls":100,"max_bytes":32768}
```

`max_controls` accepts 1–256. `max_bytes` accepts 512–65536 and bounds the
serialized JSON result, including escaping, metadata, scope, and references.
An individual record is included whole or omitted. `total` reports the number
of matching controls and `truncated` reports omissions. Metadata that cannot fit
fails explicitly; the tool never returns an oversized successful response.

Static views read the parsed semantic DOM. A retained Page reads current native
IDL values and element identities from its live document. Its scope includes
`target`, optional `frame`, and `document_generation`. Actions may use `ref`
instead of a selector. The action checks that scope again and rejects replaced
documents, closed targets, removed controls, and expired references. A live ref
resolves to its native element handle; it never falls back to a positional
selector. Static mutations conservatively invalidate existing static refs.

## Baselines

Every compact capture returns an `id`. A session retains the last eight bounded
snapshots. Compare two captures with `snapshot_diff`:

```json
{"baseline":"snapshot-1","current":"snapshot-2","max_bytes":32768}
```

The result has `changed` (before/after records), `added`, and `removed` controls
in deterministic document order. Comparisons require the same view. An
incomplete baseline cannot prove an addition; an incomplete current capture
cannot prove a removal. Such comparisons set `complete: false`. A diff that
exceeds its byte budget returns an error. IDs and refs from evicted baselines
return an explicit expired-reference error.

## Synthetic PNG comparison

Use `snapshot_compare` with two stored PNG artifact IDs:

```json
{"before":"artifact-1","after":"artifact-2"}
```

The result reports both image dimensions, `changed_pixels`, and `equal`.
Comparison decodes RGBA pixels: different PNG metadata or compression alone
does not count as a visual change. Changed dimensions count added or removed
pixels. The operation accepts at most 16 MiB encoded PNG data and 16 megapixels
per image. Invalid PNGs and other MIME types fail explicitly. This is a
synthetic image comparison, not a claim of Chromium screenshot parity.

# Snapshot tree shaping

> WIP for #618. Preserved for later work; not validated or released.


The `compact`, `depth`, `selector`, and `include_urls` arguments opt `snapshot`
into a bounded structural response. Calls without these arguments keep their
existing legacy or `view` response. A shaped response keeps the usual snapshot
ID, scope, flat controls and opaque action refs, and adds a `tree` whose control
nodes carry those same refs.

```json
{"compact":true,"depth":4,"selector":"main, [role=status]","include_urls":true}
```

`compact:true` drops empty structural branches. It preserves text, controls,
status/live-region nodes and their actual ancestors. Text is collapsed and
trimmed; script, style, template, noscript and head content is excluded. Empty
status/live-region nodes remain visible as `status:true`. Display-none and
transparent subtrees are omitted. Visibility-hidden text is omitted while a
child with an explicit visible override can remain.

`depth` counts real parent/child edges, starting at zero for each selected root.
It accepts 0–64 and defaults to 64. `selector` uses strict CSS selector parsing
and includes every match in document order. Nested/overlapping matches each
produce a root; repeated appearances of one control reuse its ref, and the flat
control list counts it once. No selector match is a valid empty result. The
unscoped root is the document body, falling back to the document element.

`include_urls:true` adds resolved `url` fields to links with an href, using the
document's actual base URL. Any URL scheme can be represented. An invalid URL
sets `url_error:true`. Omitting the flag omits link URLs from the tree. The
`view` argument still selects interactive or form control refs; surrounding
text and structure remain available in either tree view.

## Bounds and completeness

Existing `max_controls` (1–256) and `max_bytes` (512–65536) limits apply to the
entire serialized shaped response, including the tree and refs. Byte trimming
keeps a document-order prefix of whole nodes with their ancestors, and retains
only controls whose nodes remain. The saved baseline contains exactly the
returned control refs. A failed shape leaves the snapshot ledger unchanged.

The collector visits at most 4096 source nodes, including ancestor checks,
comments and discarded blank text. It retains at most 4096 structural/text
records, 65536 UTF-16 units of normalized tree text/role/URL data, and 1024
source control records. Selector scope is applied before the control cap. It
uses iterative traversal. An omitted source record sets `source_truncated:true`; it never
pretends the unseen tail is empty. Source-limited control/node totals are
explicit lower bounds (`total_is_lower_bound:true`). Narrow the selector when
a large source exceeds those limits.

`matched_roots` counts selector matches, including roots later hidden or pruned.
`returned_roots` counts tree roots returned. `total_nodes` counts eligible nodes
after compact/depth shaping within the observed source; `returned_nodes` counts
whole nodes included in the byte budget. `depth_limited` and `byte_truncated`
identify their respective omissions.

`truncated` retains its conservative whole-page baseline meaning: selector
scoping, depth/source omissions or byte/control cuts make the baseline partial.
Existing `snapshot_diff` therefore cannot infer removals from a filtered view.
Compact pruning of empty non-control branches alone does not make the baseline
partial. Hint collisions are reevaluated after shaping for the refs returned.

## Retained documents

Live capture uses the retained Page's private native control identities and
captured DOM/style/URL intrinsics. One pinned native read collects the controls
and structural tree from the addressed document. It reads current input values
without rerunning page scripts. Returned scope includes the physical frame and
document generation. A child-frame ref carries its frame address, so an action
can pass the ref alone. An explicit target, frame or document generation must
agree with that ref. Replaced documents, removed controls and unknown/foreign
frames reject through the scoped-ref checks.

A physical document retains at most 8192 shaped control handles. Reaching the
limit rejects further admissions without expiring existing refs. Detached controls and controls adopted into another document are reclaimed
before refusing an admission; closing the Page releases
its remaining native handles. Ordinary snapshots preserve connected controls
already referenced by a shaped snapshot.

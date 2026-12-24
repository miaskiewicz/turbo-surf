# Semantic frame snapshots

On retained native pages, semantic shape, interactive and forms snapshots
inline accessible descendant frames by default. Static parsed pages have no
owned child documents; capture does not fetch or construct them from markup. Legacy no-argument HTML snapshots stay per-document.
Set `inline_frames: false` for one physical document. That native capture is
scoped, so its baseline stays partial for `snapshot_diff`: excluded child
controls are never reported as removed just because inlining was disabled.

Trees join through actual native embedding nodes. URL, order and duplicate
labels are not identities. Empty or inaccessible child trees are omitted.
A selector limits the selected document; admitted children use their full roots.
Refs carry Page, frame and document generation, so click/fill need no frame
switch. Conflicting addresses, foreign refs and stale documents fail. Static
root diffs keep their existing value-comparison behavior. Live and child diffs
keep physical document scope and generation; action refs always stay strict.

## Bounds

`frame_depth` defaults to 4, accepts 0 through 4, and counts the selected document
as level zero. Capture admits at most 64 documents from a topology of at most
1024 physical documents. MCP uses these fixed shared source bounds. Native `collect_mcp_frame_shapes`
callers can lower them through the options below:

| Option | Maximum |
| --- | ---: |
| `source_max_nodes` | 4096 |
| `source_max_units` | 65536 UTF-16 code units |
| `source_max_controls` | 1024 |
| `source_max_bytes` | 16777216 UTF-8 bytes |

Limits or deeper omitted descendants mark `source_truncated`. Empty frames alone
do not. Metadata, collection and freshness share one deadline and cancellation
signal. Changed identity, topology, tree, styles or emulation before commit fails.
Lazy style/media inputs settle before the baseline stamp. Collection does not
drain page tasks; existing retained-read progress happens first. Pending native
lifecycle effects can make a read stale, which returns an explicit error.

## Validation

The joint timezone/frame batch passed 130 focused tests and 26 real stdio MCP
requests. Cross-origin refs, automatic click/fill, stale/foreign refs, source
bounds, prototype poisoning and partial-diff correctness have actual controls.
See the [validation receipt](evidence/timezone-frames-0811.json) for exact coverage
scope and limits.

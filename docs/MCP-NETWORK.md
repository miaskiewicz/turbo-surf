# Retained network observations

Open a retained page with `create_page`. `network_read` returns native request and
response records for the selected target and document request context. Standard
`session_name`, `target`, `frame`, `document_generation` and `timeout_ms` apply.
`network_state` returns actual host pending-request/navigation counts and revisions.
The address read is host-owned; it does not serialize DOM or canvas state.

`network_read` accepts `after` (exclusive observer cursor) and `limit` (0–100,
default100). `network_detail` accepts an `id` from that list. Reads retain records;
they do not consume diagnostics or download captures. One native drain fans out
into each consumer. Native headers are redacted case-insensitively for Cookie,
Set-Cookie, Authorization and Proxy-Authorization. Default records never include
request/response bodies. Returned observer IDs are distinct from transport IDs.

`network_body` explicitly returns response bytes as base64. `max_bytes` is 0–1MiB,
default64KiB. Too-large, pending, unavailable, evicted or out-of-scope bodies reject;
they never return invented empty bytes. Partial native bodies retain their actual
`bodyIncomplete`/error flags. This is privileged deliberate data access; body
payloads may contain secrets even though default metadata redacts headers.

Retention is bounded to256records,16KiBmetadata perrecord,1MiB perresponse body,
and8MiB bodytotal. Metadata overflow is explicit; `history_lost` signals record
or upstream queue loss. Oldest records evict first. A subsequent runtime replacement
clears prior records without recycling observer cursors. Retired frames/targets and
stale generations reject through normal retained addressing. Contexts are isolated;
network activity counts are target-wide, while detail/body records are frame-context
scoped. Prior context observations are not reattributed to a replacement document.

Only requests actually recorded by the native transport appear. This tool does not
refetch missing bodies, fabricate TLS/DNS phases or install interception decisions.
Existing internal publish/wait/ack/discard plumbing stays internal: routing/mock/abort
control belongs to #599. MCP observational reads use the shared consumer fanout,
not a second raw queue consumer. Initial hydration observations are retained when
available; overflow remains explicit rather than a complete-history claim.

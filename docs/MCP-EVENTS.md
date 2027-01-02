# Session event observations

`events_read` polls host-owned native observations into the session cursor ring.
`after` is a non-negative integer cursor; omission reads retained history.
`events_clear` first collects queued observations, then clears retained history
without recycling the cursor. Reads and clears are session-wide; use
`session_name` for another session, not a target/frame/document address.

Console events contain `level`, original captured source `location`, and bounded
owned `args`. Each argument records its type and primitive text, or an opaque
object/function preview. Objects are not recursively inspected; these records
are observations, not live JS handles. At most32arguments and1024UTF-16units per
primitive text are retained, with explicit truncation. Legacy records without
owned arguments report `argsUnavailable:true`; raw handle IDs are never exposed
through this diagnostic stream.

Page errors preserve observed message/name/stack. Dialog events expose native
opening metadata and IDs; `dialog_respond`/`dialog_cancel` own their controls.
Request/response observations preserve their originating context and mapped
Page target. Default diagnostics redact cookie/auth headers case-insensitively
and drop request/response bodies. Explicit network-body reads are separate.

Each diagnostic row is bounded to16KiB. Oversized rows become an explicit
`truncated:true` marker rather than returning fake complete data. The ring keeps
1024entries and8MiB with oldest-first eviction. `oldestCursor` and `cursorGap` explain
when a caller-provided cursor predates retained history. Static captures and
retained native calls share the same projection contract.

Acceptance receipts must cover actual retained console/error/network events,
manual pending dialogs through stdio, independent network/download consumers,
cursor clear/overflow and closure. Source preparation alone is not a pass claim.

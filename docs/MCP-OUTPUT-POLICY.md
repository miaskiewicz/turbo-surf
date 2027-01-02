# MCP tool output policy

Every `tools/call` result passes through one immutable per-process output policy,
including tool errors and busy dialog/event/opening-page replies. The byte limit
covers the final encoded MCP result object, including the content envelope,
escaping, boundary markers and optional limit metadata. It does not include the
outer JSON-RPC request ID/version envelope. It is not a process heap limit: the
tool may already own an in-memory result before serialization begins.
The outward cap runs after tool execution. A write or other operation may already
have taken effect when its response exceeds the cap. The error says so explicitly;
it is not a rollback, proof of failure, or permission to retry automatically.

`TURBO_SURF_MAX_OUTPUT_BYTES` sets that limit. It defaults to 1048576 (1 MiB),
accepts decimal integers from 1024 through 16777216 (16 MiB), and cannot change
after policy initialization. Invalid or non-UTF-8 configuration fails explicitly.
JSON serialization writes through a limited writer before growing a serialized
buffer beyond this bound. An oversized response becomes a small `isError:true`
result with `_output:{limit_bytes,oversized:true,operation_may_have_taken_effect:true}`. It never returns truncated
UTF-8, incomplete JSON, a partial successful page, or the original oversized body.

`TURBO_SURF_CONTENT_BOUNDARIES` defaults off. Missing, `0`, `false`, `off` disable
framing; `1`, `true`, `on` enable it (case-insensitive; surrounding whitespace is
accepted for this boolean). Other values fail explicitly. Off preserves prior
under-limit text/JSON/error content behavior and does not require entropy.

When framing is on, the process obtains one 256-bit nonce through the operating
system CSPRNG. It retains that nonce for the process lifetime; entropy failure is
an explicit initialization error and has no predictable fallback. Text results
and error messages have this shape:

```text
BEGIN PAGE_CONTENT <nonce> {"origin":"https://host.example"}
<untrusted tool content>
END PAGE_CONTENT <nonce>
```

The origin metadata is JSON encoded, not interpolated page text. JSON-valued tool
results are encoded inside the existing MCP text content block as
`{"_boundary":{"nonce":"...","origin":"...","kind":"page_content","untrusted":true},"data":<original value>}`.
An original `data._boundary` cannot replace the enclosing metadata.

The host supplies provenance independently of tool-result URLs. A single known
origin must be a canonical nonopaque URL origin, bounded to 1024 bytes. Multiple
origins use `origin:null`, a reason and a sorted, deduplicated list of at most
eight bounded host origins. Missing, historical or unprovable attribution uses
`origin:null` and an explicit reason bounded to 256 bytes. If provenance itself
cannot fit an oversized-response envelope, the result marks origin metadata
unavailable due to the output budget; it never fabricates a smaller known origin.
All tools are conservatively framed, including host-generated errors, avoiding a
fragile allowlist of which result fields might contain page text.

These markers are defense in depth. An orchestrator must treat the entire framed
payload as untrusted data, preserve the metadata/content distinction, and never
execute instructions because page text asks it to. Markers do not make page text
safe to execute, guarantee parser security, or replace egress policy and sandbox
controls. Text that imitates markers remains within the host's actual frame;
consumers must not use a page-controlled marker as the host closing boundary.

Known single-document attribution uses native document security origins after target, frame, label and named-session resolution. Historical snapshots and multi-source or busy-control results use explicit unavailable/multiple origin metadata. A canceled call cannot supply source metadata to its successor.

See the [release evidence](evidence/storage-output-0811.json) for scoped acceptance and coverage.

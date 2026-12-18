# MCP element locators

> WIP for #617. Preserved for later work; not validated or released.


`get_by` accepts exactly one locator: `role`, `text`, `label`, `placeholder`,
`altText`, `title`, or `testId`. `testId` reads `data-testid`. A role locator may
also supply `name`, matched against the engine's existing accessible-name helper.
Other names, labels and leaf-text rules use the existing view matchers; this tool
does not install a second accessibility-name implementation.

```json
{"role":"button","name":"Save","exact":true}
{"placeholder":"Email","first":true}
{"testId":"row","nth":-1}
```

The default is case-insensitive substring matching, preserving the original
role/text/label behavior. `exact:true` uses case-sensitive equality after
whitespace normalization. Slash-delimited strings are literal text, not regular
expressions. `nth` is zero-based; negative indexes count from the last match.
`first:true` and `last:true` are shortcuts for `nth:0` and `nth:-1`. Only one
index option may be active. An index beyond the match set returns an empty list.

Results retain the original `{node,text}` fields and add an opaque `ref`.
Use that ref with input actions, or with `get_box` / `get_styles` in retained
mode. The legacy `node` number is a document-local native tree identifier, not
a cross-document action token.

Static locators use the current parsed document. Retained locators run the same
Rust view matchers against the actual addressed native tree, then retain those
actual nodes. They do not map indexes from serialized HTML onto a live page. Matching uses the
existing view matcher’s light-DOM scope; it does not pierce open or closed shadow
roots. Duplicate HTML IDs do not merge otherwise distinct native nodes.
`target`, `frame`, `document_generation`, `session_name` and `timeout_ms` use the
existing retained-address rules. A ref carries its stored frame when used; an explicitly conflicting
frame, target or document generation rejects. A ref cannot be combined with a selector or raw handle.

References expire after eight locator batches. Removed nodes, replaced documents,
foreign frames and expired refs reject. Static refs also reject if their generated
path no longer identifies the original native node. A later name change does not
turn a ref into a different node; repeat `get_by` to match the changed content.

A query accepts at most 8192 UTF-8 bytes per match string and returns at most
256 matches and 65536 encoded response bytes. Excess rejects explicitly; narrow
the query or select an index. Ordinary selector-based `query` is unchanged.

# Trusted double-clicks

Use the retained `mouse` tool with `action:"click"` and `click_count:2`.
The existing count path sends two complete native down/up/click sequences in one
input turn, with click details 1 and 2, then one trusted `dblclick` with detail 2.
It does not require two separately timed calls or guest event dispatch.

```json
{"name":"mouse","arguments":{"action":"click","x":40,"y":40,"click_count":2}}
```

Coordinates are top-level viewport CSS pixels, including when `frame` addresses
a same-origin child. `target`, `frame`, `document_generation`, `session_name` and
`timeout_ms` follow normal retained-page ownership and deadline rules. Open a Page
with `create_page` first. Resolve an element box with `get_box` when needed.

`click_count` accepts integers 1 through 3. Omission sends one click. For raw
`down`/`up` it selects the press ordinal; for `click` it selects the whole sequence.
Only a left-button release at detail 2 emits `dblclick`. Disabled controls keep
native click suppression. Event handlers may mutate or navigate after the first
click; later events follow current native hit-testing and ownership policy.

The same `click_count` field works inside `mouse_actions` batches. Invalid command
payloads reject before input starts. Runtime failures or cancellations can occur
after input begins; non-idempotent clicks are never replayed. Use `delay_ms` only
for the hold between each down/up pair; it is not a delay between separate calls.

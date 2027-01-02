# Popup, target and history tools

These tools use the existing `create_page` retained owner. They create no
browser process, extra actor, or copy of a Page. `session_name` selects an
isolated named session. Normal command deadlines apply: `timeout_ms` is
1–30000, default 5000, including queue time. Cancellation stops a pending wait;
already-created Pages and already-committed history are not rolled back.

`auxiliary_state` returns actor capability, lifecycle revision, root, targets,
frames, closed and overflow state. Events are returned only with `drain:true`,
which consumes the finite native lifecycle queue. An event's `url` or
`previousUrl` longer than 512 UTF-8 bytes is shortened at a character boundary;
`urlOriginalBytes` / `previousUrlOriginalBytes` reports the original size.
Target-list URLs stay complete. This is a bounded event projection, not a
complete history after native overflow. `auxiliary_wait` requires the canonical
decimal `revision` from a prior state read and waits for an actual change. A
future revision rejects. Both tools keep polling actual native work and remain
usable when the selected opener has closed and a popup survives.

`wait_for_popup` waits for exactly one live non-root Page. Optional `opener`
filters its actual opener, `url` matches the exact current URL, and `exclude`
contains up to 128 known Page IDs. Read state before triggering an action and
exclude prior IDs to distinguish a newly created popup from an older matching
one. More than one match rejects. The tool does not select, duplicate or take
ownership from an opener. An opener cleared by native noopener/COOP semantics
does not match an opener filter.

`adopt_target` takes `id` from the existing owner and returns that Page's current
public snapshot. Repeating admission creates no extra alias actor. Optional
`label` reserves a bounded session-local friendly target label. `select:true`
changes the default Page only after snapshot admission and clears a prior child
frame selection. Closed, foreign and conflicting `id`/`target` references reject.
`goto`, `reload`, `go_back`, `go_forward`, `select_target`, `close_target` and
`close_session` retain their existing behavior. Target labels work through the
common address resolver. Opening admission cancellation and whole-actor closure
use separate opaque lifecycle tokens; a Page ID is not an actor token.

`opening_state` returns `{id,phase,ready}`. The phase is `opening`, `ready`,
`closing` or `closed`. Pass its `id` token to `close_opening_target` to cancel
initial admission before publication, or to `close_actor` to retire the owner
and all its Pages. Successful close waits for native completion and thread join.
A close timeout means cancellation was requested but may still be in progress;
read `opening_state` again. Tokens from an older actor reject after reopening.

MCP `close_opening_target` retires the whole unpublished admission, including its
unpublished auxiliary Pages. This differs from NAPI's per-target opening-close
operation, which can leave surviving auxiliaries. Published popup Pages use
`close_target`; no additional MCP/NAPI lifecycle parity is implied.

`target_history` reads the selected `target` / `frame` / `document_generation`.
A main Page returns acknowledged native history metadata: entries, index and
revision, with no guest `history.state` payload. A pending private commit is
waited for under the same deadline. A child returns `kind:"addressed-frame"`
with its retained `responses` and same-document `local` entries/index. This is
addressed-frame history, not complete HTML joint session history. Local entries
are bounded to 256 and 131072 total UTF-16 URL units, with 16384 units per URL;
response metadata is bounded to 32 rows, 65536 UTF-8 URL bytes per row and 1 MiB
aggregate URLs. Overflow rejects without returning partial metadata. Guest
history payloads and response bodies are never copied into these results.

`configure_targets` takes a classic JavaScript `script`. It replaces this tool's
own future-document guest-init slot for the addressed target. Set
`context_wide:true` to affect future documents across this owner; do not combine
that option with `target`. It does not execute in an already open document.
Empty source removes only this slot. Private MCP driver source, prior bootstrap
sources and `init_script_add` registrations stay intact. Updates compile-check the
effective context and target classic source before changing configuration.
Validation uses at most 129 current owner Pages and deduplicates equal sources;
each effective context/target pair is at most 64 KiB. There are at most 33
configured scopes and 128 KiB total slot sources per actor; each combined guest
bootstrap is at most 32 KiB. A live slot cleared with empty source releases its
quota. Closed-target baselines are pruned before quota admission. Scripts run in the actual document
global realm before its page scripts. Errors during future execution surface as
initialization/navigation failures; prior executed effects cannot be undone.

These tools do not expose private engine JavaScript, background-tab freezing,
window UI, or a new navigation engine. A resolved frame still obeys the existing
native origin, sandbox and stale-document rules.

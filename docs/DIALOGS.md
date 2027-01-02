# Native dialog controls

A retained Page opened with `create_page` supports native `alert`, `confirm`, and
`prompt` calls. Without a configured host listener these dialogs dismiss, as in
the existing render API. `dialog_configure {enabled:true}` enables manual replies
for the selected Page. Add `context_wide:true` to enable it for other and future
Pages in the same session. Named sessions use `session_name` and remain isolated.

When a page action pauses in a dialog, send `dialog_pending` concurrently over
stdio. This host-only read bypasses the mutable Page actor queue. Its `dialogs`
records contain an opaque `id`, Page `target`, `type`, and lossless UTF-16
`messageUnits` and `defaultValueUnits`. A read accepts at most 65536 message/default
UTF-16 units across all pending dialogs in the session's broker, before filtering
by Page or `context_wide`. Larger metadata reports an error without copying the
payload, even when the selected Page's own text would fit. `context_wide:true`
reads the other Pages in this session too.

`dialog_respond {target,dialog,accepted,prompt_text?}` resumes exactly that pending
dialog. `accepted:false` dismisses normally. An accepted prompt uses its original
default when `prompt_text` is omitted, and preserves an explicitly empty string.
A stale ID, foreign target, or second response rejects. Frames share their owning
Page's broker; address that Page rather than passing a frame ID.

`dialog_cancel {target?}` aborts the Page's pending dialog channel, releasing the
paused guest operation with an error. Future dialogs on that Page stay canceled.
This matches the native cancellation API and differs from a normal dismissal;
use `dialog_respond` for dismissal. Request cancellation and execution deadlines
also release pending native requests. Closing a Page/session retires its broker
ownership.

## Explicit scope

The broker exposes Alert, Confirm, Prompt and
BeforeUnload kinds. The native document-leave gate is joined to navigation,
reload, cross-document history and close paths. It uses native activation,
cancelable events and host replies; see [Beforeunload](BEFOREUNLOAD.md) for its
bounded behavior and validation status. The simple `dialog_ops.rs` entry still
admits only alert/confirm/prompt: beforeunload comes from the leave lifecycle,
not an authored simple-dialog call.

Without manual handling, beforeunload prompts accept the leave; other dialogs
dismiss. During beforeunload dispatch, nested simple dialogs return their defaults
without starting another prompt. The ordinary initial `create_page` bootstrap
precedes retained dialog configuration and keeps the existing default policy.

One known mismatch remains: setting an `onbeforeunload` content attribute on a
fresh detached BODY does not publish that handler to its owner Window. The same miss occurs in the verified native
baseline without this Surf helper, so the control identifies an inherited native
inline-handler publication gap, not a Surf regression. Chrome invokes the handler
and requests cancellation. Detached handler properties work in the baseline,
helper and Chrome controls; the helper also supplies the connected BODY attribute
behavior missing in the baseline. This gap is not a
claim that all beforeunload dispatch is absent. Targeted trusted native lifecycle and MCP/stdio controls are recorded in the
[batch receipt](evidence/mcp-first3-0811.json), alongside accepted changed-code
coverage and its remaining gaps.

The stdio server accepts host dialog requests while an action runs. Other tools
stay queued. Notifications never emit replies. The bypass matches the main
handler's current request ID and argument validation, including its existing
lack of a JSON-RPC version check.

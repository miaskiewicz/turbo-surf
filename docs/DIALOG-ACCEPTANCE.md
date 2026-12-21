# Dialog exposure closeout (#586)

The retained MCP dialog tools were implemented with #609 and now share owned
session diagnostics with #610. Issue #586 tracks exposing those native dialogs to
an agent; closing this overlap does not add another dialog engine or count the
already-delivered implementation again.

Use `create_page`, then `dialog_configure` to enable manual handling. Read pending
requests with `dialog_pending` and answer the selected opaque ID with
`dialog_respond`. A reply accepts or dismisses once. Prompt text is optional;
omission retains the page's default, while an explicit empty string stays empty.
Root and named sessions use the same contract and independent owners. See
[dialog controls](DIALOGS.md) for arguments, limits and default policy.

## Acceptance map

| Requirement | Exact focused source/control |
| --- | --- |
| Real alert/confirm/prompt observation and accept/dismiss | `dialog_acceptance_tests::actual_alert_confirm_prompt_types_utf16_replies_and_defaults_reach_root_and_named_mcp` triggers each page API through MCP, checks lossless UTF-16 metadata and returned values, and rejects reply replay. |
| Omitted/empty/explicit prompt response; default policy | The same table covers all prompt replies. `unhandled_and_disabled_manual_dialogs_use_real_native_default_policy` checks default alert continuation, confirm false and prompt null through real page APIs. |
| Real beforeunload stay/leave/cancel | `dialog_tools::tests::genuine_mcp_beforeunload_stay_leave_and_cancel_keep_native_admission_atomic` verifies no navigation request before host consent, preserved document/history on dismiss and one fetch after accept. |
| Host controls during paused JS; named isolation and request cancellation | Binary tests `stdio_server::dialog_tests::` plus `stdio_server::event_tests::` exercise actual stdio serve while the guest waits. The latter also reads/clears diagnostics while the dialog is paused. |
| Ownership, stale IDs, deadlines and owner retirement | `dialog_tools::tests::` exercises public inputs and the broker; real prompt deadline and owner-drop controls verify cleanup. |
| Trusted beforeunload activation and native lifecycle | `runtime::before_unload::tests::` covers activation, event trust/cancelability, child realms, body/window handlers, navigation/reload/history/form/close, suppression, cancellation and teardown. |

These are test selectors, not a new pass receipt. Run them on the exact reviewed
published Turbo-DOM graph. Preserve actual commands, selected-test counts, exits
and source hashes with the batch evidence. Old #609 results remain attributed to
their original producer and source; they do not stand in for the current run.
New #586 authored code is acceptance tests and this guide. There is no new
production-line denominator from this closeout alone. New init-script behavior
in the same batch must have its own changed-code coverage proof.

## Explicit beforeunload boundary

The fresh detached BODY `onbeforeunload` content-attribute publication mismatch
remains documented in [beforeunload](BEFOREUNLOAD.md). That inherited native
inline-handler case was not changed by this closeout. Detached handler properties,
connected BODY attributes and normal activated Window handlers have separate
controls. This acceptance does not claim full HTML beforeunload conformance or a
new producer fix. No mutation API sweep is used to hide the limitation.

Current published-source results are recorded in [the scoped release receipt](evidence/mcp-init-touch-dialog-0811.json).

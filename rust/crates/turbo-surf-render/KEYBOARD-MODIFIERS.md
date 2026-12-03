# Held keyboard modifiers

This is the bounded keyboard prerequisite for native coordinate mouse input
(#534). It does not complete the full keyboard editing, layout and cadence scope
of #542.

`PageSession::modifier_input` and `modifier_input_in_document` accept typed
`ModifierCommand::Down { key }` and `Up { key }`. The existing native input array
also accepts `{"modifier":{"kind":"down","key":"Shift"}}` (or `up`). The
admitted keys are Alt, Control, Meta and Shift. They map to the corresponding
left physical code, location 1, and standard modifier key code. Unknown keys,
extra command fields and mixed-operation modifier steps are rejected before any
part of the request dispatches. An operation admits at most 1,024 modifier
commands. These commands do not insert text, simulate composition or implement
OS/browser shortcuts.

The private Page device retains held state across successful calls. Same-Page
frames share it, while another Page or popup starts unmodified. Main-document
navigation/reload retires held keys with the old device; it preserves only the
separately specified cursor position. Stale document handles cannot alter the
new device. There is no background repeat timer: an explicit repeated down
emits a keydown with `repeat=true`. Unmatched up emits a keyup with that modifier
released. Canceled keydown still changes physical held state, and keyup targets
the then-focused element. Modifier-only keydown grants no user activation.

Omitted mouse `modifiers` inherit the held state. An explicit array overrides the
flags for that mouse command, and `[]` means no modifiers. Overrides never mutate
held keyboard state, so success, failure and cancellation need no separate
restoration of mouse override state. Existing trusted type/press key events carry
the shared flags; this does not add shortcut editing implementations.

Each input operation retains its starting state until the host determines
success or failure. A later successful operation snapshots the resulting held
state. On an error, watchdog timeout or canceled future, cleanup restores the
starting mask only on the captured device. Cleanup emits no fabricated keyup or
late input; holds established by earlier completed calls remain intact. An old
document's cleanup cannot write into its replacement Page device.

The Chrome 156.0.8078.47 control, probe and source-bound fixture are in
`harness/detection/held-modifiers-*`. Native tests compare actual trusted event
rows, focus targets, modifier flags, repeat and cancellation against that control.
They also check pre-dispatch validation, timeout rollback, frame/Page isolation,
navigation and hostile guest prototypes. A production-factory unit test covers
idempotent cleanup and replacement-device rollback without exposing a guest
capability.

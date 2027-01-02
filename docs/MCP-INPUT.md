# Retained input tools

These tools require `create_page`. Standard `session_name`, `target`, `frame`,
`document_generation` and `timeout_ms` ownership and deadline rules apply.
Returned state is the public retained snapshot; cookies and private paint/canvas
fields are not part of the input reply. Calls are not replayed after failure.

`tap {x,y}` sends one trusted native touch tap. `dblclick {x,y}` sends the existing
native two-click sequence and trusted `dblclick`. Coordinates are top-level
viewport CSS pixels, finite and nonnegative, at most 10000000. Child-frame input
uses native frame routing. These tools do not add mobile/device emulation or a
multi-contact gesture API. Native touch restrictions remain documented in
[trusted touch](TRUSTED-TOUCH.md).

`drag` keeps the existing native HTML drag-and-drop lifecycle and typed admission.
The existing `mouse`/`mouse_actions` `click_count:2` option remains available;
`dblclick` is a first-class affordance over that same device.

`scroll {direction,px,selector?}` sends a trusted wheel. Direction is `up`, `down`,
`left` or `right` (default down); px is 0 through 1000000 (default 600). Without a
selector it uses the current native pointer. With `selector` or `ref`, it moves
to the selected element's center first. The hit element and its scroll ancestors
handle the wheel; the tool does not force an element offset behind the event's
back. A non-passive `preventDefault()` suppresses default scrolling; native frame
routing and Ctrl/Meta zoom rejection remain in force.

`scroll_into_view {selector|ref}` uses the native scroll-into-view operation,
centering block and inline axes with instant behavior. Scroll notifications are
queued for moved elements and the viewport. Missing, stale, foreign or conflicting
refs reject. This does not replace caller-required visibility or layout waits.

`dispatch_event {selector|ref,type,event_class?,init?}` creates an **untrusted** DOM
event and dispatches it through captured native constructors and `dispatchEvent`.
The default class is `Event`; CustomEvent, mouse/keyboard/pointer/input/focus/wheel,
drag/touch/progress/UI/error classes may be selected when available in the native
binding. The init dictionary is at most 8192 bytes and its ordinary defaults use
a null prototype; explicit bubbles/cancelable/composed fields must be booleans.
`isTrusted` cannot be supplied. Type names contain 1 through 256 bytes.

Raw dispatch does not invoke trusted input dispatch, synthesize user activation,
or expose host capabilities. Page handlers and ordinary untrusted-event default
actions may still run. Preventing a raw event's default is not a command error;
the reply is normal post-input state, not a `dispatchEvent` return-value report.
Use `tap`, `dblclick`, `mouse`, keyboard or drag tools when native trusted input
is required. Guest replacements of the public constructors/dispatch method do
not replace the host's captured capabilities.

Clipboard text is exposed separately by the [clipboard tool](MCP-CLIPBOARD.md).

Current scoped tests and coverage are recorded in [the release receipt](evidence/mcp-input-clipboard-0811.json).

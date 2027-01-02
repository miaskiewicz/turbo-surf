# Retained native Pages in MCP

`create_page` opts one MCP session into a live native Page owner. Supply `html`
and an optional `url`, or supply a URL to fetch. Existing tools keep their static
behavior until this call. No Chromium process is started.

The Page's V8 isolate, closures, listeners, timers, request state and live form
values survive tool calls. `evaluate`/`eval_js`, input, waits and screenshots use
that owner; they do not replay document scripts. Native work progresses during
tool calls. Waiting tools poll ready work with a finite deadline.

`list_targets` returns opaque native Page and frame references. Popups remain
owned targets when their opener closes. `select_target` changes the default;
`close_target` retires only that target. `close_session` drops the owner and its
thread. Stdio EOF first drains accepted requests, then drops the session. It does
not itself cancel an active request; send `notifications/cancelled` before EOF
when cancellation is required. A retained owner expires after five minutes with
no commands.

Tools accept `target`, `frame` and `document_generation`. These refer to actual
native document owners. A retired or foreign reference fails even if another
frame has the same URL or markup. Supplying a generation pins the operation to
that physical document. Leaving frame and generation unset permits a wait to
follow a target's committed top-level navigation. Authored evaluation runs in
the selected document's realm. Host reads use a private engine context.

Each owner has a queue of at most 32 commands. `timeout_ms` is 1–30000 (default
5000); queued time consumes that deadline. Evaluation source is bounded to
1 MiB, input to 256 steps, and HTML snapshots/results to 16 MiB. Retained DOM
history is bounded to 256 snapshots and 32 MiB of HTML. Canvas snapshots retain
owned pixels under the existing canvas memory limits. `clear_dom_history`
releases history without destroying the Page. Timed-out work reports an error;
subsequent healthy calls can use the same owner.

`initial_cursor` defaults to `{ "x": 0, "y": 0 }`. Explicit finite fractional
coordinates are preserved. Coordinates must lie inside the viewport. Setting
this baseline emits no pointer event. When omitted, the first pointer movement
has zero movement delta; an explicit seed establishes the movement baseline.
A deterministic rectangle is also supported:
`{"seed":"42","min":{"x":1.25,"y":2.5},"max":{"x":12.5,"y":15.75}}`.
The decimal string seed preserves all 64 bits. Bounds must be finite, ordered,
and inside the viewport. The native Page applies the policy before guest scripts;
new popups start with their own unseeded cursor. Mixed descriptors are rejected.
`set_extra_headers` updates future native fetches and navigations, including
existing retained Pages, without replacing storage or other context settings.
`set_cookie` updates the actual native context jar in its serialized actor job;
`get_cookies` reads that live jar, including cookies changed by page scripts.

Screenshots use current native canvas pixels and live form properties. A
separate paint projection leaves guest markup unchanged. Older screenshot
snapshots retain their own pixels; they do not share a mutable native bitmap.

`run_playwright` remains a separate lightweight script contract and is rejected
inside retained mode. Use the retained input, evaluation and wait tools there.

Live tool schemas list their selector/ref inputs, required values, enums,
limits and result shapes. Invalid typed wait states and URLs fail before acting.
Page selection, closing and viewport resizing cannot be scoped to a child frame.
A child `goto` follows its exact native iframe host and waits for that host's
actual load completion. A fragment-only navigation preserves the document and
closures. Child reload preserves the final committed request method and body,
including redirect rewrites. Re-measured on Chrome 158.0.8127.108 (loopback CDP
probe `harness/detection/history-navigation-control.mjs`, control
`fixtures/history-navigation-chrome158.json`): pushState/replaceState
entries reload with GET; an ordinary hash change preserves the original POST.
Reloading srcdoc uses the original source, not a serialization of mutated markup.

Child back/forward selects that frame's retained native response. It never
resubmits the original document request. A physical response traversal creates a
fresh document generation and executes its source in a fresh realm; scripts and
subresources may make their normal requests. Same-document traversal preserves
the physical generation and closures. Local history state uses native structured
cloning, preserving Maps, typed arrays and Dates. This is addressed-frame history,
not a claim of complete HTML joint history across sibling frames and their parent.

Stdio accepts `notifications/cancelled` with the original typed `requestId`.
Queued requests are removed before execution. Canceling active input drops its
execution future and clears that physical document's captured input run before
the next actor command. Already-dispatched events are not rolled back. Wait
cancellation stops the wait without closing the Page or its surviving popups.
The stdio backlog and each native actor queue are independently bounded to 32.
Each stdin JSON-RPC line is capped at 192 MiB before JSON parsing, allowing the
128 MiB bounded file payloads after base64 encoding. Oversized lines are drained
without retaining more bytes; malformed UTF-8 also returns an error. The next
complete valid request remains usable. Partial lines survive cancellation of
the pending read without losing or replaying bytes.
Native auxiliary limits allow 32 live popups and at most 128 creations per
owner; native history and pending navigation also have finite limits. Driver
frame-navigation receipts are capped at 32 and release their native retention
when dropped. Each child retains at most 32 responses and 32 MiB of combined
source, headers, request bodies and structured history state. Old entries are
evicted; an oversized current response is not retained for back/forward.
Receipts contain no strong V8 ownership outside their runtime. Canceled physical
traversal cannot advance the retained cursor. Same-document traversal checks its
owned receipt and command cancellation signal before it commits.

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
thread. Stdio EOF drops the session as well. A retained owner expires after five
minutes with no commands.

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

Screenshots use current native canvas pixels and live form properties. A
separate paint projection leaves guest markup unchanged. Older screenshot
snapshots retain their own pixels; they do not share a mutable native bitmap.

`run_playwright` remains a separate lightweight script contract and is rejected
inside retained mode. Use the retained input, evaluation and wait tools there.

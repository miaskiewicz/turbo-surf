# Beforeunload

The document leave gate dispatches a trusted, cancelable native `beforeunload`
event to each active document in the departing frame tree. A listener can call
`preventDefault()`, set a nonempty `event.returnValue`, or return a nonnull value
from `onbeforeunload`. The host shows at most one prompt for that tree, only with
native sticky activation and permission to show modals. Authored text does not
become the prompt text. These rules follow the [HTML beforeunload algorithm](https://html.spec.whatwg.org/multipage/browsing-the-web.html#fire-beforeunload).

Manual dialog control uses type `beforeunload` with blank message/default text.
Accept permits the pending leave. Dismiss preserves the current document and
history. With manual handling off, the default is accept, matching
[Playwright's dialog policy](https://playwright.dev/docs/dialogs).
Simple dialogs called during the event return their defaults without nested
prompts. Same-document history moves do not dispatch this event.

Forced session teardown does not prompt. Cancel and execution deadline abort a
pending leave and remove its modal request. The native tree gate is bounded to
256 live documents and returns an error above that bound.

Validation status: the native gate and shared navigation, reload,
cross-document history, authored navigation/form and close hooks are now joined
in source. Offline/native acceptance tests are authored. The JavaScript helper
unit suite reports 100% authored lines, branches and functions; that result does
not cover Rust or the full trusted leave lifecycle. Final native/MCP runs and
Rust line/branch coverage remain pending. Issue 609 is not yet accepted.

Known mismatch: a fresh detached BODY with an `onbeforeunload` content attribute
does not forward the compiled handler to its owner Window in the native helper
control. The Chrome 158 control returns a function, invokes it and requests
cancellation; both the native baseline without the Surf helper and the same
addon with the helper invoke nothing. This is an inherited native inline-handler
publication mismatch, not a regression introduced by Surf. Detached handler
properties work in all three controls; the helper supplies the connected BODY
attribute behavior missing in the baseline. A document-subtree
observer cannot see that detached attribute mutation. No mutation API sweep or
new producer requirement was added to hide the gap. Connected BODY attributes,
Window properties, inert documents and document-stream reset have separate
controls; their final native acceptance remains pending.

The local receipts are
[Chrome detached controls](../.evidence/surf-small-features-20261217/before-unload-detached-chrome158.json)
and [native baseline/helper comparison](../.evidence/surf-small-features-20261217/before-unload-detached-ownership.json).
The latter injects the helper into the verified native addon and uses public
untrusted dispatch; it is not proof of the complete trusted Rust leave path.

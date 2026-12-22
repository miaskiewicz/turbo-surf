# Frame selection and Page labels

`frame_select` accepts exactly one `selector`, `name`, `url`, opaque frame `id`,
or scoped iframe `ref`. A selector/ref addresses an actual iframe owner in the
current parent document; name and URL match exact native metadata across the
selected Page's current child frames. Missing, nonframe, ambiguous, stale or
foreign matches reject. Names and URLs do not grant parent-script access to a
cross-origin document. Selector queries are native and do not call page-replaced
DOM getters. Query strings are bounded to8192UTF-8bytes; resolution rejects over
1024host contexts before enumeration and over65536native DOM nodes for selectors.
These are this tool's work limits, not a browser-wide frame quota.

A successful selection affects later supported document reads, screenshots,
input, waits, navigation, network reads and history. Explicit frame or generation
arguments override the default. A scoped ref carries its own document scope.
An explicit different Page does not inherit another Page's frame. Actor/session
controls and unknown tools never silently acquire a frame address.

The saved selection binds the actual physical frame document ID and generation.
Full navigation or removal may retire that lease; following calls reject rather
than silently switching to a parent or replacement. `frame_main` returns to the
Page's current main document without navigation and recovers stale selection.
Page-wide name/URL/id selection can also select a current frame after retirement;
selector-relative recovery may first require `frame_main`. Selecting another Page
clears its old default frame selection.

`create_page` accepts an optional nonempty `label` up to128UTF-8bytes. Labels must
not start with reserved `page-`/`frame-` namespaces and are unique within one
session, with at most64reserved labels. They alias canonical IDs in target
arguments, select/close/adopt Page IDs, popup opener/exclusion arguments, history
and dialog controls, including paused-dialog host controls. List responses retain
canonical IDs and add their `labels`. Named sessions have independent mappings.
Only one live owner is allowed. After joined actor closure, `create_page` can
open another owner; old labels remain reserved until `close_session`. Existing
popup targets can be adopted and labeled.

Raw retained Page snapshots and frame-selection results include `main:boolean`
from the native document. An explicit frame ID can name the main document, so
address presence alone does not classify a child frame.

A label is committed only after successful native Page admission. Closed labels
stay bound to their closed canonical ID and cannot silently rebind to a different
Page. `close_session` clears this owner's aliases; a newly created owner has fresh
canonical IDs. Opening lifecycle tokens and artifact IDs are not Page labels.

Actions are not replayed after failure. A timed-out frame lookup leaves selection
unchanged; script, network and cleanup semantics remain the shared retained
engine's contract. This surface does not add background-tab throttling, browser
windows, a new target engine, or iframe snapshot inlining.

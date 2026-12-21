# Session init scripts

`init_script_add` accepts exactly one `script` string or explicit local UTF-8
`path`. Scripts are classic JavaScript, syntax-checked without running them.
They run in registration order before page scripts in each future document,
including new popup targets and full navigations. Global lexical declarations
use the actual document realm; scripts are not wrapped in guest functions.

`all_frames:true` also selects child documents. Its default is false: only the
main document of each page/tab is selected. Frame classification uses native
context ownership, not page-replaceable `window.top` or `frameElement` getters.
The standard named-session selection applies. Document addresses do not apply.

`init_scripts_list` returns IDs, byte sizes and frame scope without source text.
`init_script_remove {id}` changes future initialization for open and future targets.
It does not undo assignments, listeners or other effects already run. Registering
an init script does not execute it in the current document. Restoring an existing
document does not replay initialization in that same realm.

Limits are 32 scripts, 32 KiB UTF-8 per script and 128 KiB total. Explicit paths
must name regular files. Missing/oversized/non-UTF-8 files, invalid syntax and
quota failures leave the registry intact. IDs belong to one session and are not
recycled after removal. Owner replacement and registry commit are one synchronous
transaction. Cancellation before that transaction makes no change; cancellation
racing a completed transaction may leave the full registration applied. Read the
list to resolve an interrupted caller's outcome.

User code runs after engine setup and before authored page code. It shares that
page's guest realm and cannot access the private engine namespace. Init runtime
exceptions fail initialization rather than pretending the hook succeeded.

`timeout_ms` admits integer values from 1 through 30000 (default 5000). It governs
an existing owner's command stage. Explicit file I/O and syntax compilation occur
before that stage; their byte limits do not promise a wall-clock I/O deadline.
Guest hooks run under the page execution budget, including initial parsed frames.
See [the scoped release receipt](evidence/mcp-init-touch-dialog-0811.json).

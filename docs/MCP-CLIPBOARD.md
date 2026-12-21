# Document clipboard text

`clipboard {action:"get"}` reads text; `clipboard {action:"set",text:"..."}`
sets it. The tool and that document's `navigator.clipboard` use the same buffer.
This is an in-memory document buffer, not the operating-system clipboard.
The tool does not synthesize paste events or claim native Ctrl+V behavior.
A page's own paste handler can read seeded text through `navigator.clipboard`.

The standard retained `session_name`, `target`, `frame`, `document_generation`
and `timeout_ms` arguments apply. Buffers belong to actual documents; child
frames and new documents do not borrow another document's clipboard. Closed,
foreign and stale addresses reject. The native document Permissions Policy
applies equally to page and host reads/writes; denied access is not bypassed.

Host text is limited to 65536 UTF-16 units and MCP input to 256 KiB UTF-8.
Oversized host writes reject without replacing prior text. Page writes retain
the existing API behavior; host get rejects oversized page values before copying
or serializing them. Unicode, newlines and empty strings
round-trip. A page may hold lone UTF-16 surrogates; MCP get rejects those values
explicitly instead of silently replacing them. Setting valid text recovers the
buffer. Host access uses captured private functions and primitives, so replacing
public navigator methods, String or serialization prototypes cannot forge it.

A timeout or cancellation racing a completed synchronous set may leave the full
new value applied. Read it back to resolve an interrupted caller's outcome.
Requests are not replayed and text is never partly committed or truncated.

Current scoped tests and coverage are recorded in [the release receipt](evidence/mcp-input-clipboard-0811.json).

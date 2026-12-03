# Worker Request boundary

Dedicated workers have realm-owned `Request`, `Headers`, and `Response` values.
The Request tests compare constructor defaults and body ownership with the
checked-in Chrome for Testing 159 control. They also exercise real Blob and
local HTTP fetches, binary bytes, signals, and body stream locking.

Request bodies accept strings, ArrayBuffers, views, and worker Blob values.
A ReadableStream supplied as an upload body rejects explicitly. Multipart
FormData and URLSearchParams body semantics are not implemented. Request
cache, integrity, referrer, and referrer-policy properties are retained on the
object; these options are not yet wired to worker network admission. Streaming
network responses remain unsupported.

# Web Storage and IndexedDB tools

Requires `create_page`. All tools use the addressed retained Page/frame, selected frame default, optional `target` (Page ID or label), `frame`, `document_generation`, `session_name` and one `timeout_ms` in 1..30000. Native storage eligibility, partitioning, quota and peer storage events apply. The reply reports actual origin; no arbitrary origin argument or cross-session storage override exists. `storage_inspect` remains read-only and compatible.

| Tools | Arguments | Result |
|---|---|---|
| storage_export / storage_clear | area: local or session | bounded entries / committed acknowledgement |
| storage_get / storage_set | area, key; set also value | found/value / committed acknowledgement |
| storage_import | area, entries[{key,value}], mode: merge(default) or replace | atomic committed acknowledgement |
| indexeddb_get / indexeddb_set / indexeddb_clear | existing database and store; get key, set value with optional key | found/value, committed acknowledgement with generated key, or committed clear |

Web Storage keys/values use normal JSON strings. A `{"utf16":[55296]}` scalar preserves an isolated UTF-16 surrogate. Read replies use strings for valid Unicode and the tagged form when needed. Empty strings are valid. The private engine wire always carries code units; this does not create a second storage store. Web write replies contain `{origin,area,committed:true}` rather than echoing secrets or a second key representation.

IndexedDB uses the actual existing database/object-store transaction. A missing DB/store is an error; reads must not create or upgrade a schema. A missing key returns `found:false` without value; stored JSON null returns `found:true,value:null`. Presence is checked with `getKey` in the same read transaction. A stored `undefined` value is present but outside the JSON subset and rejects explicitly. An omitted put key lets existing inline keyPath/autoIncrement rules decide it. Writes acknowledge only transaction completion, never just request success. Unsupported Date/binary/cyclic/custom structured-clone projections reject explicitly. JSON-subset keys are strings, finite numbers within ±9007199254740991, and arrays of those keys (including empty arrays). Values may also contain objects, booleans and null. Integer precision is never silently rounded through transport.

Every call accepts `max_bytes` 512..1048576 (default32768) for its serialized result. Web scalar maximum65536 UTF-16 units; import maximum256 entries and131072 total units, with duplicate decoded keys rejected. IDB database/store names allow empty strings and at most1024 UTF-16 units. IDB key/value JSON is bounded to depth32,4096 nodes and256KiB. Fixed native commands are bounded to1MiB before queueing. Write reply size and supported generated keys must be admitted before committing. Readable projection may enlarge escaped read text and can fail its read-only output budget honestly.

Examples:

```json
{"area":"local","key":"theme","value":"dark"}
```

```json
{"area":"session","mode":"replace","entries":[{"key":"token","value":"example"}]}
```

```json
{"database":"app","store":"settings","key":"theme","value":{"enabled":true}}
```

Import stages the full selected area before mutation; invalid/quota/canceled precommit import must leave it unchanged. Cancellation/deadline aborts still-active owned IDB transactions and closes owned connections. If a transaction committed before cancellation, the tool must not claim it rolled back. A pending open cannot always be synchronously aborted; late success closes immediately and cannot publish a canceled reply. A failed bounded cleanup retires the affected Page; if that retirement fails, its runtime closes. The caller receives an explicit error.

The [MCP output policy](MCP-OUTPUT-POLICY.md) also applies. Its final encoded-response limit runs after the tool; a committed operation cannot be rolled back merely because its response is too large. Do not retry automatically after that error.

Exact commands, source identity, measured authored coverage and remaining limits are in the [release evidence](evidence/storage-output-0811.json).

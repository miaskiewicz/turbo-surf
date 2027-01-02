# MCP performance observations

`performance` reads the selected retained document. Call `create_page` first.
The standard `session_name`, `target`, `frame`, `document_generation` and
`timeout_ms` arguments apply. The response carries its exact document `scope`.

```json
{"max_resources":100}
```

`max_resources` accepts integers 0 through 256, default 100. Reading is
nondestructive: it neither clears the public timeline nor consumes network events.
The collector itself runs synchronously without pumping timers or network work;
the retained tool keeps the normal native-read progress/deadline policy.

The versioned `turbo-surf-observed-v1` model returns observed navigation phase
milliseconds relative to its `timeOrigin`: DOM loading, interactive, DCL start/end,
DOM complete and load start/end. An unobserved phase is `null`, not a fabricated
zero. Navigation `startTime:0` denotes that observed origin. `duration` remains
null until load end has been observed. This origin starts the document runtime;
it is not the start of an earlier host fetch.

Resources are parser/declarative script, image, stylesheet and CSS observations.
Their start, duration and response-end timestamps come from the runtime's existing
resource recorder. This does not cover fetch, XHR or beacons. The host keeps the
first 256 resource records per document independently of guest timeline clearing.
`resources_seen` counts all valid observed recorder calls; `resources_returned`
and `resources_truncated` explain the chosen bounded projection. Names are capped
at 1024 UTF-16 units with `name_truncated`; initiator types at 32 units. The summed
resource durations cover all observed recorder calls, including overlap; this is
not total page wall time or exclusive CPU time.

The snapshot reads private captured state and intrinsics. Replacing public
`performance` methods, entry prototypes, JSON serialization or object prototypes
does not forge its measurements. It retains no V8 values outside its document.

DNS/TLS/connection/request/response navigation phases are not measured by this
timeline. Transfer/encoded/decoded resource sizes are `null`; the tool never
presents the public buffer's placeholder zero sizes as measurements. LCP, CLS,
FCP and INP are unavailable. This tool does not claim browser-paint vitals,
CPU profiling or trace support. Closed, foreign or stale document addresses,
invalid quotas and native execution failures reject.

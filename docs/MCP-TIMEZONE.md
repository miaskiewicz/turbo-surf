# MCP timezone control

`set_timezone` changes the native timezone default for one Surf session. The native isolate supplies the default for both Date and Intl. Surf does not change the host process `TZ`, host ICU state, geolocation, language, proxy, or other sessions.

## MCP calls

Set a zone before opening or rendering a page:

```json
{"name":"set_timezone","arguments":{"timezone":"America/New_York"}}
```

The result is a native status object:

```json
{
  "timezone":"America/New_York",
  "configuredTimezone":"America/New_York",
  "source":"explicit",
  "scope":"isolate"
}
```

`timezone` reports the native resolved identifier. `configuredTimezone` reports the supplied identifier, so aliases can differ from the resolved value. `source` is `explicit`, `startup`, or `host`. `scope` is always `isolate`.

Use `session_name` to choose a named session:

```json
{"name":"set_timezone","arguments":{"session_name":"east","timezone":"Asia/Kolkata"}}
```

Named sessions have independent settings. Creating a named session does not copy the root session's explicit override.

Read `stealth_status` for the same native object in its `timezone` field. A live session reads its owner isolate. An inactive session resolves its setting through a short-lived native isolate without running page scripts.

Reset the explicit override:

```json
{"name":"set_timezone","arguments":{"timezone":null}}
```

The `timezone` key is required. Omitting it is an error; it does not mean reset. A non-null value must be a nonempty string of at most 256 UTF-8 bytes without NUL. Native ICU validates the actual identifier. Surf does not trim the string or guess validity from a pattern.

A queued operation cancelled before execution changes nothing. Once the native
update commits, disconnecting the caller does not undo it. The session keeps the
committed setting for later static evaluation and page creation. Read
`stealth_status` to confirm the current default.

The only accepted fields are `timezone` and optional `session_name`. A session name must contain 1 to 128 UTF-8 bytes. `target`, `frame`, `document_generation`, `ref`, `timeout_ms`, and unknown fields are rejected. This setting belongs to the owner isolate, so it cannot select one frame. A stale implicit frame selection does not change the timezone operation's scope.

Invalid input leaves the native override and stored session setting unchanged. A native failure is returned as an error, without a success acknowledgement or cache update.

## Startup and reset

Set `TURBO_SURF_TZ` before initializing the Surf native platform:

```sh
TURBO_SURF_TZ=Asia/Kolkata turbo-surf
```

Surf freezes the environment value once at the first platform/runtime initialization. Later edits to the environment do not change that frozen default. An absent or empty value leaves the host default in place.

An invalid nonempty startup value fails native runtime initialization before authored scripts run. A valid explicit session override takes precedence over an invalid startup value. Resetting that session to `null` tries the frozen startup value again; if it is invalid, reset fails and keeps the prior explicit override.

Without an explicit override, status reports `source: "startup"` and the configured startup identifier, or `source: "host"` with `configuredTimezone: null`.

## Runtime scope

All Window realms, frames, popups, and Worker realms in one owner isolate share the default. An update changes Date local-time methods and the default for newly created Intl formatters. Existing Date values keep their epoch timestamps; their local-time views use the current default. Existing Intl formatter instances keep the timezone captured when they were created. An Intl call with its own explicit `timeZone` option keeps using that option.

Status uses a private captured native resolver. Page changes to public `Intl`, `Reflect`, or their prototypes cannot replace the status result or run page callbacks during a setter.

A stored setting applies before authored scripts in new retained pages and static render runs. Static `eval_js` / `evaluate` also uses the setting, while keeping scripts found in the HTML inert. Only the script supplied to that evaluation call runs. A timezone option change invalidates its cached static isolate.

The setting remains a session default after closing a retained page. Reset it explicitly when the session should return to the frozen startup/host default. Closing a native `PageSession` makes its setter and status getter return an error.

## Rust APIs

These APIs are exported by `turbo_surf_render`:

| API | Contract |
| --- | --- |
| `PageSessionOptions { timezone: Option<String>, ..Default::default() }` | Set the default before runtime/page initialization. `None` uses the frozen startup/host default. |
| `PageSession::open_with_document_response_and_options(..., activation, options)` | Option-bearing page constructor; applies the setting before hydration. |
| `PageSession::set_timezone(&mut self, Option<&str>) -> Result<TimezoneStatus, String>` | Change/reset the owner isolate default atomically on its owning thread. |
| `PageSession::timezone_status(&mut self) -> Result<TimezoneStatus, String>` | Read the actual native default without guest hooks. |
| `validate_timezone(Option<&str>) -> Result<TimezoneStatus, String>` | Validate and resolve with a native isolate, without a document or page scripts. |
| `run_with_dom_and_options(&str, &str, PageSessionOptions) -> Result<String, String>` | Evaluate the supplied script against HTML with authored HTML scripts inert. |

```rust
use turbo_surf_render::{run_with_dom_and_options, validate_timezone, PageSessionOptions};

let status = validate_timezone(Some("Asia/Kolkata"))?;
let offset = run_with_dom_and_options(
    "<body></body>",
    "new Date('2026-01-01T00:00:00Z').getTimezoneOffset()",
    PageSessionOptions {
        timezone: Some("Asia/Kolkata".into()),
        ..Default::default()
    },
)?;
assert_eq!(offset, "-330");
assert_eq!(status.scope, "isolate");
```

`TimezoneStatus` has Rust fields `timezone`, `configured_timezone`, `source`, and `scope`. JSON uses camelCase. `TimezoneSource` has variants `Host`, `Startup`, and `Explicit`, serialized in lowercase.

## Validation status

Validated with the frame snapshot batch: 130 focused native/Rust tests and 26
real stdio MCP requests passed. Strict touched-crate all-target Clippy, fmt,
complexity, Biome, version and single-V8 checks passed. The N-API constructor
compatibility change passed cargo check. See the [validation receipt](evidence/timezone-frames-0811.json)
for exact coverage scope, source identities and remaining limitations.

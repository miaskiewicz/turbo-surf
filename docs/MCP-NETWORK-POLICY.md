# Session network policy

`network_policy` configures two independent controls. Both are off in a fresh
session. Configure host rules before that session's first network request.

```json
{"name":"network_policy","arguments":{"allowedHosts":["example.com","*.cdn.example.com"],"blockTrackers":true}}
```

The reply reports `domainRestricted`, `blockTrackers`, `blockedTrackers`, and
`trackerListVersion`. Add `session_name` to address a named session. These options
also work on the advertised navigation, fetch, render, evaluation, crawl and
session-creation tools. Busy dialog, event and opening controls reject policy
fields; configure through `network_policy` before starting those operations.

## Host allowlist

Omitting `allowedHosts` leaves host restriction off. An empty list, malformed
entry or invalid type is an error. Entries are hosts, without schemes, paths,
credentials or ports. An exact host allows that host on any supported network
port; `*.example.com` includes both `example.com` and its subdomains. It never
matches `example.com.evil` or `notexample.com`.

Host matching uses URL host parsing, IDNA, canonical IP addresses and a single
terminal root dot. Exact IPv4 and bracketed IPv6 entries are supported. IP
wildcards are rejected. Each list has at most 256 entries and 65,536 raw bytes;
each input has at most 4,096 raw bytes. Canonical DNS names have at most 253 bytes
and labels at most 63 bytes.

A configured allowlist cannot be replaced or removed. Repeating the same list is
allowed. The first attempted network admission also fixes an unrestricted
session's state; adding an allowlist afterward is an error. Start a new named
session to select a new, narrower policy. New named sessions inherit the root's
host floor and may add their own intersection. They cannot widen that floor.
Restoring an existing named session preserves its exact network authority and
tracker counters; a restored new name inherits the root's floor.

Native admission covers initial requests, redirect hops, response-cache access,
streams, CORS preflights, bodyless stale-connection replay, page and worker
resources, navigation, fetch/XHR, beacons, EventSource, WebSocket, WebTransport,
favicons, reports, robots and bulk workers. Independent API connectivity state
retains the same host authority. Local `about:`, `data:` and `blob:` operations
retain their existing capability rules; a later network request still needs
admission.

Opaque browser sidecars, external solvers and browser setup commands are disabled
under domain restriction. Their child-process networking cannot be contained by
the native host checker. The existing process-level exact-origin policy
`TURBO_SURF_ALLOWED_ORIGINS` remains an additional floor.

## Tracker blocking

`blockTrackers` defaults to `false`. Turning it on changes only tracker endpoint
admission. It does not select stealth mode, a proxy, solver, browser fingerprint,
media preferences, consent settings, cookies or JavaScript mode.

| Field | Meaning |
| --- | --- |
| `trackerHosts` | Replace the default list; `[]` removes its defaults. |
| `extraTrackerHosts` | Add host rules to the selected list. |
| `trackerAllowHosts` | Exceptions to tracker rules, never to a host allowlist. |

These lists use the same host grammar. The effective deny list and allow list
each have at most 256 entries. Invalid custom rules reject the whole update,
even while blocking is off. Omitted fields preserve their current values.
Turning blocking off keeps the custom lists and cumulative denied-request count.
Each new named session copies the current tracker settings into its own policy
and starts its own counter. Later tracker changes are independent between names.

The versioned default list is a small curated vendor sample covering Google
Analytics, DoubleClick, Hotjar, FingerprintJS and selected Mixpanel endpoints.
It is not a general ad blocker or a complete tracker taxonomy. Custom replacement,
extension and exceptions let callers maintain their own list. The native policy
does not install a tracker list inside an external browser or solver process.

`blockedTrackers` counts denied native admission attempts. Status reads do not
increment it. New redirect and explicit retry attempts recheck current rules.
Changing a flag does not undo a request already sent or close an established
socket. A tracker exception never bypasses the host floor.

## Errors and limits

MCP failures use the normal `isError` result. Native policy diagnostics carry
stable `DOMAIN_NOT_ALLOWED` or `TRACKER_BLOCKED` codes in JSON error text. Page
JavaScript retains browser-style network errors; WebTransport exposes its normal
handshake error rather than a host-specific code. A denied request is not a
successful empty response.

This is application-level host admission, not an OS firewall. Allowed DNS names,
proxies and ports remain trusted within that contract. Use host or container
network rules when a hard process-wide egress boundary is required. Existing
request/event logs retain their normal contents; policy error text itself does
not repeat the rejected URL, credentials or query.

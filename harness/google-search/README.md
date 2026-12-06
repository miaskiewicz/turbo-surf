# Google search runner repro (#555)

These checks launch the actual `turbo-surf-mcp` process. The live test uses
`goto` followed by the checked-in `google-serp` routine: move, click, focus,
type, wait, Enter. A separate fresh process checks fill and submit. No browser
or solver is started.

Use a binary built once from the revision under test:

```sh
TURBO_SURF_MCP_BIN=/absolute/path/to/turbo-surf-mcp RUN_LIVE_GOOGLE=1 \
  node --test harness/google-search/search.test.mjs
```

To isolate the reported typing flow, add
`--test-name-pattern='Google SERP routine'` before the test filename. The live
checks skip without both the opt-in and an existing binary.

Each RPC has a 30-second limit. A timeout, malformed output, or output exceeding
16 MiB stops the child with SIGKILL, including a child that ignores SIGTERM.
Process death rejects pending calls. Diagnostics include the binary path, last
stage, returned routine result, exit code, signal, and the last 16 KiB of stderr.
A health request after an error distinguishes a tool failure from process death.
The final cleanup stops the child; its cleanup signal is not a reported crash.

The navigation assertion accepts a Google `/search` URL or a Google `/sorry/`
challenge whose `continue` URL proves the same search and query. Neither outcome
establishes organic SERP access. A completed routine without navigation fails.

Keep raw live logs private until reviewed: Google URLs and page stderr can carry
session values. No cookie store or page dump is collected by this harness.

## Native-controls runner (v0.8.9 discrete tools)

`serp-native.mjs` collects a SERP with the v0.8.9 RETAINED-tier perception +
input tools instead of the baked-in `human_interact` `google-serp` routine. It
drives the full discrete flow an agent would:

```
create_page -> goto -> frame_map -> scan_affordances(include_geometry)
  -> set_of_mark_screenshot -> input_profile(set human-v1)
  -> gestures (human motion / consent click, or focus-by-selector fallback)
  -> mouse_actions (focus the search box at its live rect)
  -> keyboard (type the query, then press Enter) -> verify navigation
```

Run it (opt-in, live network; no browser or solver is started):

```sh
TURBO_SURF_MCP_BIN=/absolute/path/to/turbo-surf-mcp RUN_LIVE_GOOGLE=1 \
  node harness/google-search/serp-native.mjs
```

It honors the same navigation rule as `search.test.mjs` (a google.com
`/search` or a `/sorry/` challenge whose `continue` proves the query) and prints
only the host, pathname, and whether the query round-tripped — never the raw,
session-bearing navigation URL or child stderr. Without the opt-in it exits 0
with a skip line. Exit code: 0 SERP/challenge reached, 1 no SERP, 2 tool error.

Google serves a geo-IP consent interstitial (an `aria-modal` dialog) before
search; the runner reports whether it was clickable, detected-but-not-clickable
(no live-layout geometry), or absent, rather than pretending it cleared.

## Offline checks

The deterministic runner check serves authored localhost HTML, then drives the
same saved routine. It proves the exact query reaches one search request, the
result DOM is loaded, and the process still answers MCP calls. It covers native
form submission, a JavaScript Location assignment, and an input handler that
queues a message to an independent popup:

```sh
TURBO_SURF_MCP_BIN=/absolute/path/to/turbo-surf-mcp \
  node --test harness/google-search/offline.test.mjs
```

Transport unit tests use child Node fixtures. Their deliberate exits only test
this harness's diagnostics; they are not reproductions of an engine crash. They
cover deadlines, bounded output, process exit/signals, malformed output, pending
call rejection, and split/reversed replies matched by request ID:

```sh
node --experimental-test-coverage --test \
  --test-coverage-include='harness/google-search/mcp-client.mjs' \
  --test-coverage-lines=100 --test-coverage-branches=100 \
  harness/google-search/mcp-client.test.mjs
```

## Evidence on 2026-12-04

The unchanged `6830d982` release source has a validated optimized MCP artifact
with SHA-256
`e79d3475eea46117d01cf9f51ed7f077ae0d11a6df664f3698cdc7859a78b607`
(see `docs/release/0.8.8-final-chrome112/receipt.json`). Two live typing runs
returned `{"ok":true,"completed":true,"steps":6,"navigated":false}`. Both
failed the navigation assertion; both processes still answered `tools/list`.
Neither run captured a fatal process exit. Google page scripts logged TypeErrors.

Against that same artifact, the offline form and Location cases passed. The
peer-message case returned the real MCP error
`Target expression exceeded session execution budget`. This is a reduced timer
starvation regression. It does not prove that the unconfirmed fatal user report
has the same cause. Full engine branch coverage and live Google behavior must be
assessed separately from the transport coverage command above.

## Real Chrome capture replay

Save Google's homepage from real Chrome using **Save Page As → Webpage, Complete**.
Put the HTML and its matching `_files` folder in `private-capture/`. That folder
is ignored by Git: a signed-in capture may contain account data or session tokens.
Never commit it or share diagnostics containing its contents.

On macOS, replay the capture against the real MCP process:

```sh
GOOGLE_CHROME_CAPTURE="$PWD/harness/google-search/private-capture/surf-google-555-capture.html" \
TURBO_SURF_MCP_BIN=/absolute/path/to/turbo-surf-mcp \
  node --test harness/google-search/chrome-capture.test.mjs
```

The harness serves the captured HTML and assets from localhost. A macOS sandbox
blocks the MCP child from contacting external hosts. It injects an input-event
observer to verify the query typed in the live page. It also disables CSS transforms:
without that change, the current layout engine rejects a fixed descendant of a
transformed ancestor before typing begins. The captured Google scripts remain in
place, but external network responses are unavailable. This is a comparable
search-box replay, not an exact live Google session or proof of the original crash.

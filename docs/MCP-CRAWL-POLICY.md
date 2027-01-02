# Crawl policy

The `crawl` tool exposes the core native fetch scheduler. Use `start` for multiple
seed URLs or `url` for one seed. Records arrive in completion order; duplicate URLs
are deduplicated. With `maxDepth:0`, only seed URLs are scheduled for navigation. This differs
from `batch`, which preserves input order and duplicate inputs.

```json
{
  "start": ["https://example.com/"],
  "maxPages": 50,
  "maxDepth": 3,
  "concurrency": 4,
  "perHostConcurrency": 2,
  "politenessMs": 250,
  "retryBudget": 2,
  "backoffMs": 200,
  "maxRetryDelayMs": 60000,
  "robots": "enforce",
  "userAgent": "turbo-surf"
}
```

Concurrency is 1–256 globally and per host authority. A host authority includes a
nondefault port, following the existing URL helper; the scheme is not part of the
scheduler key. Each claimed frontier item reserves one navigation slot through
its robots lookup and retry waits. `politenessMs` sets the minimum spacing between
navigation-attempt starts and actual robots network fetches. Every page retry
re-enters this admission gate. The larger applicable robots `Crawl-delay` wins.
Cached robots lookups do not count as network fetches.

Admission runs once per navigator invocation. Redirects and other HTTP hops inside
the navigator follow its transport policy; this scheduler does not govern each
hop separately. The caps apply to this crawl's owned work, not all requests made
by the process or by other crawl calls.

Navigation attempts retry transport failures, 429 and 5xx responses. Exponential
backoff and the server's `Retry-After` delta seconds or HTTP date are combined
conservatively. HTTP-date waits round upward. If the required retry delay exceeds
`maxRetryDelayMs`, the final response/error is returned with an explicit delay
error; the crawler does not retry early. Retry budget is 0–16; base backoff is
0–60000ms. Politeness and maximum retry delay are bounded to one day each.

Robots enforcement is opt-in. Omission or `"ignore"` leaves it off and is the
explicit override. `"enforce"` applies the existing robots rules and Crawl-delay;
a robots server's 5xx response or a network failure denies access until the cached
policy is refreshed. A missing/unavailable 4xx policy permits access. Robots
retrieval failures use this cache policy rather than the page retry loop. This
failure handling follows
[RFC9309 §2.3.1.3–4](https://www.rfc-editor.org/rfc/rfc9309.html#section-2.3.1.4).
The older standalone `robots_check` probe retains its existing permissive failure
policy. This feature does not claim a new complete implementation of every REP
matching rule. Pages excluded by robots do not produce fetched-page records.

Crawl policy and page/robots HTTP requests use the same `userAgent`; the default
crawler identity is `turbo-surf`. An override must contain 1–512 printable ASCII
bytes. Bulk crawling uses a fresh native navigator rather than an existing
retained Page's cookies or JavaScript state. `sameHost` defaults to true and
restricts discovered links admitted to the frontier to the seed host authorities.
It does not act as an allowlist for redirect destinations.

Dropping a crawl aborts its owned workers, including pending robots retrieval and
retry waits. Terminal transport failures count toward the page budget. Worker
failure is reported and other owned workers are retired. No distributed queue or
site-wide rate limit shared across separate tool calls is implied.

`batch` still exposes global concurrency. It rejects these crawl-only policy
arguments rather than silently ignoring them; use `crawl` with `start` and
`maxDepth:0` when the policy is needed and URL deduplication is suitable.

See the [release evidence](evidence/media-crawl-0811.json) for the accepted
commands, exact source hashes, coverage scope and remaining limits.

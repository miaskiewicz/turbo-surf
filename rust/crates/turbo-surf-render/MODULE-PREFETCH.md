# Entry-module fetch timing

Parser scripts can wait for preceding CSS while later external module entries
start downloading. Chrome 156.0.8078.80 proves this with the held stylesheet
control in `harness/detection/module-prefetch-chrome.mjs`; its source-hashed
fixture is consumed by the native `module_prefetch` test.

The initial script pass starts speculative entry downloads after admitting its
first script, before waiting for that script to finish. This is a bounded entry
scanner, not an eager module evaluation or a complete dependency-graph preloader.
The existing module loader still owns graph linking, execution and script events.

Each document keeps at most 32 entries, including entries already claimed by the
normal loader. A shared future downloads each matching entry once. Consumption
requires unchanged credentials, nonce, integrity and the same CSP snapshot.
Changed metadata uses the normal fetch/check path. Speculative work uses that
same network implementation, including CORS, redirects, MIME, SRI, cookies,
cache partition and response effects. Redirect credentials enter the module map
only when the actual module load accepts the fetched source.

The cache retains no guest handles. Its unreferenced prefetch operations do not
hold document readiness open. Retirement aborts outstanding speculative reads,
including downloads already claimed by a module loader, and rejects new work.
No speculative fetch prepares the script element or dispatches script events.

Document replacement cancels unused speculative reads, while already-claimed
module graph loads remain owned by their realm. Native root removal handles the
binding's document.open stream; setContent also resets unused cache entries.
Invalid module URLs produce one preparation error before deferred evaluation,
as pinned by the separate source-hashed invalid-module Chrome control.

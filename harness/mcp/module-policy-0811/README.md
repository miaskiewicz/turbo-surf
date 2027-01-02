# Module, base and CSP acceptance

This harness checks the v0.8.11 bounded document diagnostic through real stdio MCP. Its35 owned localhost cases cover original HTML once, module entry/static/dynamic imports, cycles/duplicate imports, document/module redirects, effective bases, CSP nonce/hash/report-only/base-uri, CORS/MIME/SRI/load errors, pending top-level await, quotas, state isolation and explicit cancellation.

The independent Chrome control runs the same owned fixture with ordinary page execution. It installs no product probe. It always launches through the repository oracle wrapper and points TURBO_CHROME_HEADLESS at the supplied existing browser payload. No browser/dependency download or install is performed.

## Run

From the repository root, set SURF_MCP_BINARY to the absolute source-matched MCP binary and choose persistent cache/output paths. Use a new empty output directory. External browser paths must name an already reviewed local payload.

    python3 harness/mcp/module-policy-0811/module-policy-stdio.py \
      --binary "$SURF_MCP_BINARY" \
      --rpc-helper harness/mcp/crawl-sidecar-0811.py \
      --cache "$SURF_BROWSER_CACHE" \
      --output "$SURF_EVIDENCE_OUT"

Add the following arguments for the independent Chrome control:

    --chrome \
    --browser "$TURBO_CHROME_HEADLESS" \
    --oracle scripts/agent/oracle.sh \
    --playwright-module node_modules/playwright/index.mjs

Use --cases followed by exact CASE-MATRIX.json names for a bounded first pass, for example original-once module-graph base-relative csp-nonce. The three runner/fixture/control files must remain adjacent. Browser, oracle and library paths are trusted host arguments. The runner resolves repository paths before launching the Node control.

Chrome output records measured browser.version(), a streamed payload SHA256 and oracle SHA256. These stay separate from the native158 comparison label. A saved Chrome159 control is not a claim that the native engine changed version or has full fingerprint parity. The oracle keeps localhost-only resolution and mock-keychain/basic-store flags; Chromium sandboxing remains enabled.

## Evidence

Each case gets an unpredictable server nonce and distinct owned paths. The fixture retains actual source requests, Host authority, peer port, headers, timestamps, MIME/status/body byte count and source hashes. Executing code must send a nonce-bearing beacon after an actual environment read. This independent wire evidence does not replace the diagnostic's native read inventory.

The MCP runner loads the original document once, calls the selected-session probe, validates the flat native-document report and source/budget tables, and compares actual execution counts with inventory reads. It checks caller HTML/cookies/request history/identity and a separate named observer remain unchanged. A source header and navigator.platform beacon bind actual execution to the selected owner. These controls cover the selected no-js document; they do not claim a retained live Page's storage snapshot was imported.

Blocked policy requests and reads must be absent. Load/CORS/MIME/SRI failures require explicit partial/unavailable outcomes. Original invalid-relative-base input stays a real negative even if Chrome speculatively fetched a source: native must report the malformed relative target explicitly, never empty success. The separate invalid-base absolute-source case remains a positive. The unsupported wasm-unsafe-eval keyword fixture requires its native unsupported report while an ordinary classic reader runs; it does not execute Wasm or claim complete base-uri violation reporting.

Module readiness is not evaluation/TLA completion. completeScriptExecutionVerified stays false, advisory native source names or guest sourceURL hints cannot fabricate trusted compile provenance, and partial/errors/unsupported values remain visible. Distinct32-source,1MiB source/network,4096-read,512 UTF16 property and4MiB report bounds are checked. Chrome has no diagnostic quota; those deliberate differences are labeled in the case matrix.

Cancellation waits for a real held module peer, sends explicit MCP cancellation, and requires the actual cancellation reply and peer read0 before the still-live MCP process exits. It records retirement before the caller's unchanged deadline. The fixture's longer hold cannot supply that result. Native owner join/permit retirement is a separate focused native test; ping is not mislabeled as runtime-join proof. No immediate-stdin-EOF contract is assumed.

The run writes raw RPC/reports, source and execution journals, optional Chrome stdout/stderr, CASE-MATRIX.json and SUMMARY.json. PASS.json exists only after all assertions pass. Prior failed runs are preserved. Failure-only owned-browser process cleanup cannot supply acceptance evidence. There is no performance claim.

## Pure harness checks

These checks do not start a server, browser or MCP:

    python3 -m unittest discover -s harness/mcp/module-policy-0811 -p test_fixture.py -v
    python3 -m py_compile harness/mcp/module-policy-0811/fixture_server.py harness/mcp/module-policy-0811/module-policy-stdio.py harness/mcp/module-policy-0811/test_fixture.py
    node --check harness/mcp/module-policy-0811/chrome-control.mjs

The fixture checks use only pure source generation/validation and Node parser checks. They do not count as actual browser/native acceptance or feature coverage.

## Static noscript boundary

The original-once HTML and Chrome expectation stay unchanged: the ordinary script runs once, while template and parser-created noscript scripts stay inert in ordinary Chrome. Native turbo-dom 0.8.11 cannot enable scripting-aware noscript parsing. ONLY this native case requires the exact capability error `Native scripting-enabled noscript parsing is unavailable in turbo-dom 0.8.11`, before any script executes or source request starts. A successful empty/partial native report, any beacon, unrelated error, or source IO fails the case. Its nativeRun is explicitly empty; Chrome still must run inline once.

This exact producer gap is [turbo-dom #696](https://github.com/miaskiewicz/turbo-dom/issues/696); its later Surf integration is [turbo-surf #655](https://github.com/miaskiewicz/turbo-surf/issues/655). No DOM rewrite or blanket noscript-ancestor script suppression is used. The separate original-template-once positive retains ordinary execution once and inert template content. The noscript-dynamic positive appends a new script into a new live noscript and requires actual execution plus native read/beacon proof. The other 32 prior cases remain strict.

Before observer and case baselines, one isolated setup session probes an explicitly empty owned HTML document with a separate bounded 20-second setup budget. Setup must return a real successful diagnostic with no source ledger or beacons. Its raw RPC and SETUP.json are saved separately; it is not one of the 35 feature cases or performance evidence. This primes cold native/platform/font work before the unchanged case budgets (normally 3 seconds). The harness makes no cold 3-second startup latency guarantee. Prior cold-start failures remain evidence, not waived feature-case results.

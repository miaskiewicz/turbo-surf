# Classic script download and stylesheet execution gates

A parser-inserted external classic script starts downloading while preceding
blocking stylesheets load. Its execution still waits for those stylesheets and
any earlier ordered classic script. Inline scripts retain their stylesheet gate;
async scripts retain their existing independent execution path. Module graph
admission and parser iframe scheduling remain separate work.

The Chrome 156.0.8078.80 loopback control holds a stylesheet response, observes
that the external classic script request arrives, and verifies that the script
has not executed. After releasing CSS, the script reads its applied computed
style and runs before the next inline script. The collector and source-hashed
fixture are `harness/detection/classic-script-fetch-chrome.mjs` and
`fixtures/classic-script-fetch-chrome156.json` in that directory.

The native `classic_script_fetch` regression failed before the change because
the script request waited for stylesheet completion. It passes with separate
download/execution gates, checks the real local request admission, rejects early
execution, and compares applied style and script order with the Chrome control.
The parser, dynamic-script preparation, style admission, classic-error and module
lifecycle regression targets also pass: 17 tests total.

Actual V8 precise coverage from 39 compiled script sources covers all six new
stylesheet-gate branch ranges. The extracted `execScriptEl` fragment SHA-256 is
`74ec75a4a296d7824e9303cbf9d7c21e178fa738bdc6d1ea7d5277809af0e3e2`.
Receipt: `/tmp/turbo-surf-v088-script-fetch-branch-receipt.json`.
The whole existing function is not claimed to have complete branch coverage.
The temporary inspector instrumentation is excluded from the feature commit.

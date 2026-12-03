# Authored request header order

Fetch/XHR headers use Chrome 156's Blink header-map iteration before the network
stack adds its fixed fields. Fetch normalizes and sorts names; XHR preserves the
order of `setRequestHeader`. The transport carries that provenance separately
from its lookup map, hashes case-folded ASCII names as UTF-16 with rapidhash, and
reproduces quadratic probing and table growth. This handles collisions and
reversed insertion, rather than assigning a special slot to one probe header.
The network template retains Accept, Origin, body length, cookies and priority.
HTTP/1.1 Host and Connection precede the Blink block.

The selected profile is the frozen branded Chrome 156 profile. Chrome for Testing
156.0.8078.80 reports the same revision and V8 version but has different field-trial
settings and brands. Its testing configuration enables `ReduceAcceptLanguage`
and `ReduceAcceptLanguageHTTP`; this puts automatic Accept-Language inside the
Blink map. Disabling both features reproduces the frozen profile's placement at
the network tail. These are labeled diagnostic controls, not evidence that the
two browser distributions have identical full identities. An explicitly authored
Accept-Language still participates in Blink map ordering.

The offline fixtures in `turbo-surf-core/tests/fixtures/author_headers_*.json`
cover sixteen cases in each feature configuration, plus four selected-profile
fetch/XHR cases with numeric and prototype-named keys and a no-CORS safelist case: empty and single custom
headers, reversed sets, 24-header collisions/growth, standard-header overrides,
JSON/text POST, and XHR. Tests compare full actual HTTP/1.1 wire header names with
the selected-profile fixture. Render integration tests send the large forward
and reversed cases through real V8 fetch/XHR. The core hash module is also measured
independently with LLVM branch coverage; this does not replace combined native
coverage of the call sites.

Regenerate a raw control with an explicitly chosen Chrome for Testing binary:

```sh
CHROME_ORACLE='/path/to/Google Chrome for Testing' \
ORACLE_HEADED=1 ORACLE_PROFILE_LANGUAGE=1 \
ORACLE_OUTPUT=/tmp/author-header-control.json \
node harness/detection/author-header-control.mjs
```

Unset `ORACLE_PROFILE_LANGUAGE` for the testing build's default feature settings.
The recorder uses a fresh profile, localhost server, and `scripts/agent/oracle.sh`.
The fixtures retain the raw header name order; `blink_insertions` documents the
source-derived insertion phase, and `blink_iteration` excludes the fixed Accept
slot. The selected-profile fixture keeps the complete wire name list. Ephemeral
ports and profile paths do not form part of expected identity.

Primary source: Chromium revision `fb096c0011f9d50f0a264a9376420cdea9c421e3`,
`third_party/blink/renderer/platform/wtf/text/case_folding_hash.h`,
`third_party/rapidhash/rapidhash.h`,
`third_party/blink/renderer/platform/wtf/hash_table.h`,
`third_party/blink/renderer/core/loader/frame_fetch_context.cc`, and
`testing/variations/fieldtrial_testing_config.json`. The BSD rapidhash notice is
included in `THIRD_PARTY_NOTICES.md` and the core package.

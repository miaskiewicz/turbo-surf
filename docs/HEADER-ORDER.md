# Authored request header order

Fetch/XHR headers use Chrome 158's Blink header-map iteration before the network
stack adds its fixed fields. Fetch normalizes and sorts names; XHR preserves the
order of `setRequestHeader`. Re-measured on Chrome 158.0.8127.108 (2026-12-07,
`chrome-identity-battery.mjs` against the frozen oracle): the fetch/XHR request-header
order is `:method, :authority, :scheme, :path, sec-ch-ua-platform, user-agent, sec-ch-ua,
sec-ch-ua-mobile, accept, sec-fetch-site, sec-fetch-mode, sec-fetch-dest, referer,
accept-encoding, accept-language, cookie, priority` — unchanged from the 156 baseline. The transport carries that provenance separately
from its lookup map, hashes case-folded ASCII names as UTF-16 with rapidhash, and
reproduces quadratic probing and table growth. This handles collisions and
reversed insertion, rather than assigning a special slot to one probe header.
Explicit Accept and Priority retain their hash-table positions; their automatic
defaults and the browser-controlled Origin, body length and cookies use the
network template. Even a request without authored headers needs this map when
the negotiated hint subset changes collisions.
HTTP/1.1 Host and Connection precede the Blink block.

The selected profile is the frozen branded Chrome 158 profile (158.0.8127.108). Chrome for Testing
158.0.8127.88 reports the same revision and V8 version but has different field-trial
settings and brands. Its testing configuration enables `ReduceAcceptLanguage`
and `ReduceAcceptLanguageHTTP`; this puts automatic Accept-Language inside the
Blink map. Disabling both features reproduces the frozen profile's placement at
the network tail. These are labeled diagnostic controls, not evidence that the
two browser distributions have identical full identities. An explicitly authored
Accept-Language still participates in Blink map ordering.

The offline fixtures in `turbo-surf-core/tests/fixtures/author_headers_*.json`
cover sixteen cases with the testing build's default language flags and 23 cases
in each selected-profile hint configuration (low-entropy only, and all eight
high-entropy UA hints). They cover empty/custom headers, reversed sets, 24-header
collisions/growth, standard-header overrides, JSON/text POST, XHR, numeric and
prototype-named keys, no-CORS safelisted headers, and authored Accept/Priority.
Tests compare full actual HTTP/1.1 wire header name order with all 46 selected-
profile controls. Render integration tests send forward/reversed, numeric,
no-CORS and authored-priority cases through real V8 fetch/XHR, including sync XHR.
The core hash module is also measured independently with LLVM branch coverage;
this does not replace combined native coverage of the call sites.

Regenerate a raw control with an explicitly chosen Chrome for Testing binary:

```sh
CHROME_ORACLE='/path/to/Google Chrome for Testing' \
ORACLE_HEADED=1 ORACLE_PROFILE_LANGUAGE=1 \
ORACLE_OUTPUT=/tmp/author-header-control.json \
node harness/detection/author-header-control.mjs
```

Unset `ORACLE_PROFILE_LANGUAGE` for the testing build's default feature settings.
Set `ORACLE_ACCEPT_CH` to a comma-separated hint list to negotiate those hints on
the initial document response. The hinted fixture records the exact list.
The recorder uses a fresh profile, localhost server, and `scripts/agent/oracle.sh`.
The fixtures retain the raw header name order; `blink_insertions` documents the
source-derived insertion phase, and `blink_iteration` includes explicitly authored
Accept while automatic Accept remains outside that block. The selected-profile fixture keeps the complete wire name list. Ephemeral
ports and profile paths do not form part of expected identity.

Primary source: Chromium revision `fb096c0011f9d50f0a264a9376420cdea9c421e3`,
`third_party/blink/renderer/platform/wtf/text/case_folding_hash.h`,
`third_party/rapidhash/rapidhash.h`,
`third_party/blink/renderer/platform/wtf/hash_table.h`,
`third_party/blink/renderer/core/loader/frame_fetch_context.cc`, and
`testing/variations/fieldtrial_testing_config.json`. The BSD rapidhash notice is
included in `THIRD_PARTY_NOTICES.md` and the core package.

Viewport hints use the request document's native layout dimensions. Resizing the
host viewport or an HTTP child frame changes the next request's hints; replacing
`innerWidth` does not. A srcdoc document has no HTTP response opt-in and does not
borrow a viewport hint from its parent's base URL. Clients without a layout
viewport omit these hints. The origin trust and same-origin hint policy still
apply before emission.

`harness/detection/viewport-hint-control.mjs` captures Chrome 158.0.8127.108 with
731×419 and 997×601 host viewports, a 321×123 HTTP child, and a srcdoc negative
control. The native localhost test compares the actual wire values with
`rust/crates/turbo-surf-render/tests/fixtures/viewport_hints_chrome156.json` and
checks the recorder source hash. The control uses the same oracle environment
variables as the author-header recorder.

The exact frozen Chrome 158.0.8127.108 CORS control is
`turbo-surf-render/tests/fixtures/author_preflight_chrome156.json`, recorded by
`harness/detection/author-preflight-control.mjs`. It records complete OPTIONS and
PUT requests for the battery header pair, 24 colliding author headers, a
134-character token, and explicit Accept/Accept-Language/Priority. The recorder
uses the selected profile's language feature settings and includes its source
hash. The native V8 test checks the full order and body of both requests, the
preflight header list, content type, priority and every authored value. The
fixed browser order alone cannot pass this test: each arbitrary name must take
its Blink bucket within the generated header block. This closes the stale
`author-header-position` entry; the integrated battery must still have no new
header-order differences.

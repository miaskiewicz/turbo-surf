# Local transport validation — 2026-12-03

These results cover the transport patch and exact candidate archives. They do
not claim that all of issue #113 is complete: authored-header ordering and the
integrated native identity battery are separate release work. Nothing in this
receipt asserts that the candidates have been published or the remote fork synced.

## Exact archive checks

All five candidates passed full `cargo package` verification. The independent
consumer then passed all four tests against an archive-backed directory source:
HTTP decoding, actual TLS, connector metadata and shared native TLS types.
The core suite used the same archive-backed source and lockfile checksums.
No workspace patch or Git override supplies a candidate dependency.

| Package | Archive SHA-256 |
| --- | --- |
| turbo-surf-http2 | `a7b1e7fbfb483d2955f088964ead35e7232931dc20e9551dca2cfd4337616390` |
| turbo-surf-wreq-proto | `f66a79cc35964eea56833e880006943fdf10f4a08278dab3dce568225bf1f8f3` |
| turbo-surf-wreq-rt | `e76e05ec0bbc0e7a8b035b3937f7f1d257376b154fda394dd604b8877117fbe1` |
| turbo-surf-wreq | `fc87d843d4edbcf0ce8f63853345d27c6d98bcc6530f83a74ae5211822636f04` |
| turbo-surf-wreq-util | `cd79b3cbc4bead57f68edd92348350dbbee601fca867a8ed80493d3e4fa678ca` |

The before/after source receipts matched all 105032 files. Their source-map
SHA-256 was `4151688d875a4b05dd6d7226ff3585ec7f191e5675377a727774dfa9d8f52ec5`.
The final archive folder is `/tmp/turbo-surf-v088-transport-final-archives`.
The immutable-consumer stage is `/tmp/turbo-surf-v088-transport-archive-stage`.

## Behavioral checks

| Check | Result |
| --- | --- |
| Core default suite | 368 passed, 1 pre-existing ignored |
| Core no-default suite | 353 passed |
| HTTP/2 offline protocol suite | 203 passed, 12 pre-existing ignored |
| Release preparation/publication Python controls | 51 passed |
| Exact archive external consumer | 4 passed |
| Core clippy, all targets, warnings denied | passed |
| Rust format and changed Rust complexity <= 15 | passed |
| Authored Priority Chrome 156 control | source hash checked; real H1/H2 observations |

Tests use loopback fixtures, including real TLS/ALPN and raw HTTP/2 HEADERS
frames. The new protocol tests cover mixed active priorities, completed streams,
reset streams pending retirement, and requests without the new scheduling option.
The header tests cover absent and selected exclusions, repeated values, retry
restoration and invalid builders. Authored Priority survives both cold and known
HTTP/1 connections, and cannot override the browser's HTTP/2 scheduling weight.

## Measured new branches

Nightly Rust LLVM branch coverage reports 18/18 newly introduced policy branch
outcomes: core 8/8, wreq 6/6 and HTTP/2 4/4. The Python preparation changes report
14/14 added branch arcs. These are measured new-code boundaries, not claims of
100% branch coverage for entire upstream libraries or existing Surf code.

Rust reports: `/tmp/turbo-surf-v088-core-transport-unit-coverage.json`,
`/tmp/turbo-surf-v088-wreq-coverage.json`,
`/tmp/turbo-surf-v088-http2-coverage.json`.
Python report: `/tmp/turbo-surf-v088-transport-python-coverage.json`.
Core logs: `/tmp/turbo-surf-v088-transport-core-shipping.log` and
`/tmp/turbo-surf-v088-transport-no-default-shipping.log`.
Package verification log: `/tmp/turbo-surf-v088-transport-package-final3.log`.
Consumer log: `/tmp/turbo-surf-v088-transport-consumer-final-archives.log`.

Registry readback and a consumer with normal registry resolution remain required
after publication. Never rebuild or substitute archives after approving their
hashes; use the exact-archive publication controls.

## Registry verification completed

All five exact archives above were uploaded after plan review and read back with
identical SHA-256 values. Plan SHA-256:
`2eddf534d6c1efabbaafa8bfb8f4f5a289a06d61a64068da897fe9d93cb58efa`.
The uploader was bound to source commit
`cbfed876576bd70fd7f0e7422e2177a7c67f5b03`; no archive was repacked.

A fresh standalone consumer with no lockfile, workspace patch or replacement
source resolved the five packages through crates.io and passed all four real
HTTP/TLS tests. Its generated lockfile identifies the normal crates.io source
and the exact five archive checksums above. Existing native 0.5.6 packages were
consumed, not republished.

Registry receipts:
`/tmp/turbo-surf-v088-transport-upload-receipt.json` and
`/tmp/turbo-surf-v088-transport-registry-consumer-receipt.json`.
The exact publisher's additional package-group controls passed 31 tests; both
changed/new branch decisions reached all four outcomes. Partial, duplicate and
foreign groups are rejected; input order cannot change dependency upload order.

## Fork synchronization

The maintained upstream source and carried Surf patches were pushed to
`greg-flux/wreq`, branch `codex/v088-transport`, at
`0bbfb3974808b38a981f2658159f40c8a966fa82`. A Git remote readback confirmed the ref.
The fork keeps its original package name and uses the exact published named
transport dependency closure. Its focused real request/header restore test
passed. Both the current remote and pushed workflow definitions were inspected:
this branch push matches neither tag CI nor release branch workflows. No PR or
tag was created.

## Chrome distribution and language-order diagnostic

The canonical battery was rerun on Chrome for Testing 156.0.8078.80 with the
unchanged collector hashes and flags. All 27 requests were captured, with no
missing entries. Its V8 and source revision match the frozen branded Chrome
fixture, but the executable SHA does not: CFT is
`c6279ef2230d17c6007ea1dc5342b67b0e6b0860741392de8eb0306aaeced292`, whereas the frozen
Chrome is `3f0acaf1e585195596d73ffa1824baa72c3c3ac115b5cfc43d789030a3f23d93`.
CFT also omits the Google Chrome UA-CH brand. Equal version strings alone do not
establish equal browser profiles.

CFT's language header appeared inside the Blink hash order. The
[pinned frame fetch source](https://chromium.googlesource.com/chromium/src/+/156.0.8078.80/third_party/blink/renderer/core/loader/frame_fetch_context.cc)
inserts Accept-Language after client hints when either ReduceAcceptLanguage or
ReduceAcceptLanguageHTTP is enabled. Both have disabled source defaults, but the
[pinned testing field trials](https://chromium.googlesource.com/chromium/src/+/156.0.8078.80/testing/variations/fieldtrial_testing_config.json)
enable both on macOS.

A separately labeled diagnostic reran the canonical battery with only those two
features disabled. Fetch GET, XHR GET and the authored x-battery PUT then matched
the frozen header-name order exactly, including Accept-Language at the tail.
Again all 27 requests were captured. This establishes the relevant profile
boundary; it does not replace the frozen fixture or silently change its flags.

Raw control: `/tmp/turbo-surf-v088-canonical-chrome80-transport.json`.
Labeled diagnostic: `/tmp/turbo-surf-v088-canonical-chrome80-no-reduced-language.json`.
The wrapper adding the two disabled features is
`/tmp/turbo-surf-v088-chrome80-no-reduced-language`.
## Priority-band correction (0.5.21 closure)

The follow-up fixes the active-stream parent selection, not stream lifetimes.
Chrome's pinned source and a fresh held-response Chrome 156.0.8078.80 wire control
agree: choose the lowest eligible band and its newest active stream. The ten-stream
protocol regression failed before the change (parent 9 instead of 3), then passed.
The Surf TLS/H2 test now also sends lower-priority requests after newer high-priority
requests and checks their actual HEADERS dependency bytes.

All five following archives passed full Cargo package verification. The exact
archive consumer passed four HTTP/TLS/type-identity tests. Core default passed
368 tests (one pre-existing ignored), and no-default passed 353. Strict Clippy
passed for both feature modes, and workspace formatting is clean. The protocol
suite passed 203 tests
(12 pre-existing ignored). Release preparation/publication controls passed 68.
Nightly LLVM measured both outcomes of each new policy branch, 4/4; mixed-band
ordering and same-band ties are independently asserted on the wire.

| Distribution | Version | Archive SHA-256 |
| --- | --- | --- |
| turbo-surf-http2-0.5.21 | exact archive | `fbfc85b7cefd4c0253cbaee4b5e4eb12ed4230084b96fef7e20bd0dd066ed3ae` |
| turbo-surf-wreq-0.16.6 | exact archive | `2086f2517f885a6799c254dc306706a1373e76dccb4fc29febc5dcce0171fdfa` |
| turbo-surf-wreq-proto-0.2.7 | exact archive | `d7cf29a8081a8dfe0edac8c7e5a62844ddb9930a82b8b17e8718de5174135756` |
| turbo-surf-wreq-rt-0.2.2-rc.6 | exact archive | `1971a4841a2838da772a0900f0ddeb3e136b7c1a53659c283ae562975fd31990` |
| turbo-surf-wreq-util-0.2.2 | exact archive | `8c64c2165980f1aba5e964e46e980d9ac29ef98968161c50dff28f54df0d006c` |

Exact archives: `/tmp/turbo-surf-v088-h2-band-final-archives`.
Archive-backed source: `/tmp/turbo-surf-v088-h2-band-final-stage/config.toml`.
Coverage: `/tmp/turbo-surf-v088-http2-band-coverage.json`.
Protocol red/green logs: `/tmp/turbo-surf-v088-http2-band-{red,green,all}.log`.
Five ownership/version checks confirm owner `miaskiewicz` and unused versions;
this is prepublication evidence, not a claim that the versions are uploaded.

### Priority-band registry proof

All five follow-up archives were uploaded from reviewed plan
`5b3ff1001fefe0bd8a469010aa7b5bc121b69abae9d11b71b7f1d809fd969fd4`
and read back byte-for-byte unchanged. Source commit:
`f92cb5236dbac263f351e624e6d1d71e74b51ecc`.
A fresh external consumer started without a lockfile or source replacement,
resolved all five exact packages through crates.io, and passed all four real
HTTP/TLS/type-identity tests. Its lockfile checksums equal the approved archive
hashes. No native TLS package was republished; no PR, tag or CI was started.
Receipts: `/tmp/turbo-surf-v088-h2-band-upload-receipt.json` and
`/tmp/turbo-surf-v088-h2-band-registry-consumer-receipt.json`.

### Integrated scheduling audit (issue #113)

The preflight-owner native capture
`/tmp/turbo-surf-v088-preflight-owner-native-identity.json` still records root
dependencies for entry-module, fetch POST and the authorized preflight PUT. The
comparison `/tmp/turbo-surf-v088-classic-gate-identity-diff.json` expects parents
5, 1 and 3 respectively. These captures predate the final integrated module and
preflight work; they are evidence of an open gap, not its final measured result.

The connection-level protocol policy already excludes closed streams and chooses
the lowest eligible active band, then its newest stream. Retaining closed streams
to reproduce those three fixture IDs would contradict the held-response controls.
No transport-policy change follows from these snapshots alone. A fresh battery
after the shared final build must establish whether the new resource scheduling
actually creates Chrome's overlap. Favicon requests remain a separate browser-UI
gap and do not justify synthetic stream allocation in the crawler.

### Response-header handoff source validation (0.5.22 closure)

The native receive handoff fixes the remaining preflight scheduling gap. With
response HEADERS and DATA/END_STREAM pre-buffered in one flush, the red protocol
control emitted the actual request at the root; the corrected driver queues it
against the still-open OPTIONS stream before reading that END_STREAM. The policy
still excludes closed/reset streams and uses the existing priority bands.
Unmarked responses, informational/EOS HEADERS and exhausted concurrency bypass
the handoff; body demand, drop and local cancellation release native receive work.

Seven focused protocol cases and the full protocol suite passed (210 tests,
12 upstream ignored). Three real TLS/ALPN tests exercise Surf's native
request path: one coalesces the full preflight reply into one TLS write and
checks the actual PUT's dependency bytes; the other holds both response streams
and requires RST_STREAM on both after cancellation. Core passed 380 tests
(one existing ignored), with 360 tests without default features. Strict Clippy
passed for both modes. The five document-owner cancellation tests passed with
the pinned V8 158 SDK. Rust formatting, changed-source complexity and the
repository Rust complexity gate passed; release-control tests passed 68/68.

The prepared source was byte-compared with every changed fork file. The staged
source check verified all 107876 files. These are source-stage results, not
archive/package, publication or registry-consumer claims. Revised package order:
`turbo-surf-http2 0.5.22`, `turbo-surf-wreq-proto 0.2.8`,
`turbo-surf-wreq-rt 0.2.2-rc.7`, `turbo-surf-wreq 0.16.7`,
`turbo-surf-wreq-util 0.2.3`. The TLS packages remain 0.5.6.

Handoff receipt: `/tmp/turbo-surf-h2-stream-bounded-handoff.json`.
Source identity: `/tmp/turbo-surf-h2-stream-bounded-source-proof.json`.
Prepared packages: `/tmp/turbo-surf-h2-stream-prepared-final`.
The parent release task must verify exact archives and registry consumption.

#### Bounded receive turn review follow-up

Independent review found that the first unbounded handoff could block an
already-issued unrelated stream while its marked body remained held. The v2
prepared source is superseded and must not be published. Wreq now supplies its
existing runtime timer with a 10 ms cap. The HTTP/2 layer starts and polls this
finite deadline at the final response HEADERS, waking its connection driver
without requiring another request, body consumption or cancellation.

New protocol cases retain the marked response while another response plus PING
and GOAWAY progress, and while another stream's reset is received. The actual
Surf two-pool regression starts GET on the manual pool before OPTIONS; its
streaming upload uses the upload pool and awaits that GET before sending bytes.
The v2 source fails with a three-second timeout. The replacement is prepared at
`/tmp/turbo-surf-h2-stream-prepared-final`; updated proof and logs are recorded in
`/tmp/turbo-surf-h2-stream-bounded-handoff.json`. The five prepared archives
were published and read back byte-for-byte; the clean registry consumer passed
four tests. The upload receipt SHA-256 is
`46d347a08cba6b97532a45cba4cf0fd311f54b7cfb06b306785380d5971b651c`;
the registry consumer log SHA-256 is
`27ca8a52955e9b9511c852a1325c4e34e5dc01f0a5a97ab0185511577d459290`.
The final Chrome identity battery matched the preflight dependency and reported
zero unclassified tells, but four other HTTP/2 stream-order differences remain.

## H1 Priority gap retired — 2026-12-03

The `h1-priority-header` gap entry was stale. The existing per-request
`http1_skip_headers` policy in the published wreq 0.16.7 transport already removes
browser-owned Priority after HTTP/1 is selected. Author-supplied Priority remains
on HTTP/1; browser-owned and authored Priority remain on HTTP/2.

Fresh Chrome for Testing 156.0.8078.47 (V8 15.6.75.19, executable SHA-256
`34fbfdb52aacee492bbada9972bf323eba663f8d8a069f86e2652e5158d6c580`) confirms
that protocol policy. The committed `priority_negotiation_chrome156.json` keeps
its raw H1/H2 navigation headers, collector hashes and browser provenance. This
control proves the protocol policy, not Google Chrome brand or header-order
parity. The canonical frozen branded 156 fixture remains unchanged.

The focused offline suite passes ten tests, including real TLS with no ALPN,
explicit `http/1.1` ALPN and `h2` ALPN; cold and pooled H2 requests; and authored
Priority on cold/known H1 and H2. Two mutation controls prove that these assertions
observe real transport behavior: removing the HTTP/1 exclusion makes the cold
H1 test fail with `Priority: u=0, i`; removing Priority before protocol selection
makes the H2 retention test fail. Both mutations were restored. This change adds
no production branches; the existing transport branch proof above still applies.
The rustls feature path passes its five transport tests. The 26 identity and
reversion harness tests, focused clippy with warnings denied, Rust format and
changed JSON format checks also pass.

A fresh integrated native battery used
`/tmp/turbo-surf-h2-body-final-identity-battery`, SHA-256
`caa086c6dfbb604f3b9e20cf54f039343d649deac20b51be56b3f97d7e16ce23`, built from
the H2 handoff integration at `e315c1ee` and its exact transport archives. This is
an integration control, not a final release build. It captured 25 requests with
no missing entries or errors. Its HTTP/1 navigation omits Priority and both H2
navigation tiers send `u=0, i`. Against the canonical branded Chrome156 fixture,
with the H1 Priority gap removed, the full battery has no unexplained tells and
no H1 navigation differences: 15 environment, 10 remaining known-gap and one
collector delta.

Scratch evidence: `/tmp/turbo-surf-h1-113-chrome156-47-battery.json`,
`/tmp/turbo-surf-h1-113-native-battery.json` and
`/tmp/turbo-surf-h1-113-native-diff.json`. The remaining #113 gaps retain their own
acceptance checks.

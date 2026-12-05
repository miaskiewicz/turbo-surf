# Deno V8 158 validation — 2026-12-02

Scope: the seven published Deno distributions on `release/v0.8.8`,
plus Surf's V8 API port. All checks below ran locally on macOS arm64.
No GitHub workflow, product release tag, or Surf package publication was invoked.

## Distribution identity

The exact upstream archives, applied patches, embedded JavaScript and licenses
are verified by `prepare.py --check` and `check_archives.py`. The native prerequisite
is the published `turbo-dom-v8` 158.0.0. Internal Deno edges remain exact versions.

| Package | Version | Cargo archive SHA-256 |
| --- | --- | --- |
| `turbo-surf-deno-v8` | 0.4.2 | `701223b3ba60de81b83980951e4e71ac0ee55637d5a4bddf41fecf62d48b899c` |
| `turbo-surf-serde-v8` | 0.321.2 | `186765f4aacdaf0ce980e7790814126d7e27189342d7a901dccfa59e13baf3a0` |
| `turbo-surf-deno-core` | 0.412.6 | `672558a7249b38c06e4f3f665403f60889f05bf814ab991b5d93c60deed1360f` |
| `turbo-surf-deno-bench-util` | 0.253.6 | `b0b03f758e6151ec4fc08a959576d36a9e46efa1b22c60c0e0f585f1d090080f` |
| `turbo-surf-deno-crypto` | 0.273.6 | `8716461a54f3cdee0f969b5f756e516cfdfa72f8554c9ae065d4fefb66381856` |
| `turbo-surf-deno-web` | 0.290.6 | `c4a730fc52ddca10bee468a3e97fb58a516c638c7d6b588210f9217814189a52` |
| `turbo-surf-deno-webidl` | 0.259.6 | `0ed76447fc5b74adc83fd697c3a9279ab0760f360626e181daf404c26821eb07` |

## Deno tests

- Source candidates: core 490 passed / 2 existing ignored; crypto 7 passed;
  serde 4 passed. The same 501 tests pass from the unpacked actual archives.
- Clean directory-source consumer of the actual archives: 6 tests passed,
  covering runtime/serde type identity, native CryptoKey restore, source tables,
  dynamic imports across GC, and normal/snapshot weak-handle teardown.
- Standalone default-feature facade: 1 runtime test passed with the default SDK.
  The full Deno graph uses the simdutf SDK. Neither consumer uses path patches.
- All 72 preparation/publication unit tests passed (49 general, 23 Deno).
  The actual staged sources retain the same checksum map before and after tests.

The archive consumer resolves exactly one registry-identity `turbo-dom-v8`
158.0.0 and none of the original/retired Deno or V8 packages. Directory-source
results are prepublication evidence, not proof that crates.io serves the files.

The port fixes unsafe global reads using scoped locals and removes retired V8
startup flags. Unknown startup flags now fail explicitly. The facade's dead
QuickJS source branches are removed. Tests keep their assertions while allowing
V8 158 enough startup heap before installing a heap-limit callback, deriving
source locations from the packaged filename, and separating host async bookkeeping
from the test extension's op metrics. The upstream async-stub generator check
ran with Deno 2.9.6 installed in a private temporary directory.

## Surf checks

Full workspace run passed: 2334 tests, 0 failures, 7 ignored,
across 375 unit/integration/doc-test suites. The command was
`cargo test --locked --offline --workspace --no-fail-fast`, using the actual-archive
directory source and the verified simdutf SDK. The seven ignored checks are
one opt-in live TLS test and six generated extension macro doctests; no test
was newly disabled for this port.

The first run exposed an obsolete Surf test that deliberately required
`document.open()` to preserve the old tree. Turbo-dom 0.8.8 implements the
[HTML document-open steps](https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#document-open-steps).
The test now checks tree replacement, stable Document identity, detached old
nodes retaining their owner, successful writes, and loading/complete readiness.
The stronger test exposed a Surf integration bug: its host readyState getter
hid native stream phases. Surf now composes host lifecycle and native stream
readiness through the public `register_document_stream_readiness` hook, then
restores the prototype-only descriptor before guest code runs. The focused
regression passes both alone and in the final full workspace run.

Final packed-dependency checks: strict workspace/all-target Clippy and formatting
passed. All 30 focused CSP, Trusted Types, code-generation lifecycle and peer
isolation tests passed against actual archives after preserving explicit entry
into the callback's compiling context. The lockfile uses actual archive checksums,
with no path sources or unused patches.

## Native SDK provenance

Both local SDK bundles match the GitHub asset digests from the
[published V8 158 release](https://github.com/miaskiewicz/turbo-dom/releases/tag/turbo-dom-v8-158.0.0):

- macOS arm64 default: `70ee7ec4cfdf67e636b74317b9eaf7f4112ae2cc23f797c7f638b455344b5f6f`.
- macOS arm64 simdutf: `1dbcb87ae5ffd8ec3c06846136bd787dc1f23b1e3718a6111f4a1310595db931`.

The archive and source-binding hashes inside each SDK manifest were also checked
before compilation. Source builds require the four `RUSTY_V8_*` SDK variables
listed in [README.md](README.md#v8-158-candidates). Future build jobs need the
matching target SDK; no cross-platform CI result is claimed here.

## Publication

Published all seven versions in the table from source commit
`e43439d71a2cc9890222194e331d9165714fb9bb`. crates.io readback matched every
raw archive SHA-256. Upload plan SHA-256:
`c7b7534342cf9c285ced791febea36de36230a03b4534772f6b4839470e1f5d6`.

A new private Cargo home fetched the seven real registry archives with no path
patches or source replacements. All 6 consumer tests passed. Cargo metadata
confirmed exactly one registry `turbo-dom-v8` 158.0.0 and all seven new versions;
its cached archive bytes equal the prepublication archives. The Surf locked graph
also passes `scripts/check-single-v8.sh` against the live crates.io index.

## Local evidence digests

- `turbo-surf-v088-workspace-final.log`: `37981a7f85f6f0f10b7d2aaf7478a41b2cf6a00a734e12ba77bacfecbe877fda`.
- `turbo-surf-v088-clippy-final.log`: `b823e2e927d370ae9d41d07e20c314a044470ca5cdfab1da2b0a8c02977b708d`.
- `turbo-surf-v088-archive-tests.log`: `6b705e32d50e7e391adfa4dc5de047b86c6a566fd6a132283e3fea4d9154259b`.
- `turbo-surf-v088-archive-consumer.log`: `f595479885d75f55a8b807a4ae9d1bc6149c29533d855d9b39c8ea7a30e4f1ab`.
- `turbo-surf-v088-facade-consumer.log`: `a4e19d292e869b297ab5f971bbd397c0ac4dbf8c3184243246fbea7f778617bb`.
- `turbo-surf-v088-release-tests-final.log`: `b711f48cff334b35039f7cb144963ec4fa3a8d05fdaf905be41b45d88e1e050d`.
- `turbo-surf-v088-registry-consumer.log`: `de264d617575d127d0125e62a604520d726ddbec22ea693cceea43d4d2690f8e`.
- `turbo-surf-v088-single-v8.log`: `88456f7c9b441865646651b60370f0f6df7970671fb3a58d29b8fcb732d98152`.

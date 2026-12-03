# V8 158 module hook candidate

This supplements the published V8 158 baseline in
[V8-158-VALIDATION.md](V8-158-VALIDATION.md). These five patch versions are local
candidates, not a claim of registry publication:

| Package | Version | Archive SHA-256 |
| --- | --- | --- |
| turbo-surf-deno-core | 0.412.7 | `404513c45cc9109d7f0d9488eaa13f3253f910c6bc5a37ace769e5ee4ef80efd` |
| turbo-surf-deno-bench-util | 0.253.7 | `b9d8d5a235cfc64e70f8a00ccf2df61310485a65ff33a37c7270afb476135cd9` |
| turbo-surf-deno-crypto | 0.273.7 | `68f2bb91199cd1bcedea499a19500070258b41fdfbdcd00ee19e51e44b0f3e9b` |
| turbo-surf-deno-web | 0.290.7 | `f1355db62574b3e46ddba093e310e9aaf2515855a2da9c91e7b30c1a176925ad` |
| turbo-surf-deno-webidl | 0.259.7 | `bb5620c015f99c6e71377a3cb00095ea224543c8734bdeb98a6f4fff0d373753` |

The dependent versions keep the reviewed core in their dependency closure.
The published V8 facade 0.4.2 and serde-v8 0.321.2 archives are unchanged.
`check_archives.py` verified all seven actual archives against prepared source,
licenses, and normalized manifests.

## Behavior

The additive loader hooks retain original UTF-16 module source and allow a
displayed source URL distinct from the private resolver/cache identity. Static
imports, `import.meta.resolve`, and dynamic imports retain the private base.
Branded host options preserve existing node:vm dynamic-import policy and callback
keys. Default loader implementations retain their prior behavior.

The graph hook covers regular dynamic evaluation, evaluated cache hits, and
regular graph failures. Its trait documentation defines the excluded internal
lazy/synthetic paths and source/defer phases. A failed link rejects once and
does not enter evaluation; an unrelated module still runs.

## Exact archive checks

The actual core archive passed 493 unit tests; two pre-existing upstream tests
remain ignored. All eleven archive consumer tests passed. Real controls cover
UTF-16 source, displayed URLs, private static/meta/dynamic resolution, VM policy
rejection, callback-key preservation, cache identity, invalid resolution,
load/parse/link/evaluation failures, and unaffected default loaders.

LLVM measured all eight true/false outcomes in changed core conditions. All new
behavior regions, including trait defaults and UTF-16 selection arms, executed.
The measured copy matched all 122 Rust/JS files in the exact core archive. This
is a changed-core proof, not a whole-file or Surf runtime coverage claim.

The complete Surf render gate against these exact archives passed 1,717 tests
across 333 suites, with no failures. Six existing generated extension doctests
remain ignored. This includes the default Chrome engine controls, original
UTF-16 frame source, child module lifecycle, owner-scoped graph staging, retired
frame geometry, initial execution budgets, and direct/eval/Function import realm
authority for both HTTP and data modules.

Strict render Clippy passed for all targets with warnings denied. Workspace
formatting and the changed-code complexity check (maximum 15) also passed.

Evidence digests:

| Local evidence | SHA-256 |
| --- | --- |
| `turbo-surf-v088-engine112-source-identity-core-full.log` | `8b423c288a14a9848b8444374fc768a1fced3a042b745e4eaf43fceb39816f3a` |
| `turbo-surf-v088-engine112-source-identity-consumer-full.log` | `dd8bec0466951c342d167cdb7570006d04228d5a7d56b1860674638e290e1a09` |
| `turbo-surf-v088-core-hooks-final-validation.json` | `d198cb1c283b6d87b4c5a86de9469ddbe0952f1775264114ac25f5d9d3acd3d0` |
| `turbo-surf-v088-engine112-final-render.log` | `11a77413eb4dce000f859547affc9f6ea3f102cb10b0c50e735a5b81fb1683af` |

The five reviewed archives were published to crates.io and read back byte for
byte. A fresh registry consumer passed all 11 tests. The combined Surf workspace
passed 2,767 tests with 7 existing ignored, including worker module and transport
lifecycle tests. The upload receipt SHA-256 is
`c72900a925731d82acb7ef9eb1230d0e031449ddb5e7f6a093afc6fc5ad24100`;
the registry consumer log SHA-256 is
`6d2f4d987feede3619c008c906991077706d5faab81880b28eddd25a0011d341`.

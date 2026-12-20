# Surf handoff — nine completed, 2026-12-20

All nine609/611/613/616/617/618/619/621/624 are validated, merged into the existing release branch, pushed and closed. No Surf PR/tag/publication or explicitly triggered remote CI.

Release `codex/release-turbo-dom-0.8.11`: `5e0c42384ea0e489b59377e4f1636d34b74b1506`.
Batches: original9f038a3; resumed616/617/619 at53ca765; final618/621/624 at5e0c423.
The existing six-WIP branch now joins completed release. All production/test Rust and JS match release. Originalef49fab andb23fc24 drafts remain reachable in Git history. The one historical navigation test and both versions of every conflict were also saved under `.evidence/surf-six-resume-20261220/wip-merge-backup`; old cache-preview JSON is historical, never apply it over the delivered guard.

## Paths and resume

| Path | Role |
|---|---|
| /Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf | Attached completed stacked checkout |
| /Users/grzegorz/.codex/worktrees/rc0811-release/turbo-surf | Release checkout |
| /Users/grzegorz/github-flux/turbo-surf | Main user checkout, unrelated edits untouched |
| Attached checkout/target | One source-owned target, latest library test artifacts |
| /Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811 | Persistent SDK links, Node install, published Cargo home and historical snapshots |
| Same root/completed-nine-20261220 | Latest handoff/evidence/Git bundle/test artifact copies and final-state.json |
| /Users/grzegorz/github-flux/turbo-dom/.evidence/restart-safe-0.8.11-20261218/build-inputs/sdk/env.sh | Persistent strict SDK environment |

Both Surf node_modules links are persistent. Old canvas/touch worktrees were retired only after owner-cleared verified archives under mainDOM `.evidence/consumer-cleanup-20261220`; their historical4ad addon remains saved. Preserve current targets/recovery and the five app worktrees. Never share a populated target across checkouts.

```sh
cd /Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf
source /Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811/resume-env.sh
cargo +1.98.0 test --manifest-path rust/Cargo.toml --locked --offline --jobs 2 \
  -p turbo-surf-mcp --lib <narrow-filter> -- --test-threads=1
```

Coordinate a jobs2 slot for heavy work. Dependencies remain actual published DOM0.8.11/e3b04b9aa37568f809c7b235343d30e0ee8a509c; no producer change, newV8fork, mutation sweep, timeout widening or lowered quality gate.

## Actual validation

| Batch | Rust | Node | Changed production lines | Emitted arms |
|---|---:|---:|---:|---:|
| 616/617/619 | 91/91 in10 cohorts | 12/12 | 1038/1051,98.763% | 167/172,97.093% |
| 618/621/624 | 154/154 in13 cohorts | 12/12 | 1496/1511,99.007% | 329/350,94% |

Both pass touched-crate all-target Clippy with-Dwarnings, Rustfmt, Biome, oxlint, Rust/JS CC<=15, versions and whitespace. Normal hooks ran; tested Rust/JS bytes matched commits afterward. Helper V8 ranges are separate; whole guest-driver coverage is not claimed. No full-suite/workspace/per-crate floor/function/comparative-performance claim. Rust1.98/LLVM22 compiled/merged; explicit LLVM23 read full line/arm maps, with identities recorded.

Raw final runs: attached checkout `.evidence/surf-six-resume-20261220/batch-616-617-619-r4` and `batch-618-621-624-r4`. Failed prior runs stay. Tracked receipts: `docs/evidence/mcp-inspect-locators-hints-0811.json` and `mcp-shaping-annotations-audit-0811.json`.
Original198-test proof remains attributed to4ad in `mcp-first3-0811.json`; the published-pin ordinary CLI build+8-call smoke has its own receipt. Those are not new full reruns. Latest exact test artifact paths/hashes are in final R4 `frozen.json`; durable copies are listed in completed-nine/final-state.json. The old standalone CLI is historical repin proof; these feature runs do not claim a new shipping CLI/addon/wheel.

Native1024/8192 geometry reads proved one capture+N-1hits under original5000ms budgets in a coordinated quiet window. Full-only cache certificates recheck physical owner/realm, native version/checkpoint, style revisions, normalized viewport and resource epochs. Guard exits before guest serialization and restores on error/cancel/unwind. Narrow shaping skips unrelated HTML/canvas export; only typed fixed collectors are cached.

Keep limits honest: synthetic/native exact-canvas support remains bounded; the initial semantic audit does not measure contrast or completeWCAG/axe parity; ordinary window/focus behavior is preserved. The inherited detached-BODY beforeunload content-attribute publication miss remains in the original guide. No unsupported case became fake pixels or success.

## Next task

User requested ranking, not future implementation. Live v0.8.11 has19 open issues. [Full list and next-three source audit](SURF-0.8.11-NEXT.md):590,638,589. 586 overlaps609 and is separate closeout work. No source work on these next issues started. Latest remote heads and bundle hashes live in the durable final-state.json rather than a self-referential handoff commit.

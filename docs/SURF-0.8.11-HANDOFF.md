# Surf 0.8.11 handoff — updated 2026-12-19

Paused by user request. Both branches were pushed. The published Turbo-DOM dependency repin is recorded below. No Surf PR, tag or package publication.

## Branches

| Purpose | Branch / commit | State |
|---|---|---|
| Release | `codex/release-turbo-dom-0.8.11` | Remote verified |
| Release commit | `bbc569c81d5cd3126e83e2eac1bb169714e5e108` | Published DOM repin; first3 source remains at 9f038a3 |
| First3 acceptance | `9f038a3c57896270c6306128f86d769edf6cad9b` | #609, #611, #613 complete and closed |
| Six-feature WIP | `codex/surf-six-wip-0811-20261218` | Pushed; unfinished and unvalidated |
| WIP source merge | `863263a96aa3cad6c9dd03bf759e0f93de924c63` | First parent is release; second parent is original checkpoint |
| Original checkpoint | `ef49fab3981ef66a62c6135106a8feaa514f2576` | All original code retained and reachable from remote WIP |
| Original local branch | `codex/surf-small-features-20261217` | Keep this checkpoint branch |
| Validated local batch | `codex/surf-batch-dialogs-capture-waits-0811` | At release commit |

Only three finished issues entered release. The other six stay open:
#616 inspect, #617 locators, #618 shaping, #619 hints, #621 annotations, #624 audit.
No six-feature acceptance or integrated test pass is claimed.

## Worktrees and build inputs

| Path | Role |
|---|---|
| `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf` | Attached checkout, now on WIP branch |
| `/Users/grzegorz/.codex/worktrees/rc0811-release/turbo-surf` | Release checkout at the release commit above; persistent node_modules link |
| `/Users/grzegorz/github-flux/turbo-surf` | Main user checkout, had unrelated edits; not changed |
| `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target` | Source-owned target for attached checkout; binaries below are release tests, NOT WIP builds |
| `/Users/grzegorz/.codex/worktrees/rc0811-surf-canvas/turbo-surf/target` | Earlier producer-pin build, not a feature build |
| `/Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811/resume-env.sh` | Persistent build environment, stock published registry |
| `/Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811/published-cargo-home` | SHA-verified registry archives and sources |
| `/Users/grzegorz/github-flux/turbo-dom/.evidence/restart-safe-0.8.11-20261218/build-inputs/sdk` | Persistent strict V8 SDK |

Never share a populated target across checkouts. Branch switches in this same
checkout may reuse its target, but Cargo must rebuild changed inputs. Do not
reset the main checkout, delete unrelated targets or alter saved SDK/vendor files.
Keep all five app worktrees under rc0811-apps-20261216.

Rust 1.98.0 / LLVM 22.1.8 compiled the release tests. The original feature dependency receipt is
`docs/evidence/dom-0811-final-pin.json` (verified 4ad DOM 0.8.11 graph).
The current dependency receipt is `docs/evidence/dom-0811-published-pin.json`,
for actual published 0.8.11 archives from e3b04b9aa37568f809c7b235343d30e0ee8a509c.
Only a bounded ordinary MCP build and tiny offline smoke ran for that repin;
198 tests and feature coverage below retain the original 4ad attribution.
SDK archive SHA256: `c0fb08bd40b347ae58583c420193c9a1ef990221c58592d53b796fd2584d1665`.
SDK binding SHA256: `d9bd6f77bfcfc6910c68c13c6894b55c4f11773888a4fd786045a6de1fa055c0`.
No new producer API, mutation sweep or new V8 fork was added.

## Actual artifacts and proof

Final run: `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/.evidence/surf-small-features-20261217/coverage-prep/runs/20261218-first3-609-611-613-r11`.
Read its inventory.json, targeted-first3-frozen.json, targeted-first3-green.json,
targeted-final-all/targeted-tests.json, targeted-first3-authored.json,
targeted-first3-export/, fast-checks.json and clippy.jsonl. Failed prior runs stay.

| Test artifact | Exact file | SHA256 |
|---|---|---|
| `turbo_surf_view` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/turbo_surf_view-71f1dd04b4bab36f` | `6603479e61e34e177f8daed582933385e6b9b9b9b0ecdddeab06b6692f64a4b4` |
| `turbo-surf-mcp` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/turbo_surf_mcp-e365101cf29af5b7` | `23411f9e4d1b1147971a1cbaf95d0806b155a2938a4538d7a40f00062776523d` |
| `turbo_surf_render` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/turbo_surf_render-144c3669460e8296` | `27dbdb35b8d693338769a04487d1e386de08bc0f6aac52e2aa44112acea27000` |
| `turbo_surf_mcp` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/turbo_surf_mcp-98dbeb81d2c8ebe9` | `4702cb5078cec47bca1e4e0bacff364b0ccc8310fe1e1e58c112ba00c61225b3` |
| `set_content_lifecycle` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/set_content_lifecycle-852b2cef6877759b` | `ae08f95ec1a3961ecf6867ccf8f3f901627366be3374132aa6b86fd1347d34f5` |
| `initial_cooperative_execution_budget` | `/Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf/target/debug/deps/initial_cooperative_execution_budget-45cd82b6bad201bf` | `18f92707908b0c547d36202564ce8e13ef4d4ba9e55f9e834127b96fcfbb175d` |

These are test executables. No new shipping CLI/addon/wheel claim is made.
Earlier baseline addon:
`/Users/grzegorz/github-flux/turbo-dom/.evidence/consumer-final-4ad6519a2/surf/turbo-surf-4ad6519a2.node`.

Release passed 198/198 focused tests in 26 cohorts, scoped Clippy with zero warnings,
Biome, JS lint, Rust formatting, Rust/JS complexity <=15, versions and whitespace.
Normal hooks ran; all tested Rust/JS bytes matched the release commit afterward.
Final changed production coverage: 1858/1881 lines (98.77725%) and 353/380 emitted
arms (92.89474%). User accepted prior 98.2%/92.1% and stopped more gap work.
No floors/exclusions changed. This is not a full-suite, workspace/per-crate floor,
function, performance or packaged-consumer claim. Helper units separately cover
307/307 lines and 102/102 Node branches. Whole native-VM JS coverage is incomplete;
owned-source projections remain separate.

LLVM 22 merged raw profiles. Its reader crashed on one MCP object; the installed
LLVM 23.1.1 reader worked on the same six objects/profile. Five readable objects
had identical line/branch maps with both readers. Compiler/dependencies unchanged.
Reader: `/Users/grzegorz/.rustup/toolchains/1.99.1-aarch64-apple-darwin/lib/rustlib/aarch64-apple-darwin/bin/llvm-cov`.
Merger: same path under `1.98.0-aarch64-apple-darwin`, executable llvm-profdata.
Tracked compact proof: `docs/evidence/mcp-first3-0811.json`.

Known limits: detached BODY onbeforeunload content attributes have an inherited
Window-publication miss. Driver child navigation supports HTTP(S) or exact
about:blank; unsupported blob/srcdoc routes reject without replacing the document.

## Resume

Coordinate a bounded jobs2 slot if other workers compile. Do not interrupt them.
Use only verified producer APIs and the checksum-pinned published graph.

```sh
cd /Users/grzegorz/.codex/worktrees/surf-small-features-20261217/turbo-surf
source /Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811/resume-env.sh
cargo +1.98.0 test --manifest-path rust/Cargo.toml --locked --offline --jobs 2 \
  -p turbo-surf-mcp --lib <narrow-feature-filter> -- --test-threads=1
```

Exact local validation tools are under
`.evidence/surf-small-features-20261217/coverage-prep/`:
run-coverage.sh, targeted-coverage.py, targeted-selection.json, authored_coverage.py,
rustc-authored-coverage.sh and FIRST3-R8-GAP-COHORTS.md. Use fresh run paths;
never overwrite old evidence. Current selector covers first three only.

## Six-feature WIP

| Issue | Next work |
|---|---|
| #616 | Validate native inspect receiver, geometry and cleanup |
| #617 | Validate locator refs, delivery leases, cancellation and ownership |
| #618 | Native 1024/8192-node timing remains unproved within original budgets |
| #619 | Validate hints scopes and ref generations |
| #621 | Validate canonical native RGBA pixels and cancellation |
| #624 | Validate full audit acceptance on current branch |

No tests or Cargo builds ran for the preservation merge, as requested. Rust format
check passed. WIP hook had two warnings: snapshot_shape.js control-regex and an
unused plain helper in snapshot-shape-helper.test.mjs; zero hook errors.
Do not count historical partial runs as six completed issues.

Merge choices: docs/evidence/surf-six-wip-merge-resolution.json. Exact release
capture_assets, progress and read_document bodies were retained. First-three-only
conflicting files kept validated versions. Original source remains in checkpoint.

Unapplied cache prototype: docs/evidence/surf-six-collection-cache-preview.json.
Its patchText decodes to the original bytes and SHA256. Review before applying;
it was never claimed implemented or timed.

When resumed, validate #616/#617/#619, then #618/#621/#624 in small batches.
No next work is authorized now: user paused after two pushes and this handoff.
Wider 23-ticket milestone plan is future scope only. Keep #634/#637, #631, #632,
#606, #575, #633 and CC-reduction tickets out of this release plan.

## Restart-safe files

Durable recovery root:
`/Users/grzegorz/.local/share/turbo-surf/recovery/20261218-0811`.
Read its RECOVERY.md. This folder survives a normal restart and is outside temp
and managed worktrees. It is a local backup; remote Git branches preserve source.

The APFS target-snapshot (6,955,648,512 file bytes), evidence (2,180,928,585 bytes)
and node_modules (82,711,226 bytes) were hash-checked against their sources.
Read snapshot-verification.json and the three per-file SHA256 manifests.
The target snapshot is historical R11 first3, not a WIP or published-graph build.
Never use that snapshot as a target shared across checkouts.
Both known Surf node_modules links now point to the durable copy. Old temp
originals were kept. The published-cargo-home has 759 checksum-verified archives.

surf-before-published-repin.bundle is a verified complete-history backup of
release 9f, WIP c7 and checkpoint ef49. surf-final.bundle adds the published repin
and latest WIP handoff. The latest bundle and remote heads are recorded in the
recovery folder's final-state.json; no self-referential handoff commit is needed.
Published build logs and ordinary binary are saved there after the pin build.

Shared SDK/old RC inputs and the Test/HTML handoff are under
`/Users/grzegorz/github-flux/turbo-dom/.evidence/restart-safe-0.8.11-20261218`.
Historical RC vendor is for original proofs only. Resume published builds through
resume-env.sh, not a temporary vendor config. Preserve all existing source-owned
build targets and the five app worktrees. No cleanup was done by this save.

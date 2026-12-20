# Remaining v0.8.11 issues — 2026-12-20

Live milestone13 scan after release5e0c42384ea0e489b59377e4f1636d34b74b1506: **19 open issues**. The nine609/611/613/616/617/618/619/621/624 are merged, pushed and closed. This scan did not implement future tickets or change their milestone/status. Raw bodies: `.evidence/milestone-next-three-20261220/live-issues.json`.

## Fastest next three

| Rank | Issue | Source-based reason | Full closeout still required |
|---|---|---|---|
| 1 | [#590 double-click](https://github.com/miaskiewicz/turbo-surf/issues/590) | Count1..3 already reaches native double-click generation. | Direct MCP count2 event order/detail/isTrusted, failure/lifecycle controls, docs. Proof/exposure closeout; not a new pointer engine. |
| 2 | [#638 footer pixels](https://github.com/miaskiewicz/turbo-surf/issues/638) | Published DOM0.8.11 has the exact400x220 footer raster fix and pixel tests. | Current Surf addon AND shim; bottomred/topwhite, geometry, full-page, overflow, flex growth. Geometry alone is not acceptance. |
| 3 | [#589 timing/cost](https://github.com/miaskiewicz/turbo-surf/issues/589) | Actual navigation phases and resource plumbing already exist. | One bounded trusted MCP projection; document/frame scope; localhost timing/resource tests. Missing phases/sizes/paint vitals stay explicitly unavailable. |

Relative scope ranking, not a calendar promise. No new DOM capability was found necessary for these scoped picks. No current Surf acceptance receipt was found for638; upstream tests alone do not complete it.

## All remaining open issues

| Issue | Scope |
|---|---|
| [#586](https://github.com/miaskiewicz/turbo-surf/issues/586) | Dialogs; overlaps delivered609 |
| [#589](https://github.com/miaskiewicz/turbo-surf/issues/589) | Navigation/resource timing and measured cost |
| [#590](https://github.com/miaskiewicz/turbo-surf/issues/590) | Double-click MCP acceptance/docs |
| [#591](https://github.com/miaskiewicz/turbo-surf/issues/591) | Automatic crawl strategy |
| [#592](https://github.com/miaskiewicz/turbo-surf/issues/592) | Browser-sidecar provisioning |
| [#593](https://github.com/miaskiewicz/turbo-surf/issues/593) | Sidecar session/cookie integration |
| [#594](https://github.com/miaskiewicz/turbo-surf/issues/594) | Session egress/domain allowlist |
| [#596](https://github.com/miaskiewicz/turbo-surf/issues/596) | Content provenance boundaries and global caps |
| [#601](https://github.com/miaskiewicz/turbo-surf/issues/601) | Thresholded visual PNG and URL-pair diff |
| [#604](https://github.com/miaskiewicz/turbo-surf/issues/604) | Optional tracker blocklist |
| [#608](https://github.com/miaskiewicz/turbo-surf/issues/608) | Retained network details/bodies/activity |
| [#610](https://github.com/miaskiewicz/turbo-surf/issues/610) | Retained console/pageerror/dialog/network events |
| [#612](https://github.com/miaskiewicz/turbo-surf/issues/612) | Popup/target lifecycle and history |
| [#615](https://github.com/miaskiewicz/turbo-surf/issues/615) | Configurable Date/Intl timezone |
| [#622](https://github.com/miaskiewicz/turbo-surf/issues/622) | Frame aliases/stateful selection/tab labels |
| [#625](https://github.com/miaskiewicz/turbo-surf/issues/625) | Crawl politeness/retry/robots enforcement |
| [#635](https://github.com/miaskiewicz/turbo-surf/issues/635) | Fixed/transformed containing-block acceptance |
| [#636](https://github.com/miaskiewicz/turbo-surf/issues/636) | Logical size/inset consumer acceptance |
| [#638](https://github.com/miaskiewicz/turbo-surf/issues/638) | Viewport-height footer pixel acceptance |

## Source evidence and other choices

590: MCP `retained_mouse.rs:291` advertises click_count1..3. Render `host_input.js:1099` drives repeated clicks; `:552` emits dblclick. Existing native/shim tests help but do not replace direct MCP closeout.

638: verified published e3 package has raster `tests/prepared_screenshot.rs:263` for footer pixels, full-page and overflow; layout `html_layout.rs:471` supplies viewport-root percentages. DOM664 is closed completed. Actual package identity was checked with `.cargo_vcs_info.json`.

589: render `runtime.rs:12955` records navigation phases, `:15070` marks DCL/load, and `:21343` exposes resources. MCP `network_inventory.rs:239` already projects some timings. Initial zero placeholders for unobserved phases are not measured timings.

586 is covered by609 and needs separate duplicate/acceptance review; do not count it as new implementation. 636 is a useful next integration check, but its whole acceptance also asks for the original Google/same-DOM/theme control. 635 is riskier: published support is bounded to definite2D owners; broader cases remain deferred under DOM674/668. DOM661/662/664 are closed, so old0.8.9 errors are stale evidence, not current blockers. The whole Google harness also includes separately deferred media/theme behavior.

608 is next small-ish host work: body retention, non-destructive shared capture and target activity. 610 is broader than stale wording: retained console args are remote handles, and dialog/network fanout must coexist with downloads. 612/622 touch many lifecycle/address paths. 625 already has core concurrency/politeness/retry/robots, but MCP omits them and the retry path ignores Retry-After. 601 has exact pixel counting; thresholded diff PNG and isolated URL-pair capture remain. 596 touches every page-derived output/error/artifact route. 615 needs process/ICU/session coherence review.

591/592/593 remain in the milestone as requested; they form a larger dependent crawl/sidecar program. Known cuts634/637/631/632/606/575/633 and CC-reduction tickets are absent. No future source edits, Cargo/native probes, benchmarks or extra issue closures were done for this ranking.

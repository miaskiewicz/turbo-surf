# Native input document guard waivers

The two mismatch outcomes in `input_documents::resolve` are defensive checks for
states that the current production lifecycle cannot produce from a host-issued
`DocumentHandle`. Keep both checks. The accompanying
[`input-document-guard-waivers.json`](input-document-guard-waivers.json) records
only the owner comparison's **true** outcome and the generation comparison's
**false** outcome. It does not waive either comparison's covered outcome, any
other branch, a function, or a file.

## Measurement and reporting

The existing source-bound input receipt is **90 covered / 92 raw outcomes**
(97.8260869565%). With these reviewed waivers, report **90 covered + 2 waived**,
with zero additional unwaived gaps in that receipt. The raw counters and raw
denominator stay unchanged. This is not raw 100% branch coverage.

The measurement predates the explanatory comments added here. Its original
source hash and spans remain in the ledger, alongside the commented source hash
and new spans. No new Rust execution or coverage measurement is claimed.
The 90/92 value comes from the unchanged, checked-in
[`retained-523-deferred-retirement-audit.json`](../release/retained-523-deferred-retirement-audit.json),
which joins the original 88/92 receipt with the real deferred-retirement test's
two newly covered input outcomes. Those retired-registry outcomes are reachable
and are not waived.

LLVM's raw JSON exporter does not interpret source comments as exclusions. The
installed cargo-llvm-cov 0.9.2 documents `#[coverage(off)]` for functions or
modules, which is too broad here. The ledger is an explicit audit disposition,
not an active compiler exclusion or a change to the workspace coverage gate.
The original branch audit is a scratch script. The separate
`scripts/apply-branch-waivers.py` consumer reads
`defensive-branch-waivers.json`; this input ledger is not registered there.
No unrelated gate is changed. An input-ledger consumer must validate all source pins,
match the exact comparison span and one outcome, preserve raw totals, and reject
the waiver if that outcome has become covered or any pin has changed.

## Combined candidate review

The working tree based on `eaa8607e`, including the staged input/retained-page
integration, has been re-audited after the worker changes. Its full render source
tree, render manifest, and lockfile hashes replace the prior proof pins; the
ledger retains those prior pins and all original measurement provenance.
All six measured native input modules retain their original executable bytes.
The input guard file still differs only by its six proof comment lines.

The added worker/module/timer paths introduce no input token, frame-parent, or
active-document producer. Worker realms live in their own registry, outside
`FrameContexts` and `Pages.targets`, and do not install `ActiveDocument`.
Their added retirement callback only changes private worker state before the
existing native cleanup continues. The frame parent and document replacement
rules used by the two proofs remain intact.

The Deno packages advance from `.6` to `.7`. The core's `runtime/jsruntime.rs`
is byte-identical; its changed sources concern module callbacks and source
identity. The web, crypto, and webidl packages have identical non-Cargo source
bytes. The binding remains the same pinned `turbo-dom-browser-env` 0.8.8 crate.
These source checks support the proof review, not a coverage transfer across
dependency graphs.

**A fresh final combined coverage measurement is required.** The historical
90/92 raw receipt and its 90 covered + 2 waived disposition remain historical.
They do not establish the final combined tree's raw totals, sibling-outcome
coverage, or absence of other gaps. Do not report the combined tree as raw 100%.

## Owner mismatch cannot follow a matching issued token

`documents(target)` first resolves an owned native Page from `Pages.targets`.
It describes that root using its own Page ID, and describes a child only after
`top_level_identity(child)` equals that Page ID. `DocumentHandle` has private
fields; callers can clone the issued value but cannot replace its owner, token,
or generation. `describe` allocates a process-wide unique token once per V8
context. No production code removes or copies that token to another context.

A matching token therefore identifies the same context that issued the handle.
Its top-level owner cannot change while it remains a resolution candidate:

- `allocate_frame` is the sole `FrameParent` writer. It sets the parent on a new
  context. Moving or adopting an iframe retires the old realm rather than
  reparenting it. Parent contexts are retained by a private V8 edge for the live
  child's lifetime.
- The pinned binding stores a Page ID in the immutable `State.id` field.
  Ordinary navigation shares the same identity record into a **new** context;
  isolated navigation copies the same ID into a **new** record/context. Neither
  changes an existing top-level context's ID to another Page's ID.
- Full retirement marks and removes affected contexts from `FrameContexts` in
  the same synchronous operation. Deferred interruption only marks retirement
  and retains the parent/document edges until that cleanup; it does not reparent
  the context. Top-level replacement updates `Pages.targets` to the new context,
  which has a different token.

Thus a candidate whose token matches an issued handle still has the same owner.
Foreign-session, other-Page, detached, adopted, and replaced-document handles
must fail before the defensive owner-mismatch outcome, by token selection or
Page availability. Deferred retired frames can still reach `describe`, which
rejects their physical-document ownership; that is a separate, reachable guard.

The key code is `input_documents::{describe,resolve,PageSession::documents}`,
`runtime::{allocate_frame,replace_frame_context,retire_frame_tree_impl}`,
`context_ownership::{parent,release_parent}`, `auxiliary_pages::{context,
top_level_identity,committed}`, and the binding's
`auxiliary_contexts::{identity,commit_navigation,commit_isolated_navigation}`.

## Generation mismatch cannot follow a successful description

`native_history_document::identity` first checks the real `ActiveDocument`, its
creation context, and retirement. It returns the existing identity for that
same object. The identity can change only when a different physical Document
becomes active in the context. No production code clears `DocumentIdentity`.

`install_document_facts` is the sole `ActiveDocument` writer. Its production call
sites initialize the root, a new auxiliary Page, a new navigation realm, or a
frame document. Top-level navigation and configured frame replacement allocate
new contexts, which cannot match the old context's input token. `document.open`
rewrites the same physical Document; it does not call `install_document_facts`.

The stock engine's first frame installation deserves a separate check:

1. Stock `op_create_frame` calls `allocate_frame` without
   `initialize_created_frame`. That provisional context has no `ActiveDocument`.
   `describe` requires `ActiveDocument` before allocating or returning a token,
   so no handle can name a pre-install document in that context.
2. The first non-network stock installation may reuse this uninitialized
   context. It sets `FrameConfigured` **before** `finish_frame_document_install`
   installs `ActiveDocument`. No production path removes `FrameConfigured`.
3. Every subsequent installation sees `FrameConfigured` and replaces the realm.
   Native-proxy configurations replace even on the first install. In both
   configurations an already-issued token never survives Document replacement.

Consequently, after the token matches and `describe` succeeds, the physical
Document identity is still the issued generation. Retirement can make
`describe` fail; it cannot turn this equality false.

## Existing real-state checks and scope

The public API suites cover foreign sessions, Page-local frame enumeration,
detachment/reinsertion, navigation, initial-empty to first-srcdoc replacement,
and `document.open` identity preservation. See
`tests/input_document_handles.rs` and `tests/input_reachable_contracts.rs`.
The real deferred-interruption test in `src/navigation_deadline_input_tests.rs`
covers the temporary retired-registry interval. These are supporting lifecycle
checks, not tests claiming to execute either waived outcome. This audit added
comments and evidence only; it did not rerun or expand those tests.

The proof is limited to the source pins, the pinned published binding, and the
current production handle constructors and lifecycle. A new reparenting path,
same-context physical Document replacement, mutable Page ID, copied input token,
new handle constructor, or change in retirement ordering invalidates the proof.
Re-audit then; do not carry the waiver forward by line number alone.

## History reentry fix review

The final combined source review at `403a7a57` includes `4efb97ff`'s local
history destination check. A guest `navigate` listener may replace or truncate
the pending entry. The fix reads the private history array and aborts when the
original entry is no longer present at its selected index, before writing that
index. It adds no native call or Document/handle producer.

No `DocumentHandle` constructor, context token, Page ID, `FrameParent` writer,
`ActiveDocument` writer, physical generation producer, context replacement or
retirement ordering changes. The owner and generation proofs above remain
valid. The active full-render-tree pin is refreshed for this JavaScript-only
source change; the preceding pin and the exact fixed JavaScript hash are saved
in `postMeasurementHistoryReentryReview`.

This refresh leaves the historical 90/92 receipt, raw hashes, measured source
spans and original measured head untouched. It does not transfer that coverage
to the final combined source. A fresh final combined measurement is still
required; covered and waived outcomes remain separate.

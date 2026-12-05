# DN-CONTEXT-NONE: private navigation Document context

Only the `None` outcome of `op_driver_navigation_active`'s initial
`document.get_creation_context(scope)` lookup is waived. The guard and its
`return false` remain. Its successful outcome, physical ownership validation,
retirement validation, cancellation and generation checks remain measurable.
This exception is bound to the attested stock SDK158 archive/configuration.
Unknown SDK or native-proxy configurations require separate proof. It concerns
authenticated runtime calls, not arbitrary malformed
host invocations of the private native op.

## Argument proof

`runtime.rs` captures `const __document = globalThis.document` during environment
bootstrap, before page scripts. The published `turbo-dom-browser-env` 0.8.8
`browser_env.rs::wrap_inner` creates the actual Document through
`ObjectTemplate::new_instance` in its native owning context. It is an ordinary
API object, not a global proxy or a caller-provided Proxy. A wrapper fallback
while terminating cannot install a successful history capability: termination
is rethrown, and the bootstrap's native history document authentication rejects
an invalid physical Document.

`window_location.js::historyTraverseDelta` is the only production caller of
`op_driver_navigation_active`. Its private closure captures that exact immutable
`__document` binding and the native receipt key. Page code cannot replace the
binding by changing global properties or prototypes. While the callback runs,
its realm and captured Document remain strongly reachable. Frame retirement
changes native ownership/liveness, not this object's V8 identity; the subsequent
`physical_document_identity` check rejects retired documents.

## Pinned V8 proof

The SDK uses `turbo-dom-v8` 158.0.0, V8 revision
`b601a2347f005e8bfadd32f285df97ffba5cf1bd`. Exact source was fetched from
[official V8 Gitiles](https://chromium.googlesource.com/v8/v8/+/b601a2347f005e8bfadd32f285df97ffba5cf1bd/)
and matched the official GitHub V8 and Deno mirrors for the lookup header.
The adjacent proof JSON records source hashes and SDK patch hashes.

- `src/api/api.cc` and `src/api/api-natives.cc`: ordinary API-template instance
  creation uses the selected realm's constructor. No remote/contextless-object
  API creates Surf's Document wrapper.
- `src/heap/factory.cc`: contextful maps use the native realm's metamap.
  `src/objects/map.tq` stores its context edge as a strong `Object` field.
  A reachable Document therefore keeps this context metadata reachable through
  GC; prototype/map transitions do not turn it into a remote or global object.
- `src/objects/js-objects-inl.h`: creation-context lookup reads this metadata
  under `DisallowGarbageCollection`. It invokes no guest getter and does not
  treat a pending or materialized termination as a missing context.
- `src/execution/isolate.cc::DetachGlobal`: detachment switches the global
  **proxy's** map to a contextless metamap. It does not rewrite ordinary
  Document maps. Remote API objects and detached global proxies explain why
  the general V8 API is optional; neither can replace this captured Document.

The SDK's reviewed Deno, timezone and CLT patch files were checked against the
SDK manifest hashes. Deno/CLT changes do not touch these paths. Timezone changes
in `api.cc` and `isolate.cc` concern timezone configuration/DateCache setup,
not context lookup, object creation or global detachment.

## Executable corroboration

The existing real interrupted-child lifecycle fixture now retains its genuine
issued Document and checks the same creation context before execution, during a
materialized host V8 termination, after deferred/full native retirement, and
after real V8 global detachment plus GC. The detached global proxy becomes
contextless while the Document retains its original context. The fixture still
checks live-peer receipt resolution, retired-input rejection and trusted live
input. No forged document/handle, replaced native callback, or manually written
retirement slot is used. This corroborates the static proof; a passing fixture
alone is not the reason for the waiver.

## Exact audit support and limits

`defensive-branch-waivers.json` binds one outcome to its exact source SHA-256,
condition span, function, reviewed dependency hashes, and the audit
`measurementConfiguration` (V8 package/revision/archive and stock-mode flag).
Unknown or different configuration fails closed. Record this identity from the
actual measured build; do not infer it from Cargo.lock alone. Run:

```sh
python3 scripts/apply-branch-waivers.py source-bound-audit.json reviewed-audit.json
```

The adapter preserves raw counts, raw gaps and raw denominators. Its added view
reports `covered`, `waived`, `total`, `eligible`, and `uncoveredEligible`
separately. It refuses changed source/dependencies, a different branch/function,
a newly reachable waived outcome, or an unexecuted sibling. Re-review is required
when the SDK, bootstrap, ownership contract or condition changes.

Rust 1.98 rejects `#[coverage(off)]` on the return/let-else expression. Its
supported targets are broader than this single outcome. LLVM coverage has no
native Rust-comment switch for this individual branch side. This ledger is
explicit source-bound **audit support**, not a compiler instrumentation exclusion,
a line-floor change, or a claim that the waived side executed. No CI or release
configuration is changed.

## History reentry fix review

The combined candidate at `403a7a57` includes `4efb97ff`'s destination-identity
check after `navigate` dispatch. A guest listener can remove or replace the
pending history entry; the fix aborts that traversal before writing its index.
The private `entryAvailable` helper reads only closure-owned history metadata.
It neither creates a Document nor changes its wrapper, context or ownership.

`historyTraverseDelta` still captures the original bootstrap `__document` and
native receipt key. Its sole `op_driver_navigation_active` call and both
arguments are unchanged. The ordinary Document creation/context/lifetime proof,
physical-document authentication, retirement guards and exact stock SDK
requirement therefore remain valid. The ledger's `window_location.js` dependency
pin now binds the fixed source, SHA-256
`38e23199859fc29afd8b9d6c4d4475133edf3c9861fb1b75ffd0f6d230241471`.

This is a static pin review. The earlier measured heads, SDK attestations, raw
counts, gaps and denominators retain their original identities. No new Rust or
combined workspace coverage measurement is claimed by this update.

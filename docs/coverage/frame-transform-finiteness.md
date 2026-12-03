# FRAME-WORLD-MATRIX-NONFINITE: validated live frame transforms

Only the true outcome of `matrix.iter().any(|value| !value.is_finite())`
in `frame_viewport_transform` is unreachable on the pinned candidate. The
`determinant == 0.0` outcome is reachable and remains measured. Keep both runtime
checks. This proof does not waive the complete condition, function, or file.

## Every live snapshot producer validates the matrix

`live_layout_backend.rs::rendered_box` calls `rendered_box_with_query`, which
calls `resolve`. Its `LayoutView` has one production constructor: the cache-miss
path in `resolve` moves `resolved.snapshot` into the view. A cache hit clones an
`Rc<LayoutView>` inserted by that same constructor. No other constructor or
assignment replaces its snapshot.

The cache-miss path calls `live_layout::layout_active_rules_attempt`. Every
successful container-query pass gets its snapshot from `snapshot_pass`; no
early or settled-query return constructs a different snapshot. `snapshot_pass`
calls `turbo_dom_layout::live::snapshot` and propagates its failure. Its
post-cascade callback runs before the dependency creates the snapshot.

The pinned published `turbo-dom-layout` 0.8.8 route is:

```text
live::snapshot
  -> live::snapshot_with_stacking_contexts
  -> snapshot_html_styled_tree_with_native_text
  -> capture_styled_with_plan
  -> checked_svg_capture
  -> checked_text_capture
  -> text_finite::valid
```

`text_finite::valid` checks every coefficient of every `native_transforms`
and `native_hit_transforms` matrix with `is_finite`. It also validates the
fragment's f32 matrix and geometry. Failure produces
`TextSnapshotError::NonFiniteGeometry`, displayed as
`native text provenance contains unrepresentable geometry`, and propagates to
Surf before a `LayoutView` or cache entry exists. This validation runs even when
the document has no text. Generic unchecked/box-only snapshot APIs exist in the
dependency, but this Surf live-layout route does not call them.

## No later operation changes this input

The dependency's `native_transforms` vector is private. Its public
`native_world_transform` accessor returns `.get(fragment_index).copied()`.
Geometry collection creates the vector; later users read it. The only
post-validation mutation in `live::snapshot_with_stacking_contexts` is
`certify_svg_without_css_box`, which assigns a separate SVG source set.

Surf moves the validated snapshot through `ResolvedLayout` into the immutable
`Rc<LayoutView>`. No guest callback runs between the accessor and this predicate.
The local determinant computation reads the copied matrix without changing it.
The content-box and scroll translation changes happen after this guard, so they
cannot supply non-finite values to this particular predicate. A DOM mutation can
invalidate the layout cache; its replacement still goes through the same checks.

Overflowing authored transforms therefore either fail an earlier admission or
the dependency's geometry validation. They cannot reach this predicate with a
non-finite coefficient. Passing a fabricated matrix to a helper would bypass the
actual producer and would not establish public behavior.

## Source-bound evidence

`frame-transform-finiteness-waiver.json` pins candidate
`6a1b465c5acd826b5fa7c07ff319fa720627f101`, the exact source SHA-256, function,
predicate span `[2315,30,2315,75]`, true outcome index `0`, live-layout caller,
Cargo.lock, measured configuration, dependency checksum, and four audited
dependency files. The staged dependency used by the measured build matched all
445 hashes in its package checksum manifest. The audited dependency files also
matched the cached registry package byte for byte.

The fresh combined audit against release base `1e6ad7d` records raw counters
`[0,96]`. These counters stay unchanged. The entry is also included in the strict
`defensive-branch-waivers.json` ledger, preserving its existing navigation
outcome. Applying that ledger reports the two waivers separately from covered
outcomes; it does not claim either side ran or that raw coverage is 100 percent.
The focused adapter test checks adding a true predicate outcome alongside an
existing false-outcome waiver without changing raw data or losing either entry.
Re-review on any changed pin or producer/validator contract.

The existing public PageSession test
`native_mouse_coordinates::unsupported_frame_geometry_fails_before_child_dispatch`
was run from the exact cached binary listed in the measured build's
`objects.json`. It passed: `scale(0)`, CSS zoom, and a missing frame box all reject
input before a child click. This confirms the reachable singular path remains
tested. It is corroboration, not the reason for the unreachable-side waiver.
No build, new coverage measurement, runtime change, or gate change was made.

# Initial cursor policy

`PageSessionOptions::initial_cursor` accepts an optional `InitialCursorPolicy`.
`InitialCursorPolicy::fixed([x, y])` keeps exact fractional top-level viewport CSS
coordinates. `InitialCursorPolicy::seeded(seed, min, max)` chooses a reproducible
point in a bounded CSS rectangle using two successive SplitMix64 outputs. The
seed is an explicit `u64`; the policy never reads system entropy. Resolution is
pure, so validation and application select the same point. Device pixel ratio
never scales these coordinates.

Constructors reject non-finite, negative or reversed bounds. Resolution rejects
non-positive/non-finite viewports and any upper bound at or beyond an edge.
A zero-area rectangle is allowed. No coordinate is silently clamped. Floating
point rounding can produce either rectangle endpoint; both are admitted bounds.

The host holds this policy through infrastructure bootstrap, then resolves it
once after the new Page's native owner and trusted viewport exist, before its
init scripts or authored page scripts run. It stores only the Page's retained
cursor position. It does not create hover state, dispatch movement or button
input, focus an element, or grant user activation. Hover reconciles through the
existing pinned Chrome pointer/boundary path on the first real admitted move;
there is no bootstrap movement path or second hover tracker.

Omitting the policy retains the deterministic planning origin `(0, 0)`. With no
previous real pointer event, the existing Chrome control specifies zero movement
on its first event. An explicit fixed/seeded position is a movement baseline:
a zero-distance first move has zero deltas, and later movement uses differences
between floored CSS coordinates while pointer client coordinates retain fractions.

The policy is consumed once. Later reads, tool calls and navigation/reload keep
the actual moved position; they never reseed it. Main-document replacement
retires old hover/capture references. Frames share their owning Page's cursor.
Another Page or popup starts with its own default origin unless explicitly
initialized. Resizing does not move/clamp an existing cursor or fabricate events;
new initialization outside the current viewport is rejected.

This is the bounded initial-position prerequisite for #534. It does not implement
#541's curved paths, velocity, timing or entropy profiles. Human gesture planning
must use the retained starting point and the existing coordinate input primitives.

Tests use real native Pages for silent bootstrap, fractional/default/seeded first
motion, movement deltas, retained navigation and resize rejection. Existing
`host_input` and `pointer_capture` controls stay green. The pure policy's three
unit tests measure all 16 production LLVM branch outcomes; native bootstrap
branches are included in the unified render coverage gate.

# Repeating the predicate machine-edge measurement

The PGO run changes compiler instrumentation, not production Rust source. It
instruments only `turbo_surf_render` and the real ownership test binary. The
separate source-coverage measurement remains in `native-branch-receipt.json`.

The local run used Rust 1.98.0, the reviewed V8 158 simdutf SDK through
`/tmp/turbo-surf-v088-run.py`, and the checksum-pinned dependency config
`/tmp/turbo-surf-h2-bounded-archive-stage/config.toml`. Source and dependency
manifest hashes are in the PGO receipt. Use an isolated target directory and
empty profile directory, never an old proof's output directory.

The exact selective rustc wrapper used by this run was:

```python
#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
crate = args[args.index('--crate-name') + 1] if '--crate-name' in args else ''
if crate in ('turbo_surf_render', 'window_message_timer_ownership'):
    args.extend(['-Cprofile-generate=/private/tmp/serp555-pgo-profiles'])
    if crate == 'turbo_surf_render':
        args.extend(['--emit=link,llvm-ir'])
os.execvp(args[0], args)
```

After copying the existing build cache to the isolated target, only the render
package was cleaned. The instrumented command was:

```sh
CARGO_TARGET_DIR=/private/tmp/serp555-pgo-target \
RUSTC_WRAPPER=/private/tmp/serp555-pgo-wrapper.py \
python3 /tmp/turbo-surf-v088-run.py cargo test \
  -p turbo-surf-render --test window_message_timer_ownership \
  --config /tmp/turbo-surf-h2-bounded-archive-stage/config.toml --locked --offline
```

Merge this run's `.profraw` files with `llvm-profdata merge -sparse`; then use
`llvm-profdata show --all-functions --counts` on the merged profile. The run
used LLVM's Rust 1.98.0 merger and the installed nightly exporter. Extract the
exact `Iterator::any::check` monomorphization whose symbol contains
`op_window_message_pending`, plus the native comparison closure it calls.

The check's IR explicitly consumes the comparison's returned Boolean in
`br i1 %_4, label %bb2, label %bb3`. The counter in `bb3` is index 0 and records
false; the counter in `bb2` is index 1 and records true. The raw PGO function
hash must match the receipt before interpreting those counter indexes. The
receipt retains the exact IR excerpt hash, complete IR hash, original raw
profile hash and all related raw counters. Discard the mapping if source, IR,
function hash, counter count, or branch destinations differ.

This measures both outcomes of the real predicate without rewriting its
source to force coverage counters. It does not redefine LLVM source branch
coverage or claim coverage of generated FFI and exception-handling guards.

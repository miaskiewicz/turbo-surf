# Named sessions and encrypted checkpoints

Use `session_create` with `name` to create an isolated session. Pass `session_name`
on page tools to select it; omitted names use the existing default session.
`session_list` lists names and `session_delete` drops one session.

Persistence is opt-in. The host sets `TURBO_SURF_CHECKPOINT_DIR` and
`TURBO_SURF_CHECKPOINT_KEY` (base64 encoding of a 32-byte random key). Keep the key
outside the checkpoint directory. Restart with the same key to restore saved state.

`session_checkpoint` takes `name` and an explicit `origins` array of canonical
HTTP(S) origins and returns an opaque `reference`. It encrypts host-only cookies
and normal top-level local storage with AES-256-GCM. Domain cookies, partitioned
storage and tab-specific session storage are excluded. Native UTF-16 storage is
preserved, including isolated surrogates. Checkpoints are bounded to 8 MiB.

`session_restore` takes `name`, `reference`, and explicit `origins`. It authenticates
and validates the entire checkpoint, constructs a fresh isolated session, and only
then replaces that name. A failed restore leaves the previous session intact.
It restores state for future navigation, not page scripts or running network jobs.
`checkpoint_delete` takes `reference` and explicitly removes its encrypted file.

Files use opaque random names and owner-only permissions on Unix. Checkpoint keys
are never written by the server. Loss of the key makes checkpoints unrecoverable.

# Oracle recapture workflow

The Chrome-parity oracles under `harness/detection/` are recorded captures of a real
Chrome build that the engine's behaviour is compared against. The engine's Chrome
behaviour target advances when turbo-dom bumps its bundled V8/Chrome (Chrome 158 via
turbo-dom 0.8.9 at the time of writing). An oracle pinned to an older Chrome silently
goes stale and only surfaces as a mystery assertion failure — e.g.
`trusted-types-chrome155.json` needed re-grounding to 158 for
`TrustedTypePolicy.createParserOptions`.

`harness/detection/oracle-scan.mjs` scans for those stale oracles and flags them, so a
Chrome bump produces a clear "re-record these" list instead.

## Run the scan

```sh
node harness/detection/oracle-scan.mjs
```

It prints the engine Chrome target, a per-status summary, and every actionable row.
It exits non-zero when an un-allowlisted oracle is stale. `oracle-scan.test.mjs` runs
the same scan as a gate inside `npm run test:detection` (and so `npm run check`), so a
Chrome bump that leaves oracles behind fails CI instead of passing silently.

## How it decides

- **Engine Chrome target.** Read from the newest branded OS-control capture,
  `harness/detection/fixtures/chrome-identity-<major>-branded-os-control-<date>.capture`
  (`browser.product`). Each capture is the measured ground truth for what a live
  branded Chrome exposes (see `chrome158-inventory.test.mjs`), and a new one lands when
  turbo-dom bumps Chrome, so the max major across them tracks the behaviour target
  without a hardcoded number. This is deliberately *not* the emulated-identity axis in
  `rust/crates/turbo-surf-core/src/browser_releases.json` (`defaultMajor`), which moves
  separately and lags on purpose.
- **Recorded Chrome per oracle.** Pulled from whichever form the oracle uses: a
  top-level `browser` string (`Chrome/155.0.8059.80`, `HeadlessChrome/156.0.8078.47`),
  a `browser.product` object, `browserVersion`, `chromeVersion`, `version.product`, or
  a bare `155.0.8059.40`.
- **Status.** `CURRENT` (major == target), `STALE` (major < target, not allowlisted),
  `INTENTIONALLY-FROZEN` (matches an allowlist glob), `AHEAD` (major > target), or
  `MISSING-VERSION` (identity field present but no parseable version). Only `STALE`
  fails the gate.

## The allowlist

`harness/detection/oracle-scan.allowlist.json`:

- `ignore` — globs for files that are not oracles (e.g. transient `*-LAST-RUN.json`
  dumps, the `engine-154/profiles/**` build profiles). They are skipped entirely.
- `allowlist` — globs for oracles that are intentionally frozen on an older Chrome,
  each with a `reason`. More-specific entries come first so the precise reason wins.

Today the allowlist freezes the Chrome 155 and 156 corpus (the pre-158 baseline) with
per-family reasons — e.g. the trusted-types sinks/code/lifecycle oracles are
intentionally on the frozen Chrome 156 headless shell per #154 (see
`rust/crates/turbo-surf-render/tests/trusted_types.rs`), and Chrome 156 is also
turbo-surf's current emulated-identity stable. The two Chrome 158 captures are
`CURRENT`.

`trusted-types-chrome155.json` has a dedicated entry: it is being re-grounded from the
frozen Chrome 156 headless shell to Chrome 158 in a parallel change, so it is
allowlisted to keep this scan from failing on a file another change is fixing. Remove
that entry once it lands at 158.

## When turbo-dom bumps Chrome

1. Land the new branded OS-control capture
   (`fixtures/chrome-identity-<major>-branded-os-control-<date>.capture`) — see
   [`CHROME-PARITY-RUNBOOK.md`](../harness/detection/CHROME-PARITY-RUNBOOK.md) for how
   captures are produced (SDK, all-feature builds, opt-in flags, controls and
   evidence). The scan picks the new major up automatically.
2. Run `node harness/detection/oracle-scan.mjs`. Every oracle that should track the new
   target now shows as `STALE`.
3. For each flagged oracle, either:
   - **Re-record** it against the new real Chrome (per the runbook), or
   - **Allowlist** it as intentionally frozen, adding an entry to
     `oracle-scan.allowlist.json` with a `reason` (and reference the issue that froze
     it).
4. As a previously-frozen family is re-grounded to the current target, remove its
   allowlist entry so the gate resumes enforcing currency on it.
5. Re-run until the scan is green, then `npm run test:detection`.

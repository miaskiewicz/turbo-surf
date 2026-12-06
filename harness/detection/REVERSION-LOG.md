# Chrome reversion log

Append-only record of every Chrome stable turbo-surf has been re-versioned or
tested against, newest last. One entry per reversion run. The process that
produces these entries is [CHROME-REVERSION.md](./CHROME-REVERSION.md); the
living difference record it refreshes is [PARITY-GAPS.md](./PARITY-GAPS.md).

Each entry records: the date, the branded parity **oracle** (frozen stable) and
the distinct Chrome-for-Testing **producer** used to cross-validate the capture,
the engine V8, and the **outcome** — either "no fixture change needed" or the
list of fixture families that changed.

Do not rewrite past entries. Add a new one at the bottom each reversion.

---

## 2026-12-06 — Chrome 156.0.8078.80 → 158.0.8127.108 (release v0.8.9)

- **Oracle (frozen branded stable):** Google Chrome `158.0.8127.108`, V8 `15.8.62.84`,
  revision `@5ff9b21a…`, executable sha256 `ba5c0957…`, bundle sha256 `c74b4d7…`.
- **Distinct producer (Chrome-for-Testing headless-shell):** `158.0.8127.88`,
  V8 `15.8.62.31`, executable sha256 `61c256bd…`.
- **Engine:** rusty V8 `15.8.62.31-rusty`.
- **Outcome: identity-only drift; H2/network behavior proven identical to 156.**
  - Changed (identity strings only): `browser_releases.json` defaultMajor → 158;
    `chrome-identity-158.json`, `wss-hello-chrome158.json`, `TRANSPORT-158.json`,
    `transport-{chrome,native}158-client-hello.bin`.
  - H2 priority oracle fixtures regenerated for 158 identity
    (`h2-priority-lifetimes-chrome158.json`, `h2-priority-bands-chrome158.json`);
    the H2 behavior gate passes with 0 remaining tells (the script/module/fetch
    stream-priority deltas are dependency-only: native wire == native model,
    weight/exclusive match Chrome 158). Wire behavior is unchanged 156→158.
  - Transport fork published at turbo-surf-http2 `0.5.23` (wreq `0.16.8`,
    wreq-proto `0.2.9`, wreq-rt `0.2.2-rc.8`, wreq-util `0.2.4`); the rust
    `transport_identity` control was re-recorded so its Sec-CH-UA grease brand
    matches Chrome 158 (`Not.A/Brand` v24, reordered).
  - Reversion artifact: `harness/detection/artifacts/reversion-158-20261206T230106Z.json`.
- **Not claimed:** Chrome 159 (released ~2026-12 but too new to claim parity).

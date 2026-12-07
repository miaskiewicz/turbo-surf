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

---

## 2026-12-07 — Chrome-158 measurement-doc re-capture (feat/reversion-playbook)

Real Chrome-158 captures against the frozen oracle `158.0.8127.108` to re-ground
measurement-provenance docs that still cited Chrome 156.

- **H2 priority (`h2-priority-band-control.mjs`):** weights 256/220, `exclusive: true`,
  `PriorityLowerBound` chaining (s5→dep1, s7→dep3, s9→dep5) — identical to the 156
  baseline. Re-grounded: `transport/README.md`, `docs/H2-PRIORITY-LIFECYCLE.md`.
- **Request headers (`chrome-identity-battery.mjs`):** fetch/XHR header order
  `:method,:authority,:scheme,:path, sec-ch-ua-platform, user-agent, sec-ch-ua,
  sec-ch-ua-mobile, accept, sec-fetch-*, referer, accept-encoding, accept-language,
  cookie, priority` — unchanged from 156. Re-grounded: `docs/HEADER-ORDER.md`.
- **Decoders:** AVIF/JXL note re-grounded 156→158 in `AGENTS.md`.
- **Pending real 158 re-capture (flagged in-doc, not relabeled):**
  `docs/MCP-RETAINED-PAGES.md` pushState/replaceState (headless 158 oracle has no
  network → same-origin probe lands on `chrome-error://`); `rust/HEADLESS-HYDRATION.md`
  image-format and `dedicated-worker-chrome156.json` controls (156-named rust fixtures;
  regenerating cascades into rust test inputs). Behavior is version-stable in each case.

---

## 2026-12-07 — Chrome-158 History API control (feat/reversion-playbook)

Closed the pushState/replaceState re-capture gap flagged above with a real
localhost-server capture, not a relabel. New harness
`harness/detection/history-navigation-control.mjs` starts a loopback HTTPS server
(records request methods), drives the frozen oracle `158.0.8127.108` over CDP
through POST → pushState/hash-change → reload, and records what the server
re-issues. Control: `fixtures/history-navigation-chrome158.json`.

- **pushState entry reload = GET** (observed `GET /pushed-after-post` after a POST).
- **hash change preserves the original POST** (observed `POST` re-issued on reload).
- pushState adds a history entry (length 1→2); replaceState replaces in place;
  `popstate` fires on same-document traversal.

Re-grounded `docs/MCP-RETAINED-PAGES.md`. This confirms the behavior is identical
to the prior Chrome-156 measurement.

---

## 2026-12-07 — Chrome-158 rust control fixtures (feat/reversion-playbook)

Regenerated the two rust control fixtures previously flagged, against the frozen
oracle `158.0.8127.108` via their own recorders (`TURBO_SURF_CHROME_PATH` →
oracle). Both behaviors are version-stable (158 data identical to 156), so the
`_chrome156` filenames are kept (mirroring `transport_identity`) pending a repo-wide
fixture rename; only the browser string + assertions move to 158.

- **dedicated-worker** (`dedicated-worker-chrome.mjs`): realm/worker control
  identical to 156; `coverage_dedicated_workers` 25/25 green (browser assertion → 158).
- **image formats** (`screenshot-image-formats-chrome.mjs`, Playwright + frozen
  oracle): sampled pixels identical to 156; `screenshot_image_formats` 2/2 green
  (browser prefix assertion → `Chrome/158.`).

Re-grounded `rust/HEADLESS-HYDRATION.md`. No remaining Chrome-156 measurement gaps
in the files this playbook touched.

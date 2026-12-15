# Phase 0 — Implementation report

**Project:** `tiktok-rs`, a clean-room native Rust client for TikTok Web.
**Phase:** 0 — Foundations and spikes (go/no-go gate G0).
**Workspace:** `D:\tiktok-rs\tlkt\tiktok-rs`
**Date:** 2026-12-14/15
**Authority:** `implementation/PHASE0_ARCHITECTURE_RECONCILIATION.md` (written before code, per the
Phase 0 master prompt).

---

## 1. Executive summary

Phase 0 is delivered as a compiling, tested, formatted and linted workspace of ten packages, with
30 byte-verified fixtures, a capability model, an HTML-first parser, a narrow WAF classifier, a
secret-free SQLite store, a mock-server HTTP path, telemetry redaction, structural boundary guards,
a no-bypass guard, and a CI workflow. Every command in `PHASE0_TEST_RESULTS.md` was run and its exit
code recorded.

The five spikes produced **two honest non-PASS outcomes**:

- **Spike 1 (real GOP decode) is BLOCKED**: the research fixtures contain no recorded H.264 GOP, so
  the media decision (ADR-0013) is *not* confirmed by a real sample. The synthetic decoder
  self-test passes and is labelled synthetic.
- **Spike 3 (pager)** passes mechanically (one notch = one item, bounded, 7 ns/step) but the
  **perceived-latency** half of the roadmap item is not measured and is called out.

Spikes 2, 4 and 5 pass. The remaining go/no-go risk is the unrepresentative Fermi GPU (already
flagged as Q11 in the research) and the missing real GOP.

**Recommendation:** proceed to Phase 1 (shell + design system) with auth/session deferred to Phase 8,
but treat **media as blocked** until one approved GOP validates ADR-0013. Do not claim a validated
decoder in Phase 1.

---

## 2. Deliverable status

| # | Deliverable | Status | Evidence |
|---:|---|---|---|
| 1 | Architecture reconciliation before implementation | **Done** | `implementation/PHASE0_ARCHITECTURE_RECONCILIATION.md`; conflicts C1–C7, authority order, deferred-auth decision |
| 2 | Workspace with reconciled crates | **Done** | `cargo metadata` default members = 10 packages; `cargo build --all-targets` exit 0 |
| 3 | `tiktok-core` capability model (28 rows, closed enum) | **Done** | 7 unit tests; `--caps --json` 28 rows |
| 4 | `tiktok-parser` island/feed/comment parsing | **Done** | 10 tests incl. 4 fixture-integrity tests |
| 5 | `tiktok-web` transport + WAF classifier + allow-list | **Done** | 11 tests; 1,462-byte + `SlardarWAF` rule |
| 6 | `tiktok-app` services + mock-server path | **Done** | 8 tests incl. request validation |
| 7 | `tiktok-store` SQLite, no secrets | **Done** | 5 tests; schema has no credential column |
| 8 | `tiktok-media` variant selection + frame types | **Done** | 6 tests; `best=normal_540_0` on fixture |
| 9 | `tiktok-ui` routes/enablement policy | **Done** | 5 tests |
| 10 | `tiktok-platform` app paths | **Done** | 3 tests |
| 11 | `tiktok-telemetry` subscriber + redaction | **Done** | 6 tests; cookie/query redaction |
| 12 | Binary `crates/tiktok-rs` + CLI tests | **Done** | 7 CLI tests; `--version/--caps/--json/--fixture` |
| 13 | 30 fixtures + `SHA256SUMS` + `MANIFEST.md` | **Done** | independent hash check: 0 mismatches; 4 integrity tests |
| 14 | Boundary assertions | **Done** | `check-boundaries.sh` + `check-deps.sh` (cargo tree) → PASS |
| 15 | No-bypass greps | **Done** | `scripts/check-no-bypass.sh` → PASS |
| 16 | CI workflow | **Authored** | `.github/workflows/ci.yml`; not run on a remote runner here || 17 | `deny.toml` + dependency rules | **Done** | license allow-list, banned automation/wrapper crates |
| 18 | Spike 1 — real GOP decode | **BLOCKED** | `implementation/spikes/spike-1-decode.md`; no recorded GOP |
| 19 | Spike 2 — egui 1080×1920 @60 | **PASS** | `spike-2-egui.md`; window p50 16.68 ms, 56.5 fps |
| 20 | Spike 3 — pager snap | **PASS** (mechanical) | `spike-3-pager.md`; perceived latency not measured |
| 21 | Spike 4 — frost cost | **PASS** | `spike-4-frost.md`; 1080×600 = 8.29 ms |
| 22 | Spike 5 — island parse | **PASS** | `spike-5-island.md`; 2 items, 6.5 ms, typed errors |
| 23 | `fmt` / `build` / `test` / `clippy -D warnings` | **Done** | exits 0/0/0/0; 68 tests pass |
| 24 | `cargo deny` / `cargo audit` | **Done** | `deny` all-ok; `audit` 0 vulns/370 deps (both exit 0, §7) |

---

## 3. Architecture decision (why `auth`/`session`/`auth-webview` are absent)

The V1 prompt proposed `session`, `auth` and `auth-webview` crates. The V2 / V2.1 research and the
ADRs place them after Phase 8:

- `ADR-0015` (auth profiles) and `ADR-0016` (account switching) are **Proposed**, not accepted.
- Phase 8 entry gates require accepted ADRs, legal counsel, authorised test accounts, and the p05/p06
  flows.
- `research/IMPLEMENTATION_ROADMAP.md` §9A defers authentication.
- `RUST_CLIENT_ARCHITECTURE.md` lines 77–80 describe a post-Phase 8 end-state, not Phase 0.

Building them now would force dead code, an `auth-webview` feature that cannot exist, and a
WebView/session surface the boundary guards are meant to prevent. The decision is recorded in the
reconciliation doc §5, with the Phase 8 compatibility constraints (cookie handling stays out of
`tiktok-store`; signed parameters are never generated).

**Final Phase 0 packages:** `tiktok-core`, `tiktok-parser`, `tiktok-web`, `tiktok-app`,
`tiktok-store`, `tiktok-media`, `tiktok-ui`, `tiktok-platform`, `tiktok-telemetry`, and the binary
`crates/tiktok-rs`. No `api`, no `apps/desktop`, no auth/session crates.

---

## 4. What each package does (and does not do)

| Package | Does | Does **not** |
|---|---|---|
| `tiktok-core` | 28-row closed capability enum, barriers, policy errors, auth presentation map | perform I/O, async, or read secrets |
| `tiktok-parser` | extract the hydration island; tolerant feed/comment deserializers; typed errors | fetch, persist, render, or call a clock |
| `tiktok-web` | `Fetch` client, host allow-list, WAF classification | parse content, sign requests, store cookies |
| `tiktok-app` | feed service, fetch→state mapping | own a UI or a database |
| `tiktok-store` | authors/items/meta SQLite schema and repositories | store cookie/token/session/secret; call `SystemTime::now` |
| `tiktok-media` | `Variant`, `Codec`, frame types, `select_variant`, `VideoBackend` trait | fetch media, decode in Phase 0, bypass DRM |
| `tiktok-ui` | routes, `CapabilityState`, enablement policy | depend on web/store/media or perform I/O |
| `tiktok-platform` | `AppPaths`, directory creation | use a keyring (Phase 8) |
| `tiktok-telemetry` | subscriber init, cookie/query redaction | see domain secrets, log values |
| `tiktok-rs` | CLI: version, capability table, fixture demo | perform network I/O |

---

## 5. Security posture

- **No request signing or attestation generation.** ADR-0011 hard stop. The no-bypass guard rejects
  signer functions and signed-parameter construction.
- **No cookie harvesting or storage.** `tiktok-store` has no credential column; telemetry redacts
  cookie headers and unknown query parameters by default.
- **No CAPTCHA/WAF/anti-bot/rate-limit bypass.** The WAF classifier turns a 1,462-byte
  `SlardarWAF` body into `Fetch::Challenge`; it does not try to solve it.
- **No client secret.** Grep-guarded; no OAuth/keyring crate.
- **No WebView wrapper or Creator Companion downgrade.** `wry`/`tauri` are banned by the boundary
  script and `deny.toml`.
- **No unauthorised media caching.** No media is fetched in Phase 0; the decoder spike uses a
  synthetic clip.

---

## 6. Spike summary

| # | Metric | Result |
|---:|---|---|
| 1 | Real GOP first frame | **BLOCKED** — no sample; synthetic 3-frame round trip PASS; warm init ~1–2 ms (cold 41.4 ms) |
| 2 | egui 1080×1920 | PASS — headless p99 7.5–13.6 ms; window p50 16.679 ms, 56.5 fps, RSS 114.6 MB, CPU 2.812 s |
| 3 | Pager | PASS mechanical — 1 notch = 1 item, 0 accepted while loading, 7 ns/step; 775 ms formal settle (tuning needed) |
| 4 | Frost | PASS — 1080×600 panel 8.29 ms mean / 9.04 ms p95; 1/2/4 panels fit, 8 = 16.69 ms; full-res pass 52.67 ms |
| 5 | Island | PASS — 2 items, 5.4 ms best / 6.5 ms mean / 7.8 ms p95; 8/8 malformed inputs typed errors |

Full outputs are in `implementation/spikes/`.

---

## 7. CI and dependency hygiene

`.github/workflows/ci.yml` runs two jobs:

1. **check** — `cargo fmt --check`, `cargo build --all-targets`, `cargo test`,
   `cargo clippy --all-targets -- -D warnings`, spike builds (egui headless via
   `--no-default-features`), `check-boundaries.sh`, `check-deps.sh` (`cargo tree` assertions),
   `check-no-bypass.sh`.
2. **supply-chain** — `cargo install cargo-deny --locked && cargo deny check`, then
   `cargo install cargo-audit --locked && cargo audit`.

Nothing is `continue-on-error`; a failure fails the workflow. `deny.toml` denies unknown
registries/git sources, wildcard dependencies, yanked advisories, and banned automation/wrapper
crates, with an explicit permissive-license allow-list.

**Local supply-chain outcome:** `cargo-deny` and `cargo-audit` were not pre-installed. Both were
installed with `cargo install … --locked` and run against the full workspace (including spikes).

```
cargo-deny 0.22.3   -> advisories ok, bans ok, licenses ok, sources ok   (exit 0)
cargo-audit 0.23.0  -> Loaded 1650 security advisories
                       Scanning Cargo.lock for vulnerabilities (370 crate dependencies)
                       no vulnerabilities                                       (exit 0)
```

Three real findings were raised and fixed rather than ignored:

1. **RUSTSEC-2026-0459** in bundled SQLite (< 3.54.0) via `rusqlite 0.32.1` /
   `libsqlite3-sys 0.30.1` (`advisories FAILED`). Fixed by upgrading to `rusqlite 0.41.1` /
   `libsqlite3-sys 0.39.1` (SQLite 3.54.1). This raised the **MSRV from 1.85 to 1.89**, a deliberate
   deviation from the research's `0.32` / `1.88` (recorded as D6 in the reconciliation doc). The
   store's `FromSql for u64` readers were changed to read `i64` and clamp/cast (SQLite has no
   unsigned type); all 5 store tests still pass.
2. **Wildcard path dependencies** (`bans FAILED`) on the internal crates. Fixed by adding an explicit
   `version = "0.0.0"` alongside each workspace `path`.
3. **Unlicensed/unknown licenses** (`licenses FAILED`): bundled `epaint_default_fonts` (OFL-1.1,
   Ubuntu-font-1.0) and `webpki-roots` (CDLA-Permissive-2.0) were not on the allow-list. Added
   explicitly, with `private = { ignore = true }` for the `UNLICENSED` workspace crates.

Nothing is suppressed via `ignore` for a security advisory: every advisory finding was resolved by
upgrading the dependency. A failure here fails CI; it is never skipped.

---

## 8. Deviations and limitations

1. **Spike 1 BLOCKED** — no recorded GOP. Media decision unconfirmed. Phase 1 must not claim a
   validated decoder.
2. **Perceived latency unmeasured** — Spike 3 is mechanical only; a human + device are required.
3. **GPU not representative** — Fermi GT 420. The egui window numbers are local, not portable.
4. **CI not executed on a clean runner** — the workflow is authored and locally validated; this
   environment has no GitHub runner.
5. **No authorised session** — login/handoff/multi-account are deferred to Phase 8 (ADR-0015/0016).
6. **Frost is CPU-only** — no GPU shader comparison; 8 simultaneous panels exceed budget.
7. **Pager settle is 775 ms** — structurally correct but likely too slow; retune in Phase 1.
8. **`rust-toolchain.toml` removed** — `channel = "stable"` made rustup auto-install MSVC on this
   GNU host. CI pins `stable` explicitly; the MSRV (`1.89`) stays in `Cargo.toml`.
9. **Reconciliation doc corrected** — `tiktok-web` was documented as depending on `core`; the
   implementation removed that unused edge. §6 and §7 now say `none`.
10. **MSRV raised to 1.89** — `rusqlite 0.41` / `libsqlite3-sys 0.39.1` are required to clear
   RUSTSEC-2026-0459; the research targeted 1.85/1.88. Recorded as D6.

---

## 9. Go/no-go recommendation

**Conditional GO for Phase 1 (shell and design system).**

- The workspace, capability model, parser, WAF classifier, store, telemetry, boundary guards and
  fixture suite are solid and locally green.
- The **renderer decision is confirmed** (egui/eframe + glow) with the GPU caveat.
- The **HTML-first data plane is confirmed** (Spike 5).
- The **media decision is NOT confirmed** (Spike 1 BLOCKED). Phase 1 may build the shell and an
  honest "playback unavailable/needs a GOP" state, but must not ship a decoder claim.
- Authentication remains a Phase 8 gate; no Phase 1 work may add signing, cookies, WebView or
  session persistence.

---

## 10. Reproduce

```sh
cargo fmt --all -- --check
cargo build --all-targets
cargo test
cargo clippy --all-targets -- -D warnings
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh

cargo run --release -p spike-island
cargo run --release -p spike-pager
cargo run --release -p spike-frost
cargo run --release -p spike-egui --no-default-features -- --headless
cargo run --release -p spike-egui -- --window      # requires a display
cargo run --release -p spike-decode                # BLOCKED until a GOP is supplied
```

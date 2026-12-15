# Phase 0 — Test and verification results

All results below were produced on the host described, from the workspace in
`D:\tiktok-rs\tlkt\tiktok-rs`. No test contacts TikTok; every network test is a local
`wiremock` server.

## Environment

| Item | Value |
|---|---|
| OS | Windows, `x86_64-pc-windows-gnu` |
| rustc / cargo | 1.100.1 (20ddd0171 2026-11-25) |
| rustfmt | 1.11.0-stable |
| clippy | 0.1.100 |
| CPU | Intel64 Family 6 Model 58 (Ivy Bridge-class) |
| GPU | NVIDIA GeForce GT 420 (Fermi) — not representative |
| openh264 | 0.9.10, `feature=source` (bundled) |
| egui / eframe | 0.38.0 |
| rusqlite / SQLite | 0.41.1 / libsqlite3-sys 0.39.1 (SQLite 3.54.1) |
| MSRV | 1.89 (`rust-version` in `Cargo.toml`) |
| cargo-deny / cargo-audit | 0.22.3 / 0.23.0 |

## Gate commands

Run exactly as CI runs them (default members; spikes excluded from build/test/clippy).

| Command | Exit | Result |
|---|---:|---|
| `cargo fmt --all -- --check` | 0 | clean |
| `cargo build --all-targets` | 0 | built |
| `cargo test` | 0 | 68 passed, 0 failed |
| `cargo clippy --all-targets -- -D warnings` | 0 | clean |
| `sh scripts/check-boundaries.sh` | 0 | `boundaries: PASS` |
| `sh scripts/check-deps.sh` | 0 | `deps: PASS` (cargo tree) |
| `sh scripts/check-no-bypass.sh` | 0 | `no-bypass: PASS` |
| `cargo build -p spike-egui --no-default-features` | 0 | built (no eframe) |
| `cargo build --release -p spike-decode -p spike-egui -p spike-frost -p spike-pager -p spike-island` | 0 | built |
| `cargo deny check` | 0 | `advisories ok, bans ok, licenses ok, sources ok` |
| `cargo audit` | 0 | 370 deps scanned, no vulnerabilities |

## Test breakdown (68 tests, 0 failures)

| Crate | Suite | Tests |
|---|---|---:|
| `tiktok-app` | unit | 6 |
| `tiktok-app` | `tests/mock_server.rs` | 2 |
| `tiktok-core` | unit | 7 |
| `tiktok-media` | unit | 6 |
| `tiktok-parser` | unit | 6 |
| `tiktok-parser` | `tests/fixture_integrity.rs` | 4 |
| `tiktok-platform` | unit | 3 |
| `tiktok-rs` | `tests/cli.rs` | 7 |
| `tiktok-store` | unit | 5 |
| `tiktok-telemetry` | unit | 6 |
| `tiktok-ui` | unit | 5 |
| `tiktok-web` | unit | 11 |

Notable assertions:

- **Capability model**: 28 rows, closed enum, unknown cannot default to available; auth map is
  presentation-only and does not unlock `Like`/`Follow`/`CommentPublish`/`FeedPagination`/`SearchResults`.
- **WAF**: exactly 1,462 bytes **and** contains `SlardarWAF` → `Fetch::Challenge`; the marker at
  another size is a page, not a challenge.
- **Fixtures**: every copy hashes to `tests/fixtures/SHA256SUMS` and, when the research tree is
  present, matches the original byte-for-byte.
- **Store**: schema has no cookie/token/session/keyring column; secrets cannot enter.
- **Mock server**: validates `accept`, `user-agent`, `aweme_id` query on `/aweme/v1/web/comment/list/`.
- **CLI**: `--version`, `--help`, `--caps`, `--auth-map`, `--json`, `--fixture`, unknown arg → exit 2.

## Fixture integrity

```
SHA256SUMS lines: 30
Independent PowerShell verification mismatches: 0
Web fixtures: 24; total fixtures across all subdirectories: 30
```

`cargo test -p tiktok-parser --test fixture_integrity` → **4 passed**. The test compares each copy
to its recorded hash and to `../research/fixtures/` when present. No fixture was edited to pass.

## Boundary assertions

`scripts/check-boundaries.sh` enforces:

- `default-members = ["crates/*"]`, `members = ["crates/*", "spikes/*"]`;- no `tiktok-api`, `tiktok-auth`, `tiktok-session`, `tiktok-auth-webview`, `apps/`;
- the reconciled internal edges (verified against `cargo tree`):

```
tiktok-core: (none)
tiktok-parser: (none)
tiktok-web: (none)
tiktok-app: tiktok-core,tiktok-parser,tiktok-web
tiktok-store: (none)
tiktok-media: (none)
tiktok-ui: tiktok-core
tiktok-platform: (none)
tiktok-telemetry: (none)
tiktok-rs: tiktok-core,tiktok-media,tiktok-parser,tiktok-telemetry,tiktok-ui
```

`scripts/check-deps.sh` asks `cargo tree` for the same normal-dependency graph and asserts the same
edges plus "no spike reachable from default members"; it printed `deps: PASS`.

- no shipping crate depends on a spike or on `wry`/`tauri`/`headless_chrome`/`webdriver`/`keyring`/`oauth2`;
- every shipping crate has `#![forbid(unsafe_code)]`.

## No-bypass greps

`scripts/check-no-bypass.sh` passed with no hits for signing (`byted_acrawler`, `sign_request`,
signer functions), CAPTCHA solving, cookie harvesting (`cookie_store`, `reqwest::cookie`,
`.cookies(`), browser automation (`webdriver`, `selenium`, `playwright`, `puppeteer`,
`chromiumoxide`, `fantoccini`), WebView wrappers (`wry::`, `tauri::`), keyring/OAuth, or
`client_secret`. The signed-parameter names (`X-Bogus`, `msToken`, `ttwid`, …) appear only in the
telemetry redaction list and in documentation comments; the script fails if they appear in query-key
or assignment form in shipping code.

## Spike results

| # | Spike | Verdict | Evidence |
|---:|---|---|---|
| 1 | OpenH264 real GOP | **BLOCKED** | no recorded GOP; synthetic self-test PASS (`implementation/spikes/spike-1-decode.md`) |
| 2 | egui 1080×1920 @60 | **PASS** | headless p99 7.5–13.6 ms; window p50 16.68 ms / 56.5 fps (`spike-2-egui.md`) |
| 3 | Pager snap | **PASS** (mechanical) | one notch = one item; 7 ns/step; 775 ms formal settle (`spike-3-pager.md`) |
| 4 | Frost cost | **PASS** | 1080×600 panel 8.29 ms; 1/2/4 panels fit, 8 = 16.69 ms (`spike-4-frost.md`) |
| 5 | Island parse | **PASS** | 2 items, 6.5 ms mean, 8/8 malformed typed errors (`spike-5-island.md`) |

## Failures found and fixed during Phase 0

These were real failures, recorded rather than hidden:

1. `Capability::Drm` resolved to the wrong `Drm` in a wildcard import → qualified.
2. `reqwest::Url` was not re-exported for the CLI/tests → re-exported from `tiktok-web`.
3. Island-size assertion used `> 300_000`; the real extracted island is 318,965 chars → corrected.
4. CLI table printed only the enum name, so the "For You (anonymous sample)" label test failed →
   added a `label` column (kept the enum name for the JSON contract).
5. Clippy `print_literal` on the table header → folded `detail` into the literal.
6. Pager microbenchmark was optimized away in release (`per_step_us=0.0000`) → added
   `std::hint::black_box`, real result 0.0070 µs/step.
7. `spike-egui` originally required eframe unconditionally → `window` feature (default on),
   `--no-default-features` builds and runs headless; `--window` without the feature returns
   `BLOCKED` exit 2.
8. `rust-toolchain.toml` with `channel = "stable"` made rustup auto-install the MSVC toolchain on
   this GNU host → file removed; CI pins `stable` explicitly via `dtolnay/rust-toolchain@stable`.
9. `cargo deny` failed all three of advisories (RUSTSEC-2026-0459), bans (wildcard path deps) and
   licenses (unlisted font/CDLA licenses) → fixed by upgrading `rusqlite` (MSRV 1.89), pinning
   internal dep versions, and extending the allow-list. Details in the supply-chain section below.

## Supply chain (`cargo deny` / `cargo audit`)

| Command | Exit | Result |
|---|---:|---|
| `cargo deny check` (0.22.3) | 0 | `advisories ok, bans ok, licenses ok, sources ok` |
| `cargo audit` (0.23.0) | 0 | 1650 advisories loaded, 370 dependencies scanned, no vulnerabilities |

Three real findings were fixed, not suppressed:

1. **RUSTSEC-2026-0459** (bundled SQLite < 3.54.0) via `rusqlite 0.32.1` → upgraded to
   `rusqlite 0.41.1` / `libsqlite3-sys 0.39.1` (SQLite 3.54.1). This **raises the MSRV to 1.89**
   (from the research's 1.85/1.88) — recorded as deviation D6. `tiktok-store`'s `u64` columns now
   read through `i64` + clamp/cast; its 5 tests still pass.
2. Wildcard path deps on internal crates → added explicit `version = "0.0.0"` next to each `path`.
3. Unlisted licenses (OFL-1.1, Ubuntu-font-1.0 for bundled fonts; CDLA-Permissive-2.0 for
   `webpki-roots`) → added to `deny.toml`, with `private = { ignore = true }` for the `UNLICENSED`
   workspace crates.

CI runs both and fails on any finding; neither is `continue-on-error` or skipped.

## Not run (honest gaps)

- End-to-end authenticated login/handoff/multi-account: no authorised account or session; the
  crates are deferred to Phase 8.
- Real-GOP decode: no recorded sample (Spike 1 BLOCKED).
- Perceived pager latency: needs a human and a real input device.
- CI on a clean remote runner: the workflow is authored and locally validated, but this environment
  has no GitHub runner. The local commands are recorded above.

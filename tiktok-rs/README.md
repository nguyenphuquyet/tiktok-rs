# TikTok-RS workspace

A native Rust client for TikTok Web, built from the V2 research package in
`../research/`. Phases 0–4 are implemented: foundations and fixtures (Phase 0),
the native egui shell and theater stage (Phase 1), the anonymous public read
data plane with fixture fallback (Phase 2), native MP4/H.264 playback with
real transport controls (Phase 3), and native AAC-LC audio output with an
audio-master clock plus bounded-feed memory verification (Phase 4). Later
roadmap phases are not implemented.

## Layout

| Path | Purpose |
|---|---|
| `crates/tiktok-core` | Capability model, barriers, policy errors. No I/O. |
| `crates/tiktok-parser` | Pure HTML/island parsing. No network, no clock. |
| `crates/tiktok-web` | Transport, WAF classification, host allow-list. |
| `crates/tiktok-app` | Services (skeleton). |
| `crates/tiktok-store` | SQLite persistence (skeleton). |
| `crates/tiktok-media` | ISO-BMFF demux, OpenH264 decode, VUI colour conversion, playback engine. |
| `crates/tiktok-ui` | Native egui shell: theater stage, feed, drawers, controls. |
| `crates/tiktok-platform` | OS glue (skeleton). |
| `crates/tiktok-telemetry` | Tracing/redaction (skeleton). |
| `crates/tiktok-rs` | Binary: desktop shell, CLI, headless benches. |
| `spikes/` | Throwaway Phase 0 measurements. Never shipped. |
| `tests/fixtures/` | Read-only copies of research fixtures. |

## Commands

Phase 0 crates are the workspace default members; the throwaway spikes are
excluded from `default-members`, so plain `cargo test` never builds them.

```sh
cargo fmt --all -- --check
cargo build --all-targets
cargo test
cargo clippy --all-targets -- -D warnings
cargo run -p tiktok-rs -- --caps
cargo run -p tiktok-rs -- --fixture tests/fixtures/web/foryou.body.txt

# Playback (window feature; --offline keeps the run socket-free).
cargo run -p tiktok-rs --features window -- --offline --media tests/fixtures/media/testh264_3s.mp4
cargo run -p tiktok-rs --features window -- --offline --media tests/fixtures/media/testh264_3s.mp4 --paused --seek 1.5
# Audio routes to the default output device; `--audio silent` uses a real-time
# null sink (headless) and `--audio off` keeps the wall clock.

# Headless media bench: open/decode/playback/seek/switch + A/V drift (PASS/FAIL).
cargo run -p tiktok-rs --no-default-features -- --media-bench
cargo build --release -p tiktok-rs --no-default-features && target/release/tiktok-rs --media-bench

# 20-item feed memory bench: opens/closes a real engine per item and reports RSS.
cargo run -p tiktok-rs --no-default-features -- --memory-bench --items 20 \
  --media tests/fixtures/media/testh264_3s.mp4 --audio silent

# Spikes (built explicitly; they are not part of the default members).
# Reports cite release numbers, so run them with --release.
cargo run --release -p spike-island
cargo run --release -p spike-pager
cargo run --release -p spike-frost
cargo run --release -p spike-egui --no-default-features -- --headless
cargo run --release -p spike-egui -- --window          # needs a display
cargo run --release -p spike-decode                       # synthetic self-test -> BLOCKED
cargo run --release -p spike-decode -- --probe <gop.annexb>  # real sample -> PASS/FAIL

# Headless CI never needs a display: build the egui spike without eframe.
cargo build -p spike-egui --no-default-features

# Structural guards
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh
```

## Phase reports

- `../implementation/PHASE0_ARCHITECTURE_RECONCILIATION.md` — authoritative crate/auth decision.
- `../implementation/PHASE0_IMPLEMENTATION_REPORT.md` — status table and go/no-go.
- `../implementation/PHASE0_TEST_RESULTS.md` — commands, exit codes, counts.
- `../implementation/PHASE2_REPORT.md` — anonymous public read data plane.
- `../implementation/PHASE3_REPORT.md` — native playback, benchmarks and screenshots.
- `../implementation/PHASE4_REPORT.md` — native AAC audio, A/V drift and feed memory evidence.
- `../implementation/spikes/` — spike reports with measurements.

## Non-negotiable rules

1. No request signing, WAF solving, CAPTCHA interaction, credential collection, or
   cookie capture. See `../research/decisions/ADR-0011-attestation-boundary.md`.
2. The capability map is compiled in; gated capabilities are values, not retries.
3. `tiktok-core` has no I/O and no async. `tiktok-ui` never depends on
   `tiktok-web`, `tiktok-store` or `tiktok-media`.
4. No code from ytm-rs (GPL-3.0-only). Design patterns only.

## Licensing

Undecided. `license = "UNLICENSED"`, `publish = false` until the legal review in
`../research/LEGAL_AND_COMPLIANCE.md` concludes.

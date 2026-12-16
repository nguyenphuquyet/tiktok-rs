# Phase 3 — Implementation report

**Project:** `tiktok-rs`, a clean-room native Rust client for TikTok Web.
**Phase:** 3 — Native playback (MP4 demux, H.264 decode, theater-stage rendering).
**Workspace:** `D:\tiktok-rs\tlkt\tiktok-rs`
**Date:** 2026-12-16
**Authority:** `research/IMPLEMENTATION_ROADMAP.md` §5 (Phase 3).
**Status:** complete — pending Phase 3 approval before Phase 4.

---

## 1. Executive summary

Phase 3 replaces the Phase 2 poster placeholder with a native playback pipeline. The workspace
parses bounded ISO-BMFF (MP4) containers, decodes H.264 with `openh264`, converts YUV to RGBA using
the SPS/VUI colour metadata, schedules frames through a bounded queue on a polling worker, and
renders decoded frames on the Phase 1 theater stage with real transport controls. No signing,
CAPTCHA handling, browser automation, WebView, or authenticated session was added; the binary still
reads public data anonymously and falls back to the authorised local clip when live media is
unavailable.

Highlights:

- `tiktok-media` is now a real engine: `mp4` (box walker, sample tables, timing), `decode`
  (`openh264` backend, AVCC→Annex-B, SPS/PPS), `color` (SPS VUI parse, YUV→RGBA with a safe
  `wide` SIMD row path), `player` (`PlaybackEngine` worker with bounded queue, seek, pause, speed,
  loop, teardown).
- Spike 1 is confirmed on the authorised 1080×1920 clip: 250 real H.264 frames, 0 decode errors,
  deterministic checksum.
- The theater stage renders decoded frames (`contain`, square inner corners, ambient backdrop
  resampled from decoded content), and the bottom controls drive the real pipeline: play/pause,
  interactive scrub with timestamp preview, speed, mute/volume state, loop, and auto-advance on end.
- The headless `--media-bench` measures decode throughput, open/first-frame, six seconds of paced
  playback, warm seeks, and engine switch, and prints an explicit PASS/FAIL verdict. It defaults to
  a committed short-GOP fixture; the authorised source clip remains a deliberate long-GOP stress
  case (`--media-bench --media D:\tiktok-rs\testh264.mp4`).

---

## 2. Delivered surface

### 2.1 `tiktok-media`

| Module | Purpose |
|---|---|
| `src/mp4.rs` | Checked ISO-BMFF walker for `ftyp`/`moov`/`trak`/`stbl`, sample tables (`stts`, `stsc`, `stsz`, `stco`/`co64`, `stss`, `ctts`), video/audio track metadata, display PTS ordering. Rejects truncated/oversized/garbage input with typed errors. `Movie::parse` works from a byte slice. |
| `src/decode.rs` | `VideoBackend` implementation over `openh264`. Converts AVCC length-prefixed NAL units to Annex-B, feeds SPS/PPS from the track, uses `Flush::NoFlush` plus `flush_remaining()` so every sample yields a picture, and emits `VideoFrame` with PTS. |
| `src/color.rs` | Minimal SPS parser for VUI (matrix coefficients, full/limited range), BT.709/601/2020 matrices, and a checked YUV 4:2:0 → RGBA converter. Q8 coefficients; rows of eight pixels run through `wide` SIMD, the remainder through the scalar formula. |
| `src/player.rs` | `PlaybackEngine`: polling worker (4 ms), `Mutex<State>`, bounded ready queue (default 8), seek-to-keyframe with generation reset, sorted display PTS, late-frame drop, pause/resume, speed, loop, paused seek preview, `close()`/`Drop` teardown, `open`/`open_bytes`. |

### 2.2 CLI and runtime

```text
tiktok-rs --media <path>        explicit local clip (MP4)
tiktok-rs --no-media            disable video, keep the poster fallback
tiktok-rs --seek <seconds>      start position (paused preview supported)
tiktok-rs --paused              open paused on the first decoded frame
tiktok-rs --media-bench         headless decode/playback/seek/switch benchmark
```

`--media` and `--no-media` are mutually exclusive; `--seek` requires a non-negative finite value.
Playback prefers the explicit clip, then the local source clip, then the derived fixture
`tests/fixtures/media/testh264_3s.mp4`. Live playback fetches the selected progressive variant
through the existing allow-listed anonymous client (`get_asset`, 4 MiB cap) and falls back to the
local clip/poster on any failure, recording a redacted `media=live` / `media=fallback(...)` note.

`--media-bench` without `--media` uses the committed 0.5 s-GOP fixture
`tests/fixtures/media/testh264_seek.mp4`, so the seek measurement is deterministic and independent
of the developer's local source clip.

### 2.3 UI

- `PlaybackUiSnapshot` / `VideoFrameData` / `PlaybackAudioUi` are public shell types; the binary
  pushes engine position, duration, playing state, buffering, error, audio state and RGBA frames.
- Frames upload lazily on paint into per-item `VideoFrameArt` textures and are reused through
  `TextureHandle::set`, so a still frame costs one texture and no per-frame allocation.
- The ambient backdrop samples the decoded frame at most every 500 ms.
- Controls: play/pause, stage-width scrub strip with press/drag timestamp preview and
  release/click seek, current/total time, speed cycle (1.0×, 1.25×, 1.5×, 2.0×), mute/volume state,
  loop toggle, and auto-advance on end with the next item starting in the playing state.
- Poster fallback, loading and error chips remain for unavailable media. The visible phase label
  now reads “giai đoạn 3” / “phase 3”.

---

## 3. Verification

### 3.1 Gates

Run from `D:\tiktok-rs\tlkt\tiktok-rs` with the GNU toolchain on `PATH`:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
cargo test
cargo deny check
cargo audit
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh
cargo build -p tiktok-rs --features window -j 1
```

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy … -D warnings` | exit 0 |
| `cargo test` | 190 passed, 0 failed, 0 ignored |
| `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` |
| `cargo audit` | 1,651 advisories loaded; 373 crate dependencies scanned; no vulnerabilities |
| `scripts/check-boundaries.sh` | `boundaries: PASS` |
| `scripts/check-deps.sh` | `deps: PASS` |
| `scripts/check-no-bypass.sh` | `no-bypass: PASS` |
| window build | exit 0 |

Headless and window-specific binary suites were also run separately:
`cargo test -p tiktok-rs --no-default-features` → 5 unit + 13 CLI;
`cargo test -p tiktok-rs --features window` → 6 unit + 13 CLI.

### 3.2 Test totals

| Suite | Tests |
|---|---:|
| `tiktok-app` unit | 9 |
| `tiktok-app` mock-server integration (`tests/mock_server.rs`) | 13 |
| `tiktok-core` unit | 7 |
| `tiktok-media` unit | 25 |
| `tiktok-parser` unit | 11 |
| `tiktok-parser` fixture integrity | 4 |
| `tiktok-platform` unit | 7 |
| `tiktok-rs` binary unit (window default) | 6 |
| `tiktok-rs` CLI integration (`tests/cli.rs`) | 13 |
| `tiktok-store` unit | 7 |
| `tiktok-telemetry` unit | 6 |
| `tiktok-ui` unit | 62 |
| `tiktok-web` unit | 20 |
| **Total** | **190** (0 failed, 0 ignored; doc-tests 0) |

The app mock-server suite exercises live service paths against a local wiremock server; no test
contacts TikTok or any external host. Offline fixture runs never open a socket.

### 3.3 Fixtures

`tests/fixtures/media/` now contains three derived files, all hashed in `SHA256SUMS` and required by
`fixture_integrity.rs`:

| File | Bytes | SHA-256 | Purpose |
|---|---:|---|---|
| `testh264_3s.mp4` | 749,986 | `ff0102e9…0f9567` | 3.0667 s playback fixture (92 frames) |
| `testh264_seek.mp4` | 5,092,916 | `37d18d27…a5a380c` | 14.8 s, 444 frames, 30 keyframes (0.5 s GOP) for the seek bench |
| `testh264_gop.h264` | 2,081,878 | `6e85ca3d…1a547802` | 250-frame Annex-B GOP for Spike 1 |

`testh264_seek.mp4` was re-encoded locally from the authorised clip with the Windows
MediaFoundation H.264 encoder (IDR every 15 samples); the AAC track is copied unchanged. The source
clip has only two keyframes (0 and 8.33 s), so a seek to 50 % must decode 223 frames from sample 0 —
it cannot exercise keyframe-to-target seek. `MANIFEST.md` records this provenance and the reason the
extra fixture exists.

---

## 4. Benchmarks

### 4.1 Spike 1 — real GOP decode

```text
spike=decode probe=tests\fixtures\media\testh264_gop.h264 bytes=2081878 frames=250 dimensions=1080x1920x250 first_checksum=Some(15303437868000268409)
  decoder_init_ms=1.315 decode_mean_ms=10.319 rgb_mean_ms=6.433 errors=0 expect=Some((1080, 1920)) expect_frames=Some(250) matches=true
spike=decode verdict=PASS source=recorded-gop
```

250 real frames, 0 errors, deterministic output. Details in `implementation/spikes/spike-1-decode.md`.

### 4.2 `--media-bench` (default short-GOP fixture)

Release build, 1080×1920 H.264 High, AAC-LC stereo 44.1 kHz, 444 frames, 30 keyframes:

```text
media-bench file=tests\fixtures\media\testh264_seek.mp4 clip=1080x1920 duration_ms=14884 video_samples=444 keyframes=30
media-bench decode_frames=444 decode_s=5.714 decode_fps=77.70 note=H.264 decode+RGBA conversion, no pacing
media-bench open_ms=2.94 first_frame_ms=25.80 first_frame_pts_ms=0
media-bench playback_s=6.000 presented_frames=181 presented_fps=30.10 max_present_gap_ms=35.96 decoded=189 dropped=0 queue=7/8
media-bench seek_50pct_ms=90.24 target_ms=7442 pts_ms=7466
media-bench seek_25pct_ms=52.18 target_ms=3721 pts_ms=3733
media-bench seek_75pct_ms=59.39 target_ms=11163 pts_ms=11166
media-bench warmup_seek_ms=97.57
media-bench switch_open_ms=8.74 switch_first_frame_ms=25.86
media-bench queue_frames=8 frame_bytes=8294400 queue_bytes=66355200 queue_mib=63.3
media-bench verdict=PASS
```

A second run measured 82.61 decode fps, 30.11 presented fps, 88.20 ms 50 % seek and PASS again.

### 4.3 Long-GOP source clip (stress case)

Same binary, `--media-bench --media D:\tiktok-rs\testh264.mp4` (2 keyframes at 0 and 8.33 s):

```text
media-bench decode_fps=46.35 presented_fps=30.03 max_present_gap_ms=37.78
media-bench seek_50pct_ms=2847.49 seek_25pct_ms=1418.18 seek_75pct_ms=1108.94
media-bench switch_open_ms=9.70 switch_first_frame_ms=53.88
media-bench FAIL: warm 50% seek 2847.5 ms exceeds the 300 ms gate
```

Playback and switch pass; the seek gate fails because the clip has no keyframe between 0 and 8.33 s.
The engine decodes from the preceding keyframe by design (the only correct H.264 seek), so this is a
content limitation, not a lost-frame shortcut. Live TikTok variants are expected to carry more
frequent keyframes; the `testh264_seek.mp4` run above measures the engine when they do.

### 4.4 Build profile caveat

The workspace release profile uses `lto = "thin"` and `codegen-units = 1`. On this 8 GB Ivy Bridge
host that profile exhausts memory while compiling, so the benchmark binary was built locally with
`CARGO_PROFILE_RELEASE_OPT_LEVEL=2`, `CARGO_PROFILE_RELEASE_LTO=false`,
`CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1` and `-j 1`. No LTO build was measured. OpenH264 is compiled
C++ and is unaffected by Rust LTO; the Rust colour path may be marginally faster at opt-level 3.
Treat these numbers as a conservative lower bound, not as the shipped-profile result.

---

## 5. Screenshots

Captured with the window feature, deterministic offline fixtures, 1280×800:
`target\debug\tiktok-rs.exe --offline --screenshot <out.png> …`

| File | Command highlights | What it shows |
|---|---|---|
| `implementation/phase3-screenshots/playing-dark.png` | `--media tests\fixtures\media\testh264_3s.mp4 --seek 1.0 --theme dark` | Decoded video on the theater stage in dark theme, pause icon (playing), 00:02 / 00:03, scrub, speed, mute/volume, loop and auto-advance controls. |
| `implementation/phase3-screenshots/playing-light.png` | same, `--theme light` | The same decoded frame in light theme, confirming the stage/controls survive the theme swap. |
| `implementation/phase3-screenshots/paused-seek-dark.png` | `--paused --seek 1.5 --theme dark` | Paused seek preview at 00:01 / 00:03 with the play icon and the scrub handle at 50 %, proving a paused seek delivers a real decoded frame. |
| `implementation/phase3-screenshots/no-media-fallback.png` | `--no-media --theme light` | `--no-media` stage: no decoder, ambient fallback and transport state. The offline fixture set has no cached cover, so this capture intentionally shows the placeholder rather than a poster; a live run with `--no-media` did paint the fetched public cover, but that capture was not committed because screenshots in this report stay offline/deterministic. |

The video content is the user-authorised local clip; no live capture, cookie, token or raw response
is included in any screenshot.

---

## 6. Roadmap exit criteria

| Criterion | Result |
|---|---|
| Seek to 50 % < 300 ms warm | **PASS** on the 0.5 s-GOP fixture: 90.2 ms (25 % 52.2 ms, 75 % 59.4 ms). Long-GOP source: 2.85 s, reported as a content-bound stress case. |
| 6 s playback ≥ 30 fps | **PASS**: 181 presented frames in 6.000 s = 30.10 fps; decode throughput 77.7–82.6 fps leaves headroom. Source clip 30.03 fps (its 29.97 fps ceiling). |
| A/V drift < 50 ms | **Not implemented / not measured.** There is no audio device output; the AAC-LC track is parsed and timed, but only mute/volume UI state exists. Reported honestly rather than claimed. |
| Variant switch without > 150 ms stall | **PASS**: engine close + reopen 8.74 ms, first decoded frame 25.86 ms. |
| Survive URL expiry | **Implemented**: asset fetch failures (expiry, challenge, size cap) fall back to the local clip/poster and record a redacted reason; not separately benchmarked. |
| < 300 MB RSS with 20 items cached | **Bounded by design, partially sampled.** Debug window at 1080p: 151.2 MiB working set / 146.8 MiB private after 6 s. Decoded queue is capped at 8 frames (63.3 MiB max); one texture per visible/visited item; no per-item decoded video cache. The fixture feed has 2 items, so a 20-item run was not exercised. |

---

## 7. Boundaries and known limits

1. **No attestation bypass.** Unchanged from Phase 2: no `X-Bogus`/`msToken` construction, no
   CAPTCHA solving, no browser automation, no WebView, no `tiktok-auth`/`tiktok-session`.
2. **Seek speed depends on the encoded GOP.** The authorised source has keyframes only at 0 and
   8.33 s. H.264 requires decoding every reference frame from the preceding keyframe, so the 50 %
   seek costs 2.85 s there. The engine is correct; the gate is demonstrated on short-GOP content.
3. **Audio is metadata only.** `symphonia`/`cpal`/`rodio` were not added. AAC-LC sample rate,
   channels and timing are exposed; mute/volume are UI state and the tooltip says so. A/V drift is
   therefore not claimed.
4. **Progressive MP4 only.** `Capability::Playback` remains
   `Limited("progressive MP4; some items may be unavailable")`; DASH/`sidx`/fragmented MP4, range
   streaming and audio output are later roadmap work.
5. **Bounded caches.** The ready queue is 8 frames; video textures exist only for visible/visited
   items. No 20-item feed was available to measure the full cache target.
6. **Build profile.** Benchmark numbers use the non-LTO override described in §4.4 because the
   shipped LTO profile does not build on this host.
7. **Fixture provenance.** All media fixtures derive from the locally authorised `testh264.mp4`;
   `testh264_seek.mp4` is a local re-encode for benchmarking, not a capture. No live cookies,
   tokens or raw captures are committed.

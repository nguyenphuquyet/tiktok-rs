# Spike 1 — OpenH264 decode of a real GOP

**Roadmap item:** `openh264` decodes a real recorded GOP and produces a correct first frame.
**Crate:** `spikes/spike-decode`
**Date:** 2026-12-14/15
**Host:** Windows, `x86_64-pc-windows-gnu`, rustc 1.100.1, Intel64 Family 6 Model 58
(Ivy Bridge-class), GPU NVIDIA GeForce GT 420 (Fermi).

## Verdict

```
spike=decode probe=tests\fixtures\media\testh264_gop.h264 bytes=2081878 frames=250 dimensions=1080x1920x250 first_checksum=Some(15303437868000268409)
  decoder_init_ms=1.315 decode_mean_ms=10.319 rgb_mean_ms=6.433 errors=0 expect=Some((1080, 1920)) expect_frames=Some(250) matches=true
spike=decode verdict=PASS source=recorded-gop
exit=0
```

**PASS (CONFIRMED).** The probe decodes the real H.264 GOP in `tests/fixtures/media/testh264_gop.h264`
(250 video frames, 1080×1920, 2,081,878 bytes, SHA-256
`6e85ca3d6fec84117a60491a8a6aa06ca0d6ad1e6a2af293e5f1130e1a547802`) with **zero decoder errors**
and deterministic output. The derived GOP comes from the locally authorised 1080×1920 14.8 s
`testh264.mp4` clip: decode-order samples 0–250 (the first keyframe GOP, 0–8.3 s) with their SPS/PPS,
AVCC length prefixes rewritten to Annex-B start codes.

## What was actually run

```sh
cargo build --release -p spike-decode
target/release/spike-decode.exe \
  --probe tests/fixtures/media/testh264_gop.h264 \
  --expect 1080x1920 --expect-frames 250
```

`--probe` performs `nal_units` → `decode` → `flush_remaining` → per-frame RGB conversion and checks
every dimension, optional frame count, and that no packet errored (any error fails the probe).
Auto-discovery mode (no `--probe`) finds the same `.h264` under `tests/fixtures/` and runs the same
probe; the synthetic 320×240 self-test remains available when no GOP exists and reports `BLOCKED`,
never a false PASS.

## Measurements (release, 250-frame 1080×1920 real GOP)

| Run | decoder init | decode mean | RGB conversion mean | Errors | Frames | First RGB checksum |
|---|---:|---:|---:|---:|---:|---:|
| 1 (fresh process) | 1.315 ms | 10.319 ms | 6.433 ms | 0 | 250 | `15303437868000268409` |
| 2 (warm) | 0.863 ms | 10.385 ms | 6.446 ms | 0 | 250 | `15303437868000268409` |
| 3 (warm) | 0.871 ms | 10.301 ms | 6.322 ms | 0 | 250 | `15303437868000268409` |

All 250 frames report `1080x1920`; the first-frame RGB checksum is identical across runs (no dropped
or reordered output). Roughly 16.8 ms/frame decode+conversion puts 1080×1920 software playback just
below 60 fps and comfortably above the 30 fps exit floor on this host; the 540p H.264 variant has
~4× fewer pixels.

## Important implementation finding: B-frames and flushing

The source clip is H.264 High@L4.0 with `has_b_frames=2` and a 429-entry `ctts` table. OpenH264's
default `Decoder::new()` flushes after every `decode` call, which produced **241 errors / 9 frames**
on this stream. The working configuration is:

```rust
let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
let mut decoder = Decoder::with_api_config(OpenH264API::from_source(), config)?;
// decode one access unit per call, then drain delayed frames at end-of-stream:
let remaining = decoder.flush_remaining()?;
```

Samples must be fed in decode order (as stored in the MP4 sample table); decoded frames come out in
display order, so container PTS values must be sorted for presentation mapping. The real container
also carries an AAC-LC 44.1 kHz stereo track, parsed for timing/metadata in Phase 3 but not sent to
an audio output device.

## Correctness checks

- **Dimensions:** all 250 decoded frames are 1080×1920 (matches container `tkhd`/SPS).
- **Decode health:** zero `decode`/`flush_remaining` errors, 250/250 frames emitted.
- **Determinism:** identical first-frame RGB checksum across three separate process runs; the full
  per-frame RGB checksum stream is stable.
- **Invalid input safety:** a truncated/invalid Annex-B packet returns a decoder error rather than
  panicking (synthetic self-test `invalid_packet_safe=true`).
- **Synthetic round trip (not TikTok):** the 3-frame 320×240 encode→decode self-test still passes
  with `deterministic=true`, `luma_within_4=true`.

## Consequences for Phase 3

- `ADR-0013` moves to **Accepted / CONFIRMED** for in-process H.264 via `openh264` + own ISO-BMFF
  parser + software YUV→RGBA + `egui` texture.
- The media crate uses `Flush::NoFlush`, AVCC→Annex-B per sample, SPS/PPS injection at keyframes,
  sorted-PTS display mapping, and `flush_remaining` at end-of-stream.
- Audio output (`symphonia`/`cpal`/`rodio`) is not present in the locked/offline dependency set in
  this environment; Phase 3 parses the AAC track's timing and exposes mute/volume state in the
  control bar, and documents audio rendering as a follow-up rather than claiming it.

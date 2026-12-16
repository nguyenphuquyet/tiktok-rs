# ADR-0013 — Media Backend Strategy

**Status:** Accepted / Confirmed (Spike 1 PASS, 2026-12-15)
**Date:** 2026-12-14
**Deciders:** architecture research
**Supersedes:** `ADR-0005-media-engine.md` (libmpv-first)
**Related:** `VIDEO_DELIVERY_RESEARCH.md`, `NATIVE_MEDIA_ARCHITECTURE.md`,
`MEDIA_ENGINE_COMPARISON.md`, `YTM_RS_ARCHITECTURE_AUDIT.md` A8

---

## Context

V1's `ADR-0005` chose libmpv (LGPL build) as the primary engine, because the official API returned
no media and the product was assumed to need hardware decode at 1080×1920/60.

V2 changes the inputs:

* TikTok serves **progressive MP4 with HTTP Range** (`206`, `Accept-Ranges: bytes`,
  `Content-Range`, `ftyp isom … avc1 mp41`, E19).
* Every sampled item has an **H.264 variant** (540p, ~3.15 Mbps) alongside HEVC variants
  (E20).
* Short clips (seconds) need fast start and seek, not a long-form playback engine.
* libmpv adds a 30–60 MB native dependency, an LGPL relink/source-offer obligation, an FFI
  render-thread contract with deadlock risk, and GL→Metal/Vulkan interop on macOS/Linux
  (`ADR-0005` risks).
* The reference implementation proves that `openh264` + a hand-written ISO-BMFF parser + a
  software YUV→RGB conversion + an `egui::ColorImage` upload is a complete, testable pipeline
  (E24).

The V1 objection ("1080p60 software decode is not viable") is real for HEVC and for 1080p60, but
the observed H.264 variant is 540p, and TikTok clips are short. A 540p H.264 software decode is
well within a modern CPU; the measured conversion cost at 720×1280 is 7.25 ms scalar / 2.11 ms
on 4 threads (p03).

---

## Decision

**v1: in-process H.264 via `openh264`, software YUV→RGB, `egui` texture upload. libmpv (LGPL) is
an optional later backend behind the `VideoBackend` trait, for HEVC and hardware decode.**

| Concern | v1 decision |
|---|---|
| Container | ISO-BMFF parser (own, fuzz-tested): `ftyp/moov/trak/stbl`, sample tables, `sidx/moof` tolerated |
| Video codec | H.264 (`avc1`) via the `openh264` crate |
| Colour | honour SPS VUI (matrix/range); default TV-range BT.709 for HD, BT.601 for SD |
| Conversion | software YUV→RGB on a worker pool; `egui::ColorImage` |
| Audio | AAC via `symphonia`, output via `cpal`/`rodio`; audio device timeline is the clock |
| Fetch | `reqwest` + Range; sequential-first for short clips (p04), prefix preload |
| Presentation | `TextureHandle` in a 9:16 letterboxed stage |
| Fallback | poster + "Open on TikTok" when no playable variant exists |
| DRM | **refuse**; no licence handling (policy + anti-circumvention) |

**Upgrade path (additive, not a rewrite):**

1. `libmpv --enable-lgpl` behind `VideoBackend` for HEVC/hardware decode; keep our UI and
   texture handoff.
2. Platform decoders (Media Foundation / VideoToolbox / VA-API) as further backends.
3. Never MSE, WebCodecs, WASM decoders, or a browser engine.

---

## Why this order

1. **Time to a real player.** H.264 is always present; the sample is 540p; progressive MP4 needs
   no manifest logic. The first milestone can play a real TikTok clip with no native dependency.
2. **Licence simplicity.** `openh264` (BSD-2-Clause) has no relink obligation; the product's
   distribution stays simple.
3. **Testability.** The parser and decoder can be unit-tested against a recorded prefix and first
   GOP; libmpv cannot be tested without a native build.
4. **Risk isolation.** If HEVC or 1080p60 becomes necessary, libmpv is added behind a trait; the
   UI, scheduler, cache and fetch layers do not change.

---

## Consequences

**Positive**

* A working native player in the first media milestone; no 30–60 MB dependency.
* The whole frame path is ours: colour, timing, seek, caching.
* No LGPL relink obligation in v1.
* The `VideoBackend` trait keeps the upgrade cheap.

**Negative / risks**

| Risk | Severity | Mitigation |
|---|---|---|
| CPU decode at 1080p60 HEVC | High | v1 is H.264 540p; HEVC via libmpv later |
| Software YUV→RGB at 60 fps on weak CPUs | Medium | 2–4 worker threads; SIMD; cap 540p; measure (Q11) |
| Own ISO-BMFF parser bugs | High | fuzz target; fixture tests; fall back to poster |
| `openh264` packaging/royalty nuance | Medium | build from source or use the crate's documented binary; legal review |
| Audio/video drift | Medium | audio clock; drop-late policy; A/V test |
| Expired CDN URL | Medium | re-derive from a fresh page/API; poster fallback |

**Neutral**

* The player is intentionally minimal (play/pause/seek/volume/captions), matching TikTok Web, not
  a media centre.

---

## Invariants

1. The media crate never constructs a TikTok URL; it receives a `MediaSource`.
2. No frame is decoded on the UI thread.
3. No unbounded queue: `READY ≈ 8–12` frames; drop late frames rather than catch up.
4. A seek re-opens the byte window at the keyframe before the target; the previous frame stays
   visible.
5. DRM content is refused, not attempted.
6. `unsafe` is confined to the codec binding; `panic = "abort"` across FFI.
7. URLs are bearer-like: never logged, never shared across items, never persisted past expiry.

---

## Spike 1 confirmation (2026-12-15)

`spikes/spike-decode --probe tests/fixtures/media/testh264_gop.h264 --expect 1080x1920
--expect-frames 250` decoded the real 250-frame 1080×1920 first GOP of the authorised local H.264
High@L4.0 clip with 0 errors, PASS/exit 0, and deterministic first-frame RGB checksum
`15303437868000268409` across three runs. Release measurements: decoder init 0.863–1.315 ms
(fresh/warm process), decode 10.301–10.385 ms/frame mean, RGB conversion 6.322–6.446 ms/frame mean.
The clip has B-frames (`has_b_frames=2`, 429 `ctts` entries); OpenH264 must be created with
`DecoderConfig::new().flush_after_decode(Flush::NoFlush)` plus `flush_remaining()` at EOS, otherwise
the default flush-per-call path errors on this stream. AAC-LC metadata/timing is parsed in Phase 3;
audio device output via `symphonia`/`cpal`/`rodio` is deferred because those crates are not in the
approved/offline lock set for this environment.

## Evidence

* `[F]` 206 / `video/mp4` / `Accept-Ranges` / `Content-Range` / `ftyp isom … avc1` (E19).
* `[F]` 4 variants: h264 540p 3.15 Mbps; h265 1080p 1.93; h265 720p 0.95; h265 540p 0.67 (E20).
* `[F]` ytm-rs `video.rs` full pipeline (E24) — design evidence only, GPL.
* `[F]` p03 conversion timings; p04 sequential-vs-range result.
* `[A]` 540p H.264 is affordable on a modern desktop CPU; not benchmarked on this Fermi host.
* `[U]` HEVC decode performance and hardware availability on target machines.

---

## Revisit triggers

* H.264 variants disappear or drop below 540p → re-evaluate.
* 1080p60 becomes a product requirement → libmpv/platform backend.
* A licensing review rejects `openh264` → platform decoders or libmpv.
* A Rust hardware-decode stack matures → smaller binary, same trait.

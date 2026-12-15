# Native Media Architecture

Authored: 2026-12-14. Companion to `VIDEO_DELIVERY_RESEARCH.md` (what the bytes are) and
`YTM_RS_ARCHITECTURE_AUDIT.md` (the reference implementation).

Goal: decode and present TikTok MP4 in a native Rust client at 60 fps on ordinary desktop
hardware, with no browser engine, no MSE, no `<video>`.

---

## 1. Options considered

| Option | Decode | Render into our UI | Licence | Verdict |
|---|---|---|---|---|
| **A. In-process H.264 (`openh264`) + software YUV→RGB + egui texture** | CPU | direct `ColorImage` upload | `openh264` BSD-2-Clause (Cisco binary pays H.264 royalties) | **recommended v1** |
| **B. libmpv with `--enable-lgpl` + render API** | HW (FFmpeg, D3D11/GL) | texture via render API | LGPLv2.1+ with relink obligation | recommended for HEVC/hardware later |
| C. GStreamer | HW | `appsink` → upload | per-plugin audit (some GPL) | heavier, plugin-licence risk |
| D. FFmpeg direct | HW | swscale + upload | LGPL/GPL depending on build | viable, larger surface than A |
| E. WebView/CEF | browser | — | — | rejected (prohibited objective) |
| F. Platform decoders direct (Media Foundation / VideoToolbox / VA-API) | HW | platform textures | platform terms | best long-term, most work |

**[A]** The evidence changes the calculus versus V1: because TikTok serves **progressive MP4 with
Range** and always includes an H.264 variant (E19/E20), option A is sufficient to ship real
playback — it needs no manifest logic, no DRM, and no hardware decode.

---

## 2. Why option A is credible: ytm-rs already does it

**[F]** `src/video.rs` in ytm-rs (GPL-3.0-only, so **read it, do not copy it**) implements exactly
this shape (E24):

* a hand-written ISO-BMFF reader: `boxes()`, `find()`, `parse_track()` (`moov`→ SPS/PPS,
  timescale, default duration, colour info), `parse_index()` (`sidx` → fragments), and
  `parse_fragment()`/`parse_moof()` (sample tables);
* `annex_b()` to convert length-prefixed NAL units into start-code form for the decoder;
* `openh264::decoder::Decoder` with `DecoderConfig`, `DecodedYUV`, `Flush`;
* software colour conversion honouring **SPS VUI** (`full_range`, BT.601 vs BT.709) into
  `egui::ColorImage`;
* a fixed-size ready queue (`READY = 12` frames, ~30 MB at 720p), a `LATE = 0.05 s` drop rule, a
  `SEEK_BACK = 0.5 s` detection, and **the audio engine as the clock** (`AudioStatus`);
* a `Loop` variant for small looping background video, and `glow_colors()` which downsamples a
  frame to 32×18 for ambient tinting — the same mechanic TikTok-style glass UI wants;
* a download path that falls back to a second host when one is unreachable
  (`an_unreachable_host_falls_back_to_the_second_one`).

**[A]** That is a complete, tested blueprint for the hard part. V2's design is a clean-room
reimplementation of the same ideas with TikTok's container specifics and a different clock source.

---

## 3. Recommended pipeline

```
UI thread (egui/wgpu or glow)
   │  wants frame at t
   ▼
FrameScheduler ──► FrameQueue (VecDeque<Frame>, bounded, e.g. 8 frames)
   │                    ▲
   │                    │ push decoded
   ▼                    │
Decoder thread ─────────┘
   │ needs bytes
   ▼
ByteWindow ──► Range fetcher (reqwest, HTTP/2, retry with backoff *for transport errors only*)
   │
   ▼
Container parser (ISO-BMFF: ftyp/moov/trak/stbl/stss/stts/ctts/stsc/stsz/stco, or moof/sidx)
```

Threads: **1 UI**, **1 decode**, **1–2 range fetch**, **1 audio** (if audio is decoded separately,
otherwise audio comes from the same MP4 and is handed to `cpal`/`rodio`). No work on the UI thread
except texture upload and draw.

### 3.1 Frame timing

* Clock source: the audio device timeline once playing; wall clock before first audio frame.
* `take_due(now)` returns the frame whose presentation timestamp ≤ now and the next one is ahead.
* Drop policy: if a frame's PTS is more than ~50 ms behind now, discard it (do not "catch up" by
  rendering late frames).
* Backward jump > 0.5 s ⇒ seek.

### 3.2 Seeking

Use the sample tables to translate a target time into a byte offset and a decode start point
(keyframe at or before target). Issue a new `Range` for the prefix around that offset; keep the
current frame on screen until the first decoded frame after the seek arrives.

### 3.3 Quality selection

Ladder from `video.bitrateInfo[]` (per item). Policy for v1:

1. filter to `Format == mp4`;
2. prefer `h264` while the decoder set is H.264-only;
3. among the codec set, pick the highest `Height` whose `Bitrate` fits the measured throughput
   with a 2× headroom factor;
4. cap at 1080p for v1 (no 4K variants were observed, but do not assume).

Re-open the chosen variant at the current PTS when switching; keep the previous frame visible.

### 3.4 Buffering

* Start playback after the prefix (`ftyp`+`moov` + first keyframe) is available — typically
  ≲300 KB.
* Maintain a byte window of `max(2 s of bitrate, 1 MB)` ahead of the clock.
* Preload the **next** feed item's prefix + poster while the current one plays; cancel on scroll
  reversal.

### 3.5 Colour correctness

Read the SPS VUI: `video_signal_type_present_flag`, `video_full_range_flag`,
`colour_primaries`/`transfer`/`matrix`. Default to TV-range BT.709 for HD, BT.601 for SD. Get this
wrong and skin tones shift — a visible quality defect in a video-first product.

---

## 4. Rendering integration

| UI backend | Upload path | Notes |
|---|---|---|
| `egui` + `glow` (OpenGL) | `TextureHandle` from `ColorImage` | simplest; ytm-rs default; one upload per frame |
| `egui` + `wgpu` | `wgpu::Texture` + custom paint callback | needed if we later decode NV12 on GPU |
| Dedicated video surface | child surface / swapchain | best performance, most complexity |

**v1 recommendation:** `egui`+`glow`, `ColorImage` upload, letterboxed into a 9:16 "stage" with the
glass chrome drawn on top. Measured cost of the conversion step (p03, 4 logical cores):

| Resolution | Scalar | 4 threads |
|---|---|---|
| 720×1280 | 7.25 ms | 2.11 ms |
| 1080×1920 | 16.39 ms | 4.18 ms |
| 1440×2560 | 29.10 ms | 8.47 ms |

**[A]** At 30 fps these are affordable; at 60 fps use 2–4 worker threads or move conversion to a
shader. The GPU upload cost is not measured on this machine (NVIDIA GT 420/Fermi — no
representative benchmark; see `OPEN_QUESTIONS.md` Q11).

---

## 5. HEVC and hardware decode

**[F]** Items expose `h265_hvc1` variants (`bytevc1`) that are 40–70 % smaller at higher resolution
(E20). **[A]** Supporting them is desirable but optional.

Options, in order of effort:

1. **Ship H.264 only** (v1). Always available; 540p; ~3 Mbps. Honest label: "540p".
2. **libmpv (LGPL)** as an optional backend for HEVC/hardware — the client keeps its own UI and
   only borrows decode+render. Requires relink/source-offer compliance.
3. **Platform decoder** (Media Foundation `MFT` on Windows, VideoToolbox on macOS, VA-API on
   Linux) — best power/performance, three backends to maintain.
4. `libde265`/`ffmpeg` in-process — portable, but 1080p HEVC software decode on weak CPUs will
   drop frames.

**Recommendation:** design the `VideoBackend` trait now, implement (1), leave (2) as the planned
upgrade (`ADR-0013`).

---

## 6. Audio

**[A]** Audio is muxed AAC in the same MP4. Two viable routes:

* decode AAC in-process (`symphonia` is already a ytm-rs dependency and handles AAC-LC) and feed
  `cpal`/`rodio`;
* hand the MP4 window to `rodio`'s decoder.

Because TikTok videos are short (seconds), gapless correctness matters less than start latency.
The audio clock must be started only after enough audio is buffered, otherwise video will appear
to "wait".

**Volume normalisation:** `volumeInfo.Loudness`/`Peak` are supplied per item; applying a gentle
gain to `-14 LUFS`-ish targets avoids the jump between a quiet and a loud video in a feed. This is
a real UX differentiator in a scroll feed, and the data is free.

---

## 7. Captions

**[F]** `subtitleInfos[]`/`claInfo.captionInfos[]` carry `webvtt` URLs (E20). **[U]** not fetched.
Design: fetch on demand, parse WebVTT with a small state machine, render as a positioned overlay
inside the stage, allow off/on and language choice where multiple entries exist. Do **not** build
translation (route is gated).

---

## 8. Caching

| Artifact | Key | TTL | Size control |
|---|---|---|---|
| Media prefix (`ftyp`+`moov`+first GOP) | `videoID` + variant | until URL expiry | LRU, ~64 MB |
| Full media (short videos) | `videoID` + variant | ~1 day | LRU, configurable cap |
| Poster/cover | URL hash | ~2 days | LRU, ~32 MB |
| Zoom covers | `(videoID, size)` | ~2 days | LRU |
| Avatars | URL hash | ~1 day | LRU |

**[A]** Caching prefixes is what makes scrolling feel instant; caching full short videos makes
re-watching and looping free. Both are ordinary HTTP cache semantics.

---

## 9. Failure handling

| Failure | Behaviour |
|---|---|
| `403` on `UrlList[2]` | never use it; use `UrlList[0]` |
| `403/404` on all variants | keep poster, offer "Open on TikTok" |
| URL expired | re-derive from a fresh page/API; if unavailable, poster + message |
| Decoder rejects stream | fall back to another variant, then to poster |
| Network stall | keep last frame, show buffering, exponential backoff **at low rate** (not a bypass) |
| Truncated file | resume with `Range` from last good byte |
| Unsupported codec only | show "H.264 not offered for this item" |

---

## 10. Anti-goals

1. No MSE emulation, no WebCodecs shim, no WASM decoder.
2. No DRM licence handling — if an item needs it, refuse and link out.
3. No download-and-rehost; playback is local, transient, and not redistributed.
4. No attempt to make the player's requests look like the web client's beyond ordinary headers.

---

## 11. Concrete module plan

```
media/
  container/   iso_bmff.rs   (boxes, moov, stbl, sidx, moof; fuzz-tested)
  track.rs     (codec params, timescale, colour)
  decode/      h264.rs (openh264), trait VideoBackend, h265_stub.rs
  audio/       aac.rs (symphonia), clock.rs
  fetch.rs     (Range client, resume, prefix strategy, expiry refresh)
  scheduler.rs (FrameQueue, drop/seek policy)
  abr.rs       (ladder selection from bitrateInfo)
  captions.rs  (WebVTT)
  cache.rs     (prefix/full/poster)
  surface.rs   (ColorImage → TextureHandle, letterbox, 9:16 stage)
```

Each module is independently testable with saved fixtures — a prefix of a public MP4 and its
`bitrateInfo` JSON are enough to unit-test the parser end to end.

---

## 12. Verification criteria for the media phase

1. Parse the recorded `ftyp/moov` prefix and print width, height, timescale, codec, colour matrix.
2. Decode the first GOP and produce a correct first frame (visual check against the poster).
3. Play a 6-second item start-to-finish at ≥30 fps with A/V drift < 50 ms.
4. Seek to 50 % and resume within 300 ms on a warm cache.
5. Switch variant mid-playback without a visible stall > 150 ms.
6. Survive an expired URL by refreshing and continuing.
7. Memory ceiling: < 300 MB RSS with 20 items cached.

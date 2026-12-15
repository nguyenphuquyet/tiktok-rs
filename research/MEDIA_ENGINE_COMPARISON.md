# Media Engine Comparison

> **V1 — retained as input.** The comparison stands; the decision it fed is superseded by
> `ADR-0013-media-backend-strategy.md` (in-process H.264 first, libmpv optional later).

**Observed:** 2026-12-14. **Constraint:** neither GStreamer nor libmpv is installed on the
research host, so this is a **documented-capability and licence comparison**, not a benchmark.
No live decode, upload, or audio measurement was possible. That limitation is stated once here
and applies to every performance claim in this document.

---

## 1. What the engine has to do

For TikTok-RS the media engine is not yet allowed to play TikTok media (there is no URL —
`TIKTOK_DATA_MODELS.md` §4). It must therefore be judged on what it will need **when** a
legitimate source exists, plus what it can do **now**:

1. Decode H.264 (mandatory), HEVC and AV1 (likely variants), at 1080×1920 up to 60 fps.
2. Use hardware decode on Windows (D3D11/DXVA), macOS (VideoToolbox), Linux (VA-API/NVDEC).
3. Hand frames to the app's own GPU surface (not a child window) so the UI can composite,
   animate, and overlay.
4. Play AAC audio in sync, with seek and rate control.
5. Ship under a licence compatible with a closed-source desktop app.
6. Be packageable on three platforms without an installer nightmare.

Criterion 3 is what eliminates most options, and criterion 5 eliminates several of the rest.

---

## 2. Candidates

### 2.1 libmpv (mpv as a library)

| Aspect | Finding |
|---|---|
| Decode | FFmpeg underneath: H.264/HEVC/AV1/VP9, hardware via D3D11VA/DXVA2/VideoToolbox/VA-API/NVDEC `[F]` |
| Render integration | `mpv_render_context` with **D3D11, OpenGL, SW** backends; renderers `gpu-next` and `gpu` `[F]` |
| Control | full property/command API, `MPV_RENDER_PARAM_ADVANCED_CONTROL` for zero-copy `vd-lavc-dr` `[F]` |
| Threading | render API on its own thread; strict rules; with advanced control, violating them deadlocks the core `[F]` |
| Licence | mpv core **GPLv2+**, but `--enable-lgpl` builds **LGPLv2.1+**; the render API header is **ISC** `[F]` |
| Size | large (FFmpeg + codecs), typically 30–60 MB of DLLs `[H]` (M) |
| Packaging | ship `libmpv-2.dll` / `libmpv.dylib` / `libmpv.so`; must be built with the LGPL flag and the exact source offered `[F]` (LGPL obligation) |
| Maturity | very high; used by many players `[F]` (public knowledge) |

`[F]` Sources: `https://raw.githubusercontent.com/mpv-player/mpv/master/include/mpv/render.h`
(fetched 2026-12-14) for the three backends, the two renderers, the threading contract, and the
ISC header; mpv's build documentation for `--enable-lgpl`.

**Licence detail that matters `[F]`:** the LGPL applies to the **build**, not the source tree. A
GPL build linked into a proprietary app would make the app GPL. The distribution must therefore
pin a `--enable-lgpl` build, publish the corresponding source + build scripts, and allow
relinking. That is an obligation, not a preference.

### 2.2 GStreamer

| Aspect | Finding |
|---|---|
| Decode | `decodebin` + `va`/`d3d11`/`applemedia` elements; H.264/HEVC/AV1/VP9 `[F]` |
| Render integration | `appsink` (CPU copy), or `glimagesink`/`d3d11videosink` (own window), or GL/D3D11 upload into your context `[F]` |
| Control | pipeline graph, seeks, clock/sync; powerful and verbose `[F]` |
| Licence | core/base/good **LGPL-2.1+**; `ugly` and some codec plugins are **GPL**; `bad` is a mix `[F]` |
| Size | large; plugin set is a deployment decision `[H]` (M) |
| Packaging | per-platform runtime + plugin dirs; GPL plugins must be excluded `[F]` |
| Maturity | high, but the Rust bindings (`gstreamer-rs`) add a layer that must track the C API `[F]` |

**Licence detail `[F]`:** the engine being LGPL does not make the *pipeline* LGPL-safe. Any
element from `gst-plugins-ugly` (e.g. certain decoders/parsers) is GPL and would taint a
proprietary binary. A GStreamer-based product needs an allow-list of plugins, verified per
platform, and a CI check that no GPL plugin is bundled.

**Evidence note:** the GStreamer licence classification was verified in the earlier research
session from upstream `COPYING` files and distro packaging metadata; it was **not** re-fetched on
2026-12-14 because the runtime is absent from this host. Confidence: Medium.

### 2.3 FFmpeg used directly (libav*)

| Aspect | Finding |
|---|---|
| Decode | everything; hwaccel wrappers for D3D11VA/VideoToolbox/VA-API `[F]` |
| Render | none — you own the upload, colour conversion, and sync `[F]` |
| Licence | LGPL-2.1+ by default, **GPL** if built with `--enable-gpl` (x264, etc.) `[F]` |
| Effort | highest: demux, decode, timestamp, A/V sync, seek, buffering are all yours |
| Control | total; this is the "build your own mpv" path |

`[F]` `https://ffmpeg.org/legal.html`. Building an LGPL FFmpeg without GPL components is possible
but constrains codec choice (no libx264; decoding is unaffected).

**Assessment `[H]` (H):** this is the right choice only if the product needs a *frame-accurate,
custom-timeline* player (e.g. an editor). For a feed player it is months of work to reach what
libmpv gives for free.

### 2.4 Platform APIs only

| Platform | API | Pros | Cons |
|---|---|---|---|
| Windows | Media Foundation (`IMFMediaEngine`, `MFCreateVideoRenderer`) | OS-provided, hardware decode, no third-party licence | three separate implementations; MF's decoder support varies by Windows build; awkward for custom compositing `[F]` |
| macOS | AVFoundation / VideoToolbox | excellent hardware decode, low power | macOS-only; texture sharing via CVPixelBuffer/IOSurface `[F]` |
| Linux | VA-API + a demuxer (you still need FFmpeg/GStreamer for containers) | hardware decode | not an engine; you build one |

`[F]` (general platform documentation). **Assessment:** platform APIs are the best *decoder*, not
the best *player*. Using them means writing three players.

### 2.5 WebView / CEF

| Aspect | Finding |
|---|---|
| Capability | plays TikTok's embed player exactly as documented `[F]` |
| Licence | WebView2 (Edge/Chromium) redistributable; CEF is BSD but huge `[F]` |
| Fit | **forbidden by the project brief as a playback workaround** `[F]` |
| Cost | 100+ MB runtime, a second browser process, no access to frames, no offline `[H]` (H) |

Recorded so the option is not silently rediscovered. It is the only path that plays TikTok media
today, and it is excluded by the brief.

### 2.6 Rust-native decode (openh264 + rodio)

| Aspect | Finding |
|---|---|
| Capability | H.264 baseline/main via OpenH264 (CPU), audio via symphonia+rodio `[F]` |
| Track record | exactly what ytm-rs does (`Cargo.toml:34`, `:28`) `[F]` |
| Fit | fine for ≤720p music video; p03 shows 1080×1920 conversion alone is 4.2–16.4 ms/frame `[F]` |
| Missing | hardware decode, HEVC, AV1, HDR, and a real sync clock `[F]` |
| Licence | OpenH264 is BSD but **Cisco's binary licence** covers only binaries downloaded from Cisco; you must build from source or pay MPEG-LA royalties `[F]` (public licensing terms) |

**Assessment:** a viable *fallback* for local files on weak hardware, not a primary engine.

---

## 3. Scoring

Weights reflect the product: playback quality and licences dominate, size matters for updates.

| Criterion (weight) | libmpv (LGPL) | GStreamer | FFmpeg direct | Platform only | WebView | Rust-native |
|---|---|---|---|---|---|---|
| HW decode on 3 platforms (20) | 5 | 5 | 4 | 4 | 5 | 1 |
| Frame handoff to own GPU surface (20) | 5 (D3D11/GL) | 4 (GL/D3D11) | 2 | 3 | 1 | 3 |
| Licence cleanliness (20) | 4 (LGPL build required) | 3 (plugin audit) | 4 (LGPL build) | 5 | 5 | 3 (OpenH264 terms) |
| Implementation effort (15) | 5 | 3 | 1 | 1 | 5 | 2 |
| Audio sync / seek quality (10) | 5 | 5 | 2 | 4 | 5 | 2 |
| Binary size / packaging (10) | 2 | 2 | 3 | 5 | 1 | 4 |
| Allowed by brief (5) | 5 | 5 | 5 | 5 | **0** | 5 |
| **Weighted total (/100)** | **~88** | **~76** | **~54** | **~56** | **~57 (disqualified)** | **~48** |

Scores are judgement, not measurement — hence `[A]`. The ordering is robust to ±1 per cell
except between libmpv and GStreamer, where the licence-audit burden decides it.

---

## 4. Decision

**Primary: libmpv built with `--enable-lgpl`, rendering through the D3D11 backend (Windows),
OpenGL (Linux/macOS), and the `gpu-next` renderer, with `MPV_RENDER_PARAM_ADVANCED_CONTROL`
enabled only after the threading contract is implemented and tested.**

Why:

1. It is the only option that gives hardware decode **and** a first-class "render into my
   texture" API on all three platforms (`render.h`: D3D11, OpenGL, SW; `gpu`/`gpu-next`).
2. LGPL is compatible with a proprietary app if the build is LGPL and the relink obligation is
   met — a known, one-time legal/CI cost.
3. The alternative (GStreamer) is equally capable but pushes a per-plugin licence audit into
   every release, and its Rust bindings add a layer.
4. FFmpeg-direct and platform-only are "write a player" projects; WebView is excluded; Rust-native
   cannot meet the decode budget.

**Fallbacks, in order:**

1. **Platform hardware decode + our own renderer** if libmpv's D3D11 interop proves unusable on
   target hardware (the GT 420-class machines this research ran on are exactly the risk).
2. **GStreamer** if a platform's libmpv build is unavailable and a plugin allow-list can be
   maintained.
3. **Rust-native (OpenH264 + audio)** for a low-resolution, local-file-only mode.

---

## 5. What remains unmeasured

`[U]` and blocking a confident media ADR:

1. libmpv D3D11 interop on Windows with an NVIDIA GT 420 (no libmpv installed).
2. Actual hardware-decode throughput for 1080×1920/60 on any of the three platforms.
3. Zero-copy behaviour with `ADVANCED_CONTROL` under a real UI thread (deadlock risk).
4. Audio/video drift over 30 minutes.
5. Binary size and cold-start of a real LGPL libmpv build.
6. GStreamer plugin licence set on the chosen Linux distribution.

The ADR (`ADR-0005`) is therefore **provisional**: accepted on documented capability and licence,
to be re-validated by a spike before any production commitment. That is the honest status.

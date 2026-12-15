# ADR-0005 — Media Engine

**Status:** **Superseded by `ADR-0013-media-backend-strategy.md`** (V2, 2026-12-14). Retained as
history. Original status: Provisional — accepted on documented capability and licence; **gated on a
spike** before any production commitment.
**Date:** 2026-12-14
**Related:** `MEDIA_ENGINE_COMPARISON.md`, `MEDIA_PIPELINE_ARCHITECTURE.md`,
`NATIVE_VIDEO_RENDERING.md`, `TECHNOLOGY_SELECTION.md` §8, `prototypes/p03_frame_path`,
`prototypes/p04_range_prefetch`

---

## Context

The official API returns **no media URL** (`TIKTOK_DATA_MODELS.md` §4). So the engine cannot, today,
play a TikTok video. It must nevertheless be chosen now, because:

1. The product will play **user-owned local files** natively from day one (`PlaybackSource::LocalFile`).
2. A licensed source may appear later (partner programme, user-supplied manifest); the engine
   should be the one we keep, not a stop-gap.
3. The engine determines the render integration, the threading model, the packaging size, and the
   licence obligations of the whole product.

The hard requirements, in order: hardware decode on three platforms; frames handed to **our** GPU
surface (not a child window); A/V sync and seek that do not need re-implementation; a licence
compatible with a closed-source binary; packageable without an installer project.

The research host has **no libmpv and no GStreamer installed**, and its GPU is a GeForce GT 420
(Fermi, D3D11 FL11_0). Therefore this ADR is based on documented API and licence facts, plus the
CPU-side measurements in p03/p04 — not on a live decode benchmark. That is stated once here and is
the reason for the `Provisional` status.

## Decision

**Primary: libmpv built with `--enable-lgpl`, driven through the render API.**

| Concern | Choice |
|---|---|
| Distribution | `libmpv-2.dll` / `libmpv.dylib` / `libmpv.so`, **built by us** with `--enable-lgpl` |
| Render backend | `MPV_RENDER_API_TYPE_D3D11` (Windows), `MPV_RENDER_API_TYPE_OPENGL` (macOS, Linux) |
| Renderer | `gpu-next` (default in current mpv), `gpu` as fallback |
| Frame path | `mpv_render_context_render` into our texture; triple-buffered handoff (p03) |
| Advanced control | **Deferred**: `MPV_RENDER_PARAM_ADVANCED_CONTROL` only after the threading contract is implemented and stress-tested |
| Audio | mpv's AO (WASAPI / CoreAudio / PipeWire); the app does not own the clock |
| Fetching | **Above the engine**: `TransferPolicy` in `app`/`media`, not mpv's network stack, when the source is ours |

**Why libmpv.** It is the only candidate that gives hardware decode *and* a first-class
"render into my texture" API on all three platforms, with the A/V clock, seek, and container
handling already solved (`MEDIA_ENGINE_COMPARISON.md` §3, weighted ~88/100).

**Why the LGPL build is not optional.** mpv core is GPLv2+; `--enable-lgpl` produces LGPLv2.1+.
A GPL build linked into a proprietary binary makes the binary GPL. The distribution must therefore
pin an LGPL build, publish the corresponding source and build scripts, and permit relinking. This
is an obligation, not a preference (`LEGAL_AND_COMPLIANCE.md` §5).

**Why D3D11 and not "the platform API".** `render.h` defines exactly three backends: D3D11,
OpenGL, and software. There is **no Metal and no Vulkan render API**. On Windows that is ideal —
one D3D11 device shared with the UI renderer is the zero-copy path. On macOS and Linux the frame
arrives as a GL texture and must be shared with a Metal/Vulkan UI renderer, or the UI must render
with GL. That interop is the largest portability risk in this decision (see Consequences).

**Fallbacks, in order:**

1. **Platform hardware decode + our own renderer** — if libmpv's D3D11 interop is unusable on
   target hardware. Highest effort, best control.
2. **GStreamer** — if a platform lacks a usable LGPL libmpv build and a plugin allow-list can be
   maintained (`gst-plugins-ugly` is GPL and must never be bundled).
3. **Rust-native (OpenH264 + symphonia/rodio)** — local files only, ≤720p. p03 shows CPU
   YUV→RGBA already costs 7.25 ms/frame at 720p scalar, so this is a degraded mode, not a plan.

**Rejected outright:** WebView/CEF playback (forbidden by the brief as a workaround); FFmpeg
direct (a "write a player" project); Media Foundation only (three players, awkward compositing);
any GPL build of mpv/FFmpeg.

## Consequences

**Positive**

* Native playback of licensed/local media is achievable at 1080×1920/60 with hardware decode.
* Overlays, transitions, PiP, and offline playback are possible because frames are a texture.
* `unsafe` is confined to one crate (`media`); the rest of the workspace is safe Rust.
* Seek, buffering, and A/V sync are not our code to get wrong.

**Negative / risks**

| Risk | Severity | Mitigation |
|---|---|---|
| **GL→Metal/Vulkan interop on macOS/Linux** — no native Metal/Vulkan backend in `render.h` | High | Spike first on macOS; if it fails, render the UI with GL on that platform or fall back to platform decode |
| Hardware decode on old GPUs (the Fermi host) | Medium | Test on the weakest supported GPU; software decode fallback with a resolution cap |
| `ADVANCED_CONTROL` deadlock if the render-thread contract is violated | High | Do not enable until the loop is implemented; watchdog on `report_swap`; a deadlock is a shipped bug |
| Binary size ~30–60 MB of DLLs | Medium | Accept; optional "lite" build later; never download the library at install time (S10) |
| LGPL relink/source-offer process | Medium | `third_party/libmpv/BUILD.md` + hash + CI check; ship licence text |
| No live benchmark yet | High (decision confidence) | The spike in §Spike is the gate |
| Child-window embedding temptation (`wid`) | Low | Forbidden by invariant 4; it breaks compositing and is discouraged by `render.h` |

## Invariants

1. **One `mpv_render_context` per mpv core**, and it is freed **before** the core
   (`render.h`, lifecycle).
2. **All `mpv_render_*` calls happen on one dedicated render thread.** That thread never calls
   non-render libmpv APIs and never waits on the core.
3. **`mpv_render_context_report_swap` is called exactly once per presented frame, or never** — not
   intermittently.
4. **No `wid`/HWND embedding.** The engine renders into a texture we own.
5. **`ADVANCED_CONTROL` stays off** until the update-callback → `mpv_render_context_update()` →
   render loop is implemented and passes a 30-minute soak.
6. **No panics across FFI.** `panic = "abort"`; every callback body is wrapped and converted to a
   state transition before returning.
7. **The engine never fetches from TikTok.** It receives a `PlaybackSource`; media URLs are not
   something this layer can construct (`TIKTOK_DATA_MODELS.md` §2.2).
8. **The LGPL build hash is recorded** and the same artefact is used in CI and release.
9. **Dropping the engine** stops playback, frees the render context, then the core, in that order.

## Spike (the gate)

One week, on all three platforms, before this ADR becomes `Accepted`:

1. Build libmpv `--enable-lgpl` from a pinned source tag; record flags and SHA-256.
2. Windows: shared D3D11 device, `gpu-next`, 1080×1920/60 H.264 for 10 minutes; assert no dropped
   frames beyond threshold, no device-loss freeze, correct colour on colour bars + skin tones.
3. macOS: GL render → Metal/wgpu texture (IOSurface) at 1080×1920/60; measure the copy cost.
4. Linux: GL render → Vulkan/wgpu (dmabuf) on Wayland and X11.
5. Enable `ADVANCED_CONTROL`; run a 30-minute soak with seeks and window resizes; assert no
   deadlock.
6. Measure time-to-first-frame, CPU, GPU, and RSS; compare against the §8 budget in
   `NATIVE_VIDEO_RENDERING.md`.

**Fail criteria:** any platform where the handoff costs > 4 ms/frame at 1080p60, or a reproducible
deadlock, or no hardware decode on the reference machine → fall back per §Decision.

## Evidence

* `[F]` Backends D3D11/OpenGL/SW; renderers `gpu`/`gpu-next`; render-thread contract;
  `ADVANCED_CONTROL` deadlock warning; `wid` discouraged — `render.h`, fetched 2026-12-14.
* `[F]` mpv core GPLv2+; `--enable-lgpl` → LGPLv2.1+; `render.h` itself ISC.
* `[F]` p03: YUV→RGBA 1080×1920 costs 16.39 ms scalar / 4.18 ms on 4 threads; triple-buffer handoff
  < 1 ns/frame over 10,000 frames.
* `[F]` p04: block/range fetching is a 2.3× throughput win but costs an extra RTT; short clips
  should default to sequential.
* `[F]` GStreamer core LGPL, `ugly` GPL; OpenH264 binary licence covers Cisco-built binaries only.
* `[U]` No live libmpv/GStreamer decode, upload, or audio measurement was possible on this host.

## Revisit triggers

* Spike fails on D3D11 interop or GL→Metal/Vulkan → platform decode + own renderer, or GStreamer.
* TikTok launches a licensed native playback programme → the engine becomes performance-critical
  and this ADR must be re-scored with real media.
* The project relicenses to GPL-3.0 → GPL mpv builds and FFmpeg `--enable-gpl` become legal; the
  calculus changes (not recommended; it changes the product).
* A Rust-native stack (e.g. a mature hardware-decode crate) closes the gap → re-evaluate for a
  smaller binary.

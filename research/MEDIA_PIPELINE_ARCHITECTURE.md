# Media Pipeline Architecture

> **V1 — retained as input.** The engine assumption below (libmpv-first) is superseded by
> `ADR-0013-media-backend-strategy.md` (openh264 first, libmpv optional). The stage boundaries,
> threading notes, and player states remain valid and are carried into
> `NATIVE_MEDIA_ARCHITECTURE.md`.

**Observed:** 2026-12-14. **Scope:** the data path from "bytes" to "pixels and sound", the
threading model, the buffering/seek policy, and the states a player must expose. It assumes
libmpv (LGPL) as the engine (`MEDIA_ENGINE_COMPARISON.md` §4, `ADR-0005`), but the stage
boundaries are engine-neutral.

---

## 1. Stages

```
             ┌──────────── source selection ────────────┐
             │ PlaybackSource (see TIKTOK_DATA_MODELS)  │
             │  Unavailable | LocalFile | Manifest | Embed
             └───────────────┬──────────────────────────┘
                             │
                    ┌────────▼────────┐
                    │  Source resolver │  validates URL/file, resolves redirects,
                    │  (async, tokio)  │  attaches headers, checks expiry
                    └────────┬────────┘
                             │  resolved source + policy
                    ┌────────▼────────┐
                    │  Transfer policy │  sequential vs ranges (p04), buffer target
                    └────────┬────────┘
                             │  bytes / demuxed packets
                    ┌────────▼────────┐
                    │  Engine (mpv)    │  demux + decode + A/V clock + hwdec
                    │  core + demuxer  │  runs on its own thread(s)
                    └────┬───────┬────┘
             video frames│       │audio samples
                    ┌────▼───┐ ┌─▼──────────┐
                    │ Render │ │ Audio out  │
                    │ thread │ │ (WASAPI/   │
                    │        │ │ CoreAudio/ │
                    └────┬───┘ │ PipeWire)  │
                         │     └────────────┘
                    ┌────▼─────────────┐
                    │ GPU texture + UI │  egui/Slint swapchain on the UI thread
                    └──────────────────┘
```

**Invariant 1 `[F]`:** the UI thread never blocks on the engine. mpv's render API requires all
`mpv_render_*` calls on one dedicated thread, and warns that calling normal libmpv APIs from that
thread can deadlock (`render.h`, "Threading"). Therefore: UI thread → render thread → mpv core,
with only message passing between them.

**Invariant 2 `[F]`:** at most one `mpv_render_context` per mpv core, and it must be freed before
the core (`render.h`, "Context and handle lifecycle").

**Invariant 3 `[F]`:** with `MPV_RENDER_PARAM_ADVANCED_CONTROL` set, the update callback **must**
be followed by `mpv_render_context_update()` on the render thread, and the render thread must
never wait on the core. Violating this is a "real deadlock", not a warning. Enable it only after
the loop below is implemented and stress-tested.

---

## 2. Render loop (the part that decides smoothness)

```
render thread:
  loop {
    wait for (update_callback OR ui_wakeup)
    if advanced_control { flags = mpv_render_context_update(ctx) }
    if flags & FRAME {
        acquire back buffer from the triple ring
        mpv_render_context_render(ctx, [D3D11_FBO=back, BLOCK_FOR_TARGET_TIME, ...])
        publish(back)              // atomic generation++
        request_repaint()          // wake UI thread
    }
  }

ui thread:
  if generation != last_seen {
      take newest complete front buffer
      upload/bind as texture; draw
      mpv_render_context_report_swap(ctx)   // optional: better timing
  }
```

`[F]` `mpv_render_context_render` blocks until the frame's target display time when
`BLOCK_FOR_TARGET_TIME` is set (default), which is how mpv paces to video FPS. Reporting the swap
improves timing but must be consistent.

p03 measured the handoff at **sub-nanosecond** per frame (10,000 frames, timer resolution), so the
ring is not the bottleneck; the decoder and the GPU upload are.

---

## 3. Buffering and transfer policy

p04's result drives this. The policy is a small state machine, not a constant:

| Condition | Policy |
|---|---|
| Clip ≤ 30 s and measured throughput ≥ 2× bitrate | one sequential GET; keep the connection; no ranges |
| Measured throughput < 1.2× bitrate, or buffer < 3 s | escalate: 64 KiB first block **on a second stream/connection**, then 256 KiB workers |
| Seek beyond buffered range | cancel outstanding ranges, issue a range at the seek point first, then resume |
| Source has no `Range` support (`Accept-Ranges: none`) | sequential only; buffer ahead; disable seek beyond buffer |
| Expired signed URL (403) | re-resolve from the API; if that fails, fail the item, keep the session |

`[F]`/`[A]` rationale: p04 shows parallel ranges are 2.3× faster to *complete* on a 120 ms link
but cost an extra RTT to *start*; a fixed policy is either wasteful or slow. `[A]` (H) the
1.2×/3 s thresholds are starting points to be tuned by telemetry, not laws.

**Buffer target `[A]` (M):** 4 s of video or 8 MiB, whichever is larger, capped at 32 MiB. On a
phone-sized clip this is most of the file; on a long one it is enough to absorb a stall.

---

## 4. Audio clock and sync

`[F]` mpv owns the A/V clock; the app must not implement its own. The app's job is to:

1. not stall the render thread while audio plays (hence the thread split);
2. surface `audio-device` selection through the platform mixer;
3. handle device loss (unplugged headphones) by re-opening the sink and re-syncing, not by
   restarting the item;
4. keep the system awake during playback (`ytm-rs` does this with a screensaver inhibitor —
   `src/awake.rs`; the same idea applies, via `SetThreadExecutionState` on Windows).

`[H]` (M) Audio-only mode is a first-class state for a feed app: it lets a user keep listening
while the window is hidden, and it is the only mode that remains useful if video decode fails on
old hardware.

---

## 5. Seek

```
seek(target_s):
  if target within buffered range -> engine seek (keyframe-accurate), show frame
  else -> pause rendering, issue range at target, keep last frame blurred,
          resume when the first keyframe after target is decoded
```

`[F]` mpv reports seekability and performs the keyframe hunt; the app must show the *poster*
(cover image) during the hunt rather than a black frame, because a 1080p keyframe can take
hundreds of ms on a slow link.

**Scrub semantics `[A]` (M):** while dragging, seek coarsely at most every 100 ms and render the
cover or the last decoded frame; commit a precise seek on release. This avoids flooding the
engine with seeks it will cancel.

---

## 6. States

```
Idle ──load──► Resolving ──ok──► Buffering ──enough──► Playing ⇄ Paused
  ▲                │                  │                   │
  │                └──fail──► Failed  └──stall──► Buffering
  │                                        │
  └──────────── Unavailable ◄──────────────┘  (no media URL: terminal, by design)
```

`PlaybackState` is exposed to the UI as a plain enum plus a `position_ms`/`duration_ms` pair.
`Unavailable { reason }` is a **terminal** state, not an error dialog: it is what the Display API
returns for every video (`TIKTOK_DATA_MODELS.md` §2.2). The UI's job is to show the cover and a
"watch on TikTok" action, not a spinner.

---

## 7. Failure handling

| Failure | Detection | Response |
|---|---|---|
| URL expired | HTTP 403/410 from the source | re-resolve once; then `Failed` for the item |
| Decoder init failed (codec unsupported) | engine error event | retry with a software decoder; then `Unavailable` |
| Hardware decode lost (driver reset) | engine error / device-removed | recreate the render context; resume at position |
| Audio device lost | sink error | re-open default device; resync |
| Disk full (cache) | write error | stop caching, keep streaming, warn once |
| Render thread blocked | watchdog on `report_swap` cadence | log + recreate context; never auto-enable advanced control after this |

`[F]` Windows reports a lost D3D11 device as `DXGI_ERROR_DEVICE_REMOVED`; a player that ignores it
shows a frozen last frame forever. Treat it as a normal event.

---

## 8. What the pipeline must **not** do

1. **No child-window embedding.** `wid` embedding is explicitly discouraged in `render.h`
   ("window embedding can cause various issues, especially with GUI toolkits"), and it breaks
   compositing, clipping, and multi-monitor scaling.
2. **No CPU RGBA conversion in the common path.** p03 shows it costs 4–16 ms/frame; let the
   renderer sample NV12 (`NATIVE_VIDEO_RENDERING.md` §3).
3. **No per-frame allocation.** The triple ring is allocated once per resolution change.
4. **No unbounded prefetch.** A feed that downloads the next 20 videos is a bandwidth complaint
   and a ToS risk (`III.3(g)`, excessive usage). Prefetch at most one item ahead, only on Wi-Fi
   or explicit user setting.
5. **No silent autoplay with audio.** Platform convention and basic courtesy; start muted or
   paused.

---

## 9. Instrumentation

Minimum counters, all local, no identifiers:

* time-to-first-frame (load → first `report_swap`), p50/p95;
* frames rendered / dropped, per item;
* buffer depth (s) over time;
* bytes fetched, requests issued, range vs sequential ratio;
* decode path (hw/sw) and resolution;
* seek latency p50/p95.

`[A]` (M) These are the numbers that would turn `MEDIA_ENGINE_COMPARISON.md` from a documented
comparison into a measured one, and the first thing to build once a real engine is linked.

---

## 10. Conclusion

The pipeline is conventional modern-player architecture: a thread-isolated engine, a render
thread that owns the only legal render context, a triple-buffered texture handoff (measured
free), an adaptive transfer policy (measured to matter), and an explicit `Unavailable` state
because the official API returns no media. The only unusual decision is the last one — and it is
the one that keeps the design honest.

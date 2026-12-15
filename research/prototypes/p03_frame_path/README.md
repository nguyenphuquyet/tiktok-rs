# p03 — CPU frame path for 9:16 video (YUV420 → RGBA and the handoff)

**Classification:** research prototype, pure CPU, synthetic frames.
**Measured:** 2026-12-14. **Verdict:** the conversion is affordable but not free; the real
conclusion is "do not do it on the CPU in the common case".

## Objective

If TikTok-RS decodes video itself and hands frames to a GPU texture, some work is unavoidable
in the software layer: YUV 4:2:0 → RGBA (if the renderer samples RGB), a row-wise copy into a
staging buffer, and a handoff to the UI thread without copying twice. At 30 fps the budget is
33.3 ms and at 60 fps it is 16.7 ms. How much of that budget does the part we control consume
at real 9:16 resolutions?

## Implementation

* Resolutions: `720×1280`, `1080×1920`, `1440×2560`.
* `yuv420_to_rgba_scalar` — BT.601 limited-range, one output pixel at a time, no SIMD.
  Deliberately the pessimistic fallback a dependency-free implementation would ship.
* `yuv420_to_rgba_banded(n)` — the same arithmetic split into `n` horizontal bands, one thread
  per band, each computing its **absolute** row (`from + row`) so band boundaries cannot
  overlap or under-run.
* Triple-buffered staging ring: convert into the back buffer, publish with a monotonic
  `AtomicU64` generation counter; the consumer takes the newest complete generation, so the
  steady-state handoff is a load plus an index, not a copy.
* 300 frames per configuration; median per-frame cost and the implied fps ceiling.

## Test procedure

```
cargo build --release
.\target\release\p03_frame_path.exe
```

Prints one table, then a 10,000-frame handoff loop that asserts every published generation was
observed exactly once.

## Measured results

Host: 4 logical cores.

```
size          frame MiB   scalar med   banded med scalar fps banded fps
720x1280           3.52     7.2485ms     2.1124ms      138.0      473.4
1080x1920          7.91    16.3889ms     4.1849ms       61.0      239.0
1440x2560         14.06    29.0972ms     8.4748ms       34.4      118.0

Triple-buffer handoff: 0ns per frame (0 ns), generation=10000
```

Derived: at 1080×1920 the scalar path costs **49 %** of a 33.3 ms budget and **98 %** of a
16.7 ms budget; the 4-thread banded path costs 12.6 % / 25.1 %. At 1440×2560 the scalar path
misses 30 fps outright.

## Limitations

* **No GPU upload is timed.** That needs a live device and a real backend; libmpv and GStreamer
  are not installed on this host, and the GPU is a GeForce GT 420, so any upload number would be
  unrepresentative of a modern machine.
* Synthetic frames (flat Y/U/V), so cache behaviour is friendlier than real content; the numbers
  are a lower bound on the *arithmetic* and an upper bound on nothing.
* Scalar conversion is intentionally the worst case. A SIMD (`std::simd`, `wide`, or hand-written
  SSE2/NEON) implementation would land closer to the banded number without threads.
* Banding scales with cores; 4 is a low-end laptop, not a floor.

## Conclusions

1. A CPU YUV→RGBA pass at 1080×1920 **fits** inside a 30 fps budget on 4 low-end cores, and can
   be made to fit at 60 fps with banding. So a "decoder hands RGBA" design is not disqualified.
2. But it is pure waste. libmpv's `gpu-next`/`gpu` renderers and GStreamer's GL path sample NV12
   in a shader; the frame never becomes RGBA on the CPU. The measured 4–16 ms is the price of
   *not* using them.
3. Design consequence: the texture path must accept **both** an RGBA upload and a
   two-plane YUV (NV12/I420) upload. Keep the scalar converter as the fallback for drivers or
   decode paths that only produce system-memory YUV.
4. The handoff itself is free (sub-nanosecond, below timer resolution). Frame pacing and decoder
   scheduling decide smoothness, not this copy — so do not build an elaborate queue around it;
   a triple buffer with a generation counter is sufficient.

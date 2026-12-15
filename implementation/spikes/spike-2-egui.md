# Spike 2 — egui 1080×1920 stage at 60 fps

**Roadmap item:** an egui window presents a 1080×1920 texture at 60 fps; record frame time, CPU, RSS.
**Crate:** `spikes/spike-egui`
**Date:** 2026-12-14/15
**Host:** Windows, `x86_64-pc-windows-gnu`, rustc 1.100.1, Intel64 Family 6 Model 58,
NVIDIA GeForce GT 420 (Fermi). egui/epaint 0.38.0, eframe/glow 0.38.0.

## Verdict

```
spike=egui verdict=PASS            (headless, exit 0)
spike=egui verdict=PASS mode=window (eframe/glow, exit 0)
```

## Commands

```sh
cargo run --release -p spike-egui -- --headless   # default; CI-safe, no display
cargo run --release -p spike-egui -- --window     # eframe/glow window; opt-in
cargo build -p spike-egui --no-default-features   # eframe excluded entirely
```

Both `--headless` and `--window` ran on this host. The window path is gated behind the default
`window` feature so CI can build the headless binary with `--no-default-features`.

## Headless results (CPU only, deterministic)

The CI path builds **without eframe**:

```sh
cargo run --release -p spike-egui --no-default-features -- --headless
```

```
frames=180 warmup=30 ppp=1 elapsed_s=1.41
frame_ms p50=6.595 p95=7.076 p99=7.495 worst1pct_avg=7.667 jitter_sd=0.240 fps_from_p50=151.6
components_mean_ms image=4.781 texture_set=0.004 ui=0.055 tessellate=0.148 upload_copy=1.153
mesh vertices=2678 indices=10461 checksum=6562423894018005570 deterministic=true uploads_max_per_frame=2
texture_bytes_total=1743921152 (1663.1 MiB over 180 frames)
rss_before_mb=20.8 rss_after_mb=15.4 cpu_seconds=1.406
within_60hz_cpu_budget=true (p99 7.495 ms vs 16.667 ms)
```

A second headless run with the default `window` feature linked (eframe present but unused) reported
`p50=7.987 p95=10.448 p99=13.577 worst1pct_avg=17.527 jitter_sd=1.473`, 2,606 vertices. Timing
varies run-to-run and with the linked font set; **both runs stay inside the 16.667 ms p99 budget**,
and the worst-1 % tail can reach ~17.5 ms. Treat the headless p99 as **7.5–13.6 ms**, not a single
number.

Interpretation:

- Layout + paint-list construction is tiny (`ui ≈ 0.06 ms`) and tessellation is `≈0.15 ms`; the
  textured stage plus the title bar, five action buttons, caption plate and progress bar produce
  only ~2.6–2.7 k vertices / ~10.4 k indices.
- The dominant cost is **building the synthetic RGBA frame** (`image ≈ 4.8–5.8 ms`). A real client
  gets frames from the decoder instead, so this is a pessimistic stand-in, not the steady-state UI
  cost.
- The CPU memcpy into a staging buffer (`upload_copy ≈ 1.2–1.4 ms`) is what a GL backend would do
  before `glTexSubImage2D`. The two uploads per frame are the 1080×1920 stage plus an atlas/delta.
- p99 is inside the 16.667 ms frame budget; the worst 1 % average (up to 17.5 ms) is not, so headroom
  is thin on this CPU. Moving frame generation off the UI thread (Phase 1) removes the largest term.

## Window results (eframe + glow, VSync on)

```
frames=180 wall_s=3.169 fps=56.5 p50_ms=16.679 p95_ms=17.622 p99_ms=18.150
rss_mb=114.6 cpu_seconds=2.812
spike=egui verdict=PASS mode=window
```

- `p50 = 16.679 ms` is one 60 Hz VSync interval (59.96 fps). The 56.5 fps average includes startup.
- CPU time 2.812 s over 3.169 s wall ≈ 89 % of one core while decoding nothing and uploading a full
  1080×1920 texture every frame.
- RSS 114.6 MB includes the GL driver, windowing stack and a 1080×1920 RGBA texture (≈7.9 MiB) plus
  eframe overhead.

## Limitations

- The GPU is a 2010 Fermi GT 420. **These fps numbers are not representative** of a modern GPU and
  must not be used as a cross-machine claim. The roadmap already flags this (Q11).
- Headless mode does not measure GPU upload, present, VSync or the compositor; it says so on stdout.
- Window mode is VSync-capped, so it cannot report the true render cost above 60 fps.

## Conclusion

egui 0.38 presents a full-bleed 1080×1920 textured stage plus the required overlays at ~60 fps with
low CPU-side cost on this host. The renderer choice (egui/eframe + glow) is **confirmed for Phase 1**
with the caveat that the GPU is not representative and frame production must stay off the UI thread.

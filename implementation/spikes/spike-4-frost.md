# Spike 4 — Frosted-backdrop cost

**Roadmap item:** frost passes over a video frame; cost per panel.
**Crate:** `spikes/spike-frost`
**Date:** 2026-12-14/15
**Host:** Windows, `x86_64-pc-windows-gnu`, rustc 1.100.1, Intel64 Family 6 Model 58.

## Verdict

```
spike=frost verdict=PASS
exit=0
```

**PASS for the design geometry.** The single 1080×600 panel the design actually uses costs
8.29 ms mean (9.04 ms p95), inside the 16.6 ms 60 Hz CPU budget. The 8-panel sweep leaves the
budget; that is recorded as a scaling limit, not hidden.

## Command

```sh
cargo run --release -p spike-frost
```

Frame 1080×1920, 4× downsample, separable 3-pass box blur radius 8, 20 runs per case,
one full-resolution pass radius 32 for comparison.

## Design geometry (the case the UI needs)

```
design panel=1080x600 total_mean_ms=8.29 total_p95_ms=9.04 within_16_6ms=true
  buffers_kib=3005.9 output_checksum=11525599244252472736 reference_max_diff=0
  luma_variance_before=544.2 after=507.1 retained_pct=93.2 mean_abs_delta=4.80
```

- Bit-exact against a naive clamped box blur (`reference_max_diff=0`).
- Retains 93.2 % of luma variance; mean absolute luma shift 4.80 — the frost is a blur, not a wash-out.
- 3.0 MiB of working buffers (two low-res planes, a scratch plane and the upsampled output).
- 8.29 ms mean leaves ~8.3 ms of the 16.6 ms frame for everything else on this CPU.

## Scaling sweep (540×300 panels, 2-column grid)

| Panels | Total mean | Total p95 | Per-panel mean | Within 16.6 ms |
|---:|---:|---:|---:|:--:|
| 1 | 2.13 ms | 2.76 ms | 2.13 ms | yes |
| 2 | 4.19 ms | 4.78 ms | 2.09 ms | yes |
| 4 | 8.33 ms | 8.96 ms | 2.08 ms | yes |
| 8 | 16.69 ms | 17.05 ms | 2.09 ms | **no** (marginally over) |

Cost scales linearly at ≈2.09 ms per 540×300 panel. The largest fit on this host is **4 panels**;
8 panels sit 0.09 ms over the budget and would be the first thing to move to a GPU shader.

Full-resolution comparison on the design panel:

```
full_res_one_pass_mean_ms=52.67 radius=32 (1080x600)
```

One full-resolution pass costs 52.67 ms — about the whole frame budget three times over — which is
why the design downsamples 4× and blurs in the low-resolution domain.

## Limitations

- **CPU only.** No GPU upload, shader execution or present is measured. A real frost shader would be
  compared against these CPU numbers in Phase 1.
- The synthetic frame is not a decoded video frame; its gradient+noise content is representative for
  a box blur but not a substitute for a real GOP.
- The 8-panel case is a stress sweep, not a product requirement.

## Conclusion

The frosted panel is viable as a CPU pass at the design geometry on this host. Keep the panel count
to one; if Phase 1 needs more than four simultaneous frosted surfaces, move the blur to a GPU shader.

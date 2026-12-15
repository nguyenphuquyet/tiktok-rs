# Spike 3 — Pager state machine, input burst and CPU cost

**Roadmap item:** wheel/trackpad → snap; measure perceived latency.
**Crate:** `spikes/spike-pager`
**Date:** 2026-12-14/15
**Host:** Windows, `x86_64-pc-windows-gnu`, rustc 1.100.1.

## Verdict

```
spike=pager verdict=PASS
exit=0
```

**PASS for the mechanical prototype.** The *perceived-latency* half of the roadmap item requires a
display and a human; it is **not measured** and is called out as BLOCKED-for-that-metric below. No
number in this report is a perceived-latency claim.

## Command

```sh
cargo run --release -p spike-pager
```

## Results (release)

```
spike=pager frames_to_settle=93 settle_ms=775.0 per_step_us=0.0070 cooldown_ms=90
  loading_gate accepted_while_loading=0 frames_during_load=93 frames_after_load=93
  long_run steps=100000 accepted_notches=417 target_range=0..20 max_abs_position_or_target=20.000 finite=true
  settle_frames_by_notches="1:93,2:101,4:108,8:115"
  not measured: perceived latency (needs a display and a person)
  not measured: trackpad pixel deltas (wheel notches are simulated)
```

The spring is integrated at 120 Hz (`dt = 1/120`). `per_step_us` is measured with
`std::hint::black_box` on the accumulated position; without it the release optimizer deletes the
whole loop (that earlier run reported `0.0000` and is discarded).

## What the numbers say

| Check | Result |
|---|---|
| One notch targets exactly one item | yes (`target = 1`) |
| Double-advance inside the 90 ms cooldown | rejected |
| Notches during a load | 0 accepted, target unchanged |
| Notch after `complete_load` | advances to item 2 |
| Scroll before item 0 | clamped, no movement |
| 100,000-step long run | 417 accepted notches, target range 0..20, finite |
| CPU per 120 Hz step | 0.0070 µs (≈7 ns) |

## Finding: the snap is correct but slow to formally settle

`frames_to_settle = 93` at 120 Hz = **775 ms** to reach the tight epsilon
(`|target − position| < 0.0005`, `|velocity| < 0.005`). At 1080×1920 that epsilon is ≈1 px, so the
feed does become pixel-exact in 775 ms. For a TikTok-style snap this is likely **too slow**; a
stiffer spring or a higher damping ratio should land it in ~250–350 ms. This is a tuning finding for
Phase 1, not a correctness failure: every transition is one-item, bounded and finite.

The settle cost grows only mildly with distance (93 → 115 frames for 1 → 8 notches), which is the
desired behaviour for a critically/lightly damped spring.

## Not measured (honest gaps)

- **Perceived latency**: needs a human watching a presented frame under a real input device. The
  windowed egui spike shows a display exists, but measuring felt latency is a Phase 1 usability task.
- **Trackpad pixel deltas**: the prototype feeds whole notches. Real trackpad deltas need a
  normalisation policy and a live device.

## Conclusion

The state machine is safe under bursts, respects bounds, never double-advances and costs ~7 ns per
step. The spring constants should be retuned before shipping; the structure is sound.

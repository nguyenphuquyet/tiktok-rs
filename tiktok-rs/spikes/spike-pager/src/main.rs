//! Spike 3: the pager state machine, repeated input and loading-state stability.
//!
//! This is a **headless** prototype. It measures the snap spring, the
//! double-advance guard, the loading gate and the CPU cost per 120 Hz step. It
//! does not measure perceived latency: that needs a display and a person, and
//! the host GPU is not representative.
//!
//! The state machine is deliberately small: a notch targets exactly one item;
//! input is ignored for a cooldown window and while the target item is loading;
//! the target is clamped to the feed; and the spring settles on the target.

use std::process::ExitCode;
use std::time::Instant;

const DT: f32 = 1.0 / 120.0;
const STIFFNESS: f32 = 180.0;
const DAMPING: f32 = 26.0;
const EVENT_COOLDOWN_MS: f64 = 90.0;
const MAX_STEPS: u32 = 1_200;

struct Pager {
    position: f32,
    velocity: f32,
    target: f32,
    max_index: usize,
    last_event_ms: f64,
    loading: bool,
}

impl Pager {
    fn new(max_index: usize) -> Self {
        Self {
            position: 0.0,
            velocity: 0.0,
            target: 0.0,
            max_index,
            last_event_ms: f64::NEG_INFINITY,
            loading: false,
        }
    }

    /// One wheel notch, in either direction. Returns whether the target moved.
    ///
    /// A moved target starts a load. Further notches are ignored until
    /// [`Self::complete_load`] is called, so a burst of wheel events cannot
    /// skip unseen items or start several fetches for one snap.
    fn wheel(&mut self, delta: f32, now_ms: f64) -> bool {
        if self.loading || delta == 0.0 || now_ms - self.last_event_ms < EVENT_COOLDOWN_MS {
            return false;
        }
        let direction = if delta > 0.0 { 1 } else { -1 };
        let next = (self.target.round() as i32 + direction).clamp(0, self.max_index as i32);
        if next as f32 == self.target {
            self.last_event_ms = now_ms;
            return false;
        }
        self.target = next as f32;
        self.last_event_ms = now_ms;
        self.loading = true;
        true
    }

    fn complete_load(&mut self) {
        self.loading = false;
    }

    fn step(&mut self) {
        let force = STIFFNESS * (self.target - self.position) - DAMPING * self.velocity;
        self.velocity += force * DT;
        self.position += self.velocity * DT;
        if (self.target - self.position).abs() < 0.0005 && self.velocity.abs() < 0.005 {
            self.position = self.target;
            self.velocity = 0.0;
        }
    }

    fn settled(&self) -> bool {
        self.position == self.target && self.velocity == 0.0
    }
}

fn main() -> ExitCode {
    let mut failures = Vec::new();

    // Snap: one notch moves exactly one item and settles quickly.
    let mut pager = Pager::new(10);
    let moved = pager.wheel(120.0, 0.0);
    let frames = settle(&mut pager);
    if !moved || pager.target != 1.0 {
        failures.push(format!("one notch did not target item 1: {}", pager.target));
    }
    if !pager.settled() {
        failures.push("pager never settled".to_owned());
    }
    if !pager.loading {
        failures.push("a moved target did not enter the loading state".to_owned());
    }
    let settle_ms = frames as f32 * DT * 1000.0;

    // Double-advance guard inside the cooldown.
    let mut guard = Pager::new(10);
    let first = guard.wheel(120.0, 0.0);
    let second = guard.wheel(120.0, 16.0);
    if !first || second || guard.target != 1.0 {
        failures.push(format!(
            "double-advance guard failed: first={first} second={second} target={}",
            guard.target
        ));
    }

    // Loading gate: a burst during loading cannot move the target or refetch.
    let mut loading = Pager::new(10);
    loading.wheel(120.0, 0.0);
    let mut accepted_during_load = 0_u32;
    for index in 0..12 {
        if loading.wheel(120.0, 100.0 + f64::from(index) * 16.0) {
            accepted_during_load += 1;
        }
    }
    let frames_while_loading = settle(&mut loading);
    if accepted_during_load != 0 {
        failures.push(format!(
            "{accepted_during_load} notches were accepted while loading"
        ));
    }
    if loading.target != 1.0 || loading.position != 1.0 {
        failures.push(format!(
            "loading changed the target/position: target={} position={}",
            loading.target, loading.position
        ));
    }
    if !loading.loading {
        failures.push("loading state was cleared without a completion".to_owned());
    }

    // Once the item is ready, the next notch after the cooldown advances.
    loading.complete_load();
    let third = loading.wheel(120.0, 1_000.0);
    if !third || loading.target != 2.0 {
        failures.push("a notch after loading completion did not advance".to_owned());
    }
    let frames_after_load = settle(&mut loading);

    // Bounds: the first item cannot be scrolled past either end.
    let mut bounds = Pager::new(1);
    bounds.wheel(-120.0, 0.0);
    if bounds.target != 0.0 {
        failures.push("pager scrolled before the first item".to_owned());
    }
    bounds.complete_load();
    bounds.wheel(-120.0, 1_000.0);
    if bounds.target != 0.0 {
        failures.push("pager scrolled before the first item after loading".to_owned());
    }

    // Repeated input over a long run: every accepted notch must change the
    // target by exactly one, stay in bounds, and never produce NaN.
    let mut long = Pager::new(20);
    let mut accepted = 0_u32;
    let mut max_error = 0.0_f32;
    let mut max_target_seen = 0_i32;
    let mut min_target_seen = 0_i32;
    let mut finite = true;
    for step in 0..100_000_u32 {
        let now_ms = f64::from(step) * f64::from(DT) * 1000.0;
        if step % 240 == 0 {
            // Ramp to the end of the feed and back: 20 notches up, then 20 down.
            let phase = (step / 240) % 40;
            let direction = if phase < 20 { 120.0 } else { -120.0 };
            let before = long.target;
            if long.wheel(direction, now_ms) {
                accepted += 1;
                let delta = (long.target - before).abs();
                if (delta - 1.0).abs() > f32::EPSILON {
                    failures.push(format!("accepted notch moved target by {delta}"));
                }
            }
        }
        if step % 240 == 30 {
            long.complete_load();
        }
        long.step();
        finite &= long.position.is_finite() && long.velocity.is_finite();
        max_error = max_error.max(long.position.abs().max(long.target.abs()));
        max_target_seen = max_target_seen.max(long.target as i32);
        min_target_seen = min_target_seen.min(long.target as i32);
        if long.position < -0.05 || long.position > 20.05 {
            failures.push(format!("position escaped bounds: {}", long.position));
            break;
        }
    }
    long.complete_load();
    if !finite {
        failures.push("long run produced a non-finite position/velocity".to_owned());
    }
    if max_target_seen != 20 || min_target_seen != 0 {
        failures.push(format!(
            "long run did not visit both ends: min={min_target_seen} max={max_target_seen}"
        ));
    }

    // Microbenchmark: 100,000 steps of the spring. `black_box` keeps the
    // optimizer from deleting the loop when the result is otherwise unused.
    let mut bench = Pager::new(1_000);
    bench.wheel(120.0, 0.0);
    let mut sink = 0.0_f32;
    let started = Instant::now();
    for step in 0..100_000_u32 {
        if step % 240 == 0 {
            bench.complete_load();
            bench.wheel(
                if step % 480 == 0 { 120.0 } else { -120.0 },
                f64::from(step) * f64::from(DT) * 1000.0,
            );
        }
        bench.step();
        sink += bench.position;
    }
    let elapsed = started.elapsed();
    std::hint::black_box(sink);
    let per_step_us = elapsed.as_secs_f64() * 1_000_000.0 / 100_000.0;

    // Settle cost for several target distances.
    let mut settle_costs = Vec::new();
    for notches in [1_usize, 2, 4, 8] {
        let mut pager = Pager::new(16);
        let mut now = 0.0_f64;
        for _ in 0..notches {
            pager.wheel(120.0, now);
            pager.complete_load();
            now += EVENT_COOLDOWN_MS;
        }
        let frames = settle(&mut pager);
        settle_costs.push((notches, frames));
    }

    println!(
        "spike=pager frames_to_settle={frames} settle_ms={settle_ms:.1} per_step_us={per_step_us:.4} cooldown_ms={EVENT_COOLDOWN_MS}"
    );
    println!(
        "  loading_gate accepted_while_loading={accepted_during_load} frames_during_load={frames_while_loading} frames_after_load={frames_after_load}"
    );
    println!(
        "  long_run steps=100000 accepted_notches={accepted} target_range={min_target_seen}..{max_target_seen} max_abs_position_or_target={max_error:.3} finite={finite}"
    );
    println!(
        "  settle_frames_by_notches={:?}",
        settle_costs
            .iter()
            .map(|(notches, frames)| format!("{notches}:{frames}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    println!("  not measured: perceived latency (needs a display and a person)");
    println!("  not measured: trackpad pixel deltas (wheel notches are simulated)");

    failures.retain(|failure| !failure.is_empty());
    if failures.is_empty() && per_step_us < 1_000.0 {
        println!("spike=pager verdict=PASS");
        ExitCode::SUCCESS
    } else {
        if per_step_us >= 1_000.0 {
            eprintln!("  FAIL: one pager step costs {per_step_us:.3} us");
        }
        for failure in &failures {
            eprintln!("  FAIL: {failure}");
        }
        println!("spike=pager verdict=FAIL");
        ExitCode::FAILURE
    }
}

fn settle(pager: &mut Pager) -> u32 {
    let mut frames = 0_u32;
    while !pager.settled() && frames < MAX_STEPS {
        pager.step();
        frames += 1;
    }
    frames
}

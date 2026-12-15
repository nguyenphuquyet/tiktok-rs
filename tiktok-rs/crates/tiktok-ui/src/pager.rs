//! The vertical feed pager.
//!
//! Spike 3 measured the old spring settling in **775 ms** (93 frames at 120 Hz)
//! because it used a soft, under-damped spring and a very tight settle
//! threshold (0.0005 items). The visual direction asks for a **280 ms** snap.
//!
//! Phase 1 retunes the spring to critical damping at ω = 28 rad/s
//! (`stiffness = 784`, `damping = 56`) and uses a perceptual settle tolerance:
//! 1 % of one item and 0.05 items/s of velocity. That lands the snap at roughly
//! 280 ms without the overshoot that made the old pager feel mushy.
//!
//! Input rules are unchanged from the spike: one wheel notch targets exactly one
//! item, a short cooldown suppresses the duplicate events Windows sends for one
//! notch, trackpad deltas accumulate instead of skipping items, and the target
//! is clamped to the feed.

use std::f32::consts::TAU;

/// The design target from `UI_VISUAL_DIRECTION.md` (Feed snap, 280 ms).
pub const SNAP_TARGET_MS: f32 = 280.0;

/// 1 % of one item. Below this the user cannot see the difference.
pub const SETTLE_DISTANCE: f32 = 0.01;
/// 0.05 items/s.
pub const SETTLE_VELOCITY: f32 = 0.05;
/// Simulated at 240 Hz internally; the UI may run at any frame rate.
const SUBSTEP_SECONDS: f32 = 1.0 / 240.0;
const MAX_SUBSTEPS: usize = 16;

/// Spring and input parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PagerConfig {
    pub stiffness: f32,
    pub damping: f32,
    pub cooldown_ms: f64,
    /// Points of wheel/trackpad travel that mean one item.
    pub wheel_threshold: f32,
    /// After this much idle time the accumulator is dropped.
    pub wheel_idle_ms: f64,
}

impl PagerConfig {
    pub const fn new() -> Self {
        Self {
            // Critical damping: c = 2 * sqrt(k) = 2 * 28.
            stiffness: 784.0,
            damping: 56.0,
            cooldown_ms: 48.0,
            wheel_threshold: 36.0,
            wheel_idle_ms: 180.0,
        }
    }

    /// The natural frequency implied by the stiffness.
    pub fn omega(&self) -> f32 {
        self.stiffness.max(0.0).sqrt()
    }
}

impl Default for PagerConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// A one-dimensional snap pager over feed items.
#[derive(Debug, Clone)]
pub struct Pager {
    position: f32,
    velocity: f32,
    target: f32,
    max_index: usize,
    last_event_ms: f64,
    accumulator: f32,
    last_wheel_ms: f64,
    reduced_motion: bool,
    config: PagerConfig,
}

impl Pager {
    pub fn new(max_index: usize) -> Self {
        Self::with_config(max_index, PagerConfig::new())
    }

    pub fn with_config(max_index: usize, config: PagerConfig) -> Self {
        Self {
            position: 0.0,
            velocity: 0.0,
            target: 0.0,
            max_index,
            last_event_ms: f64::NEG_INFINITY,
            accumulator: 0.0,
            last_wheel_ms: f64::NEG_INFINITY,
            reduced_motion: false,
            config,
        }
    }

    pub fn config(&self) -> PagerConfig {
        self.config
    }

    pub fn set_max_index(&mut self, max_index: usize) {
        self.max_index = max_index;
        if self.target > max_index as f32 {
            self.target = max_index as f32;
            self.position = self.position.min(self.target);
        }
    }

    pub fn max_index(&self) -> usize {
        self.max_index
    }

    pub fn position(&self) -> f32 {
        self.position
    }

    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    pub fn target(&self) -> usize {
        self.target.round().clamp(0.0, self.max_index as f32) as usize
    }

    pub fn nearest_index(&self) -> usize {
        self.position.round().clamp(0.0, self.max_index as f32) as usize
    }

    pub fn is_settled(&self) -> bool {
        self.position == self.target && self.velocity == 0.0
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.position = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Jump immediately to an item (used by the screenshot/demo flags).
    pub fn jump_to(&mut self, index: usize) {
        self.target = index.min(self.max_index) as f32;
        self.position = self.target;
        self.velocity = 0.0;
        self.accumulator = 0.0;
    }

    /// Move the target by one item in `direction` (`-1` or `1`).
    ///
    /// Returns whether the target changed. A clamped edge is consumed and
    /// returns `false`, but still updates the cooldown so held keys do not spin.
    pub fn advance(&mut self, direction: i32, now_ms: f64) -> bool {
        if direction == 0 {
            return false;
        }
        if now_ms - self.last_event_ms < self.config.cooldown_ms {
            return false;
        }
        let direction = direction.signum();
        let next = (self.target.round() as i32 + direction).clamp(0, self.max_index as i32);
        self.last_event_ms = now_ms;
        if next as f32 == self.target {
            return false;
        }
        self.target = next as f32;
        if self.reduced_motion {
            self.position = self.target;
            self.velocity = 0.0;
        }
        true
    }

    /// Feed a wheel/trackpad delta. Positive means "next item".
    ///
    /// Small trackpad deltas accumulate. A reversal drops the accumulator so a
    /// flick back does not need to cancel the previous direction first.
    pub fn wheel(&mut self, delta: f32, now_ms: f64) -> bool {
        if self.reduced_motion {
            if delta.abs() < 1.0 {
                return false;
            }
            self.accumulator = 0.0;
            return self.advance(delta.signum() as i32, now_ms);
        }

        if now_ms - self.last_wheel_ms > self.config.wheel_idle_ms {
            self.accumulator = 0.0;
        }
        self.last_wheel_ms = now_ms;

        if self.accumulator != 0.0 && delta.signum() != self.accumulator.signum() {
            self.accumulator = 0.0;
        }
        self.accumulator += delta;

        if self.accumulator.abs() < self.config.wheel_threshold {
            return false;
        }

        let direction = self.accumulator.signum() as i32;
        let moved = self.advance(direction, now_ms);
        if moved {
            self.accumulator -= direction as f32 * self.config.wheel_threshold;
        } else {
            // Do not queue a burst that fires the moment the cooldown ends.
            self.accumulator = 0.0;
        }
        moved
    }

    /// Integrate the spring. `dt_seconds` is clamped so a paused window cannot
    /// fling the pager when it resumes.
    pub fn step(&mut self, dt_seconds: f32) {
        if self.reduced_motion {
            self.position = self.target;
            self.velocity = 0.0;
            return;
        }
        let dt = dt_seconds.clamp(0.0, 0.05);
        if dt <= 0.0 {
            return;
        }
        let substeps = ((dt / SUBSTEP_SECONDS).ceil() as usize).clamp(1, MAX_SUBSTEPS);
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let force = -self.config.stiffness * (self.position - self.target)
                - self.config.damping * self.velocity;
            self.velocity += force * h;
            self.position += self.velocity * h;
            if (self.position - self.target).abs() < SETTLE_DISTANCE
                && self.velocity.abs() < SETTLE_VELOCITY
            {
                self.position = self.target;
                self.velocity = 0.0;
                break;
            }
        }
    }

    /// Fractional progress between the two nearest items, for the stage offset.
    pub fn stage_offset(&self) -> f32 {
        self.position
    }

    /// The damped period, for the status bar and the report.
    pub fn damped_period_ms(&self) -> f32 {
        let omega = self.config.omega();
        if omega <= 0.0 {
            return 0.0;
        }
        TAU / omega * 1000.0
    }
}

impl Default for Pager {
    fn default() -> Self {
        Self::new(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 120.0;

    fn settle_frames(pager: &mut Pager) -> u32 {
        let mut frames = 0;
        while !pager.is_settled() && frames < 2_000 {
            pager.step(FRAME);
            frames += 1;
        }
        frames
    }

    #[test]
    fn one_notch_moves_one_item_and_settles_near_the_retuned_target() {
        let mut pager = Pager::new(10);
        assert!(pager.wheel(36.0, 0.0));
        assert_eq!(pager.target(), 1);
        let frames = settle_frames(&mut pager);
        let ms = frames as f32 * FRAME * 1000.0;
        assert!(pager.is_settled());
        assert_eq!(pager.position(), 1.0);
        assert!(
            (220.0..=360.0).contains(&ms),
            "settle {ms} ms should be close to {SNAP_TARGET_MS} ms"
        );
    }

    #[test]
    fn the_retuned_spring_is_faster_than_the_spike3_result() {
        let mut pager = Pager::new(10);
        pager.wheel(120.0, 0.0);
        let ms = settle_frames(&mut pager) as f32 * FRAME * 1000.0;
        assert!(ms < 400.0, "settle {ms} ms must beat 775 ms");
    }

    #[test]
    fn cooldown_suppresses_the_duplicate_events_for_one_notch() {
        let mut pager = Pager::new(10);
        assert!(pager.wheel(120.0, 0.0));
        assert!(!pager.wheel(120.0, 10.0));
        assert!(!pager.wheel(120.0, 30.0));
        assert_eq!(pager.target(), 1);
        assert!(pager.wheel(120.0, 120.0));
        assert_eq!(pager.target(), 2);
    }

    #[test]
    fn trackpad_deltas_accumulate_and_reverse_cleanly() {
        let mut pager = Pager::new(4);
        pager.jump_to(2);
        assert!(!pager.wheel(10.0, 0.0));
        assert!(!pager.wheel(10.0, 16.0));
        assert!(!pager.wheel(-25.0, 32.0), "reversal clears the accumulator");
        assert!(pager.wheel(-20.0, 48.0), "reversed delta reaches threshold");
        assert_eq!(pager.target(), 1);

        let mut edge = Pager::new(1);
        assert!(!edge.wheel(-120.0, 0.0));
        assert_eq!(edge.target(), 0, "cannot scroll before the first item");

        let mut down = Pager::new(4);
        assert!(!down.wheel(12.0, 0.0));
        assert!(!down.wheel(12.0, 16.0));
        assert!(down.wheel(12.0, 32.0));
        assert_eq!(down.target(), 1);
    }

    #[test]
    fn bounds_are_clamped_and_do_not_accumulate_a_burst() {
        let mut pager = Pager::new(1);
        assert!(!pager.wheel(-120.0, 0.0));
        assert_eq!(pager.target(), 0);
        assert!(pager.wheel(120.0, 100.0));
        assert_eq!(pager.target(), 1);
        assert!(!pager.wheel(120.0, 200.0));
        assert_eq!(pager.target(), 1);
        pager.step(0.5);
        assert_eq!(pager.target(), 1);
        assert!(pager.position() <= 1.0);
    }

    #[test]
    fn reduced_motion_jumps_instantly() {
        let mut pager = Pager::new(4);
        pager.set_reduced_motion(true);
        assert!(pager.wheel(120.0, 0.0));
        assert_eq!(pager.position(), 1.0);
        assert!(pager.is_settled());
        assert!(pager.wheel(120.0, 100.0));
        assert_eq!(pager.position(), 2.0);
    }

    #[test]
    fn long_runs_stay_finite_and_in_bounds() {
        let mut pager = Pager::new(20);
        let mut now = 0.0_f64;
        for step in 0..20_000 {
            if step % 120 == 0 {
                let direction = if (step / 120) % 10 < 5 { 1 } else { -1 };
                pager.wheel(direction as f32 * 120.0, now);
            }
            pager.step(FRAME);
            now += f64::from(FRAME) * 1000.0;
            assert!(pager.position().is_finite());
            assert!(pager.velocity().is_finite());
            assert!((-0.5..=20.5).contains(&pager.position()));
        }
        pager.step(1.0);
        assert!(pager.position() <= 20.0);
    }

    #[test]
    fn jump_to_is_clamped_and_settled() {
        let mut pager = Pager::new(2);
        pager.jump_to(99);
        assert_eq!(pager.target(), 2);
        assert_eq!(pager.position(), 2.0);
        assert!(pager.is_settled());
        pager.set_max_index(1);
        assert_eq!(pager.target(), 1);
        assert!(pager.position() <= 1.0);
    }
}

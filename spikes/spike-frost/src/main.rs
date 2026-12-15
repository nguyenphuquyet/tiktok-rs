//! Spike 4: frosted-backdrop cost for the design panel and a scaling sweep.
//!
//! `UI_VISUAL_DIRECTION.md` blurs a downsampled copy of the current frame behind
//! a control plate. The design geometry is one 1080x600 panel. This spike
//! measures that case directly, then sweeps 1, 2, 4 and 8 simultaneous 540x300
//! panels to show how the cost scales and where it leaves the 60 Hz budget.
//!
//! Each case runs a separable 3-pass box blur at a 4x downsample. The fast
//! sliding-window blur is checked bit-exact against a naive clamped blur, luma
//! variance retention is reported as a crude quality proxy, and one
//! full-resolution pass is timed for comparison.
//!
//! This is a CPU microbenchmark, not a GPU shader measurement. The host GPU is
//! not representative and no present path is exercised here.
//!
//! Exit codes: 0 = PASS, 1 = FAIL, 2 = BLOCKED.

use std::process::ExitCode;
use std::time::Instant;

const FRAME_W: usize = 1080;
const FRAME_H: usize = 1920;
const FRAME_BUDGET_MS: f64 = 16.6;

const DESIGN_PANEL_W: usize = 1080;
const DESIGN_PANEL_H: usize = 600;

const SWEEP_PANEL_W: usize = 540;
const SWEEP_PANEL_H: usize = 300;
const PANEL_COUNTS: [usize; 4] = [1, 2, 4, 8];

const FACTOR: usize = 4;
const DOWN_RADIUS: usize = 8;
const PASSES: usize = 3;
const RUNS: usize = 20;
const FULL_RADIUS: usize = 32;

fn main() -> ExitCode {
    let frame = synthetic_frame();
    let mut failures = Vec::new();
    let mut deterministic = true;

    println!(
        "spike=frost frame={FRAME_W}x{FRAME_H} design_panel={DESIGN_PANEL_W}x{DESIGN_PANEL_H} sweep_panel={SWEEP_PANEL_W}x{SWEEP_PANEL_H} downsample={FACTOR}x radius={DOWN_RADIUS} passes={PASSES} runs={RUNS} budget_ms={FRAME_BUDGET_MS}"
    );

    // --- the actual design geometry -------------------------------------
    let design = measure_case(
        &frame,
        DESIGN_PANEL_W,
        DESIGN_PANEL_H,
        1,
        "design",
        &mut failures,
    );
    deterministic &= design.deterministic;
    let design_within = design.total_mean <= FRAME_BUDGET_MS;

    // --- scaling sweep ---------------------------------------------------
    let mut within = Vec::new();
    let mut over = Vec::new();
    let mut max_sweep_mean = 0.0_f64;
    for &panel_count in &PANEL_COUNTS {
        let case = measure_case(
            &frame,
            SWEEP_PANEL_W,
            SWEEP_PANEL_H,
            panel_count,
            &format!("panels={panel_count}"),
            &mut failures,
        );
        deterministic &= case.deterministic;
        max_sweep_mean = max_sweep_mean.max(case.total_mean);
        if case.total_mean <= FRAME_BUDGET_MS {
            within.push(panel_count);
        } else {
            over.push(panel_count);
        }
        println!(
            "  panels={panel_count} total_mean_ms={:.2} total_p95_ms={:.2} per_panel_mean_ms={:.2} per_panel_p95_ms={:.2} within_16_6ms={}",
            case.total_mean,
            case.total_p95,
            case.total_mean / panel_count as f64,
            case.total_p95 / panel_count as f64,
            case.total_mean <= FRAME_BUDGET_MS
        );
        println!(
            "    buffers_per_panel_kib={:.1} buffers_total_kib={:.1} output_checksum={} reference_max_diff={}",
            case.buffers_per_panel as f64 / 1024.0,
            (case.buffers_per_panel * panel_count) as f64 / 1024.0,
            case.checksum,
            case.reference_diff
        );
        println!(
            "    luma_variance_before={:.1} after={:.1} retained_pct={:.1} mean_abs_delta={:.2}",
            case.variance_before, case.variance_after, case.retained_pct, case.mean_abs_delta
        );
    }

    // --- full-resolution comparison, on the design panel -----------------
    let full_src = crop(
        &frame,
        FRAME_W,
        0,
        FRAME_H - DESIGN_PANEL_H,
        DESIGN_PANEL_W,
        DESIGN_PANEL_H,
    );
    let mut full_tmp = vec![0_u8; full_src.len()];
    let mut full_out = vec![0_u8; full_src.len()];
    let mut full_ms = Vec::with_capacity(10);
    for _ in 0..10 {
        let started = Instant::now();
        box_blur(
            &full_src,
            &mut full_tmp,
            &mut full_out,
            DESIGN_PANEL_W,
            DESIGN_PANEL_H,
            FULL_RADIUS,
        );
        full_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    println!(
        "  full_res_one_pass_mean_ms={:.2} radius={FULL_RADIUS} ({DESIGN_PANEL_W}x{DESIGN_PANEL_H})",
        mean(&full_ms)
    );

    println!(
        "  design_within_16_6ms={design_within} sweep_within={within:?} sweep_over={over:?} max_sweep_mean_ms={max_sweep_mean:.2}"
    );
    println!("  cpu_only=true gpu_upload_and_present=false deterministic={deterministic}");

    if failures.is_empty() && deterministic && design_within {
        println!("spike=frost verdict=PASS");
        ExitCode::SUCCESS
    } else {
        for failure in &failures {
            eprintln!("  FAIL: {failure}");
        }
        if !design_within {
            eprintln!(
                "  FAIL: the {DESIGN_PANEL_W}x{DESIGN_PANEL_H} design panel costs {:.2} ms, over the {FRAME_BUDGET_MS:.2} ms CPU budget",
                design.total_mean
            );
        }
        println!("spike=frost verdict=FAIL");
        ExitCode::FAILURE
    }
}

struct CaseResult {
    total_mean: f64,
    total_p95: f64,
    buffers_per_panel: usize,
    checksum: u64,
    reference_diff: u8,
    variance_before: f64,
    variance_after: f64,
    retained_pct: f64,
    mean_abs_delta: f64,
    deterministic: bool,
}

fn measure_case(
    frame: &[u8],
    panel_w: usize,
    panel_h: usize,
    panel_count: usize,
    label: &str,
    failures: &mut Vec<String>,
) -> CaseResult {
    let layout = layout(panel_count, panel_w, panel_h);
    let mut buffers: Vec<PanelBuffers> = (0..panel_count)
        .map(|_| PanelBuffers::new(panel_w, panel_h))
        .collect();

    let mut frame_ms = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let started = Instant::now();
        for (index, buffer) in buffers.iter_mut().enumerate() {
            let (x, y) = layout[index];
            downsample_blur_upsample(
                frame,
                FRAME_W,
                x,
                y,
                panel_w,
                panel_h,
                buffer.low_a.as_mut_slice(),
                buffer.scratch.as_mut_slice(),
                buffer.low_b.as_mut_slice(),
                buffer.out.as_mut_slice(),
            );
        }
        frame_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }

    let total_mean = mean(&frame_ms);
    let total_p95 = percentile(&frame_ms, 95);
    let buffers_per_panel = buffers[0].bytes();
    let checksum: u64 = buffers.iter().map(|buffer| checksum(&buffer.out)).sum();

    let (variance_before, variance_after, mean_abs_delta) = quality(
        frame,
        FRAME_W,
        layout[0].0,
        layout[0].1,
        panel_w,
        panel_h,
        &buffers[0].out,
    );
    let retained_pct = if variance_before > 0.0 {
        variance_after / variance_before * 100.0
    } else {
        0.0
    };

    let reference_diff = reference_difference(
        frame,
        FRAME_W,
        layout[0].0,
        layout[0].1,
        panel_w,
        panel_h,
        buffers[0].low_b.as_slice(),
    );
    if reference_diff != 0 {
        failures.push(format!(
            "[{label}] fast blur differs from the naive reference by {reference_diff}"
        ));
    }

    // Determinism: run the first panel again and compare bytes.
    let mut repeat = PanelBuffers::new(panel_w, panel_h);
    downsample_blur_upsample(
        frame,
        FRAME_W,
        layout[0].0,
        layout[0].1,
        panel_w,
        panel_h,
        repeat.low_a.as_mut_slice(),
        repeat.scratch.as_mut_slice(),
        repeat.low_b.as_mut_slice(),
        repeat.out.as_mut_slice(),
    );
    let deterministic = repeat.out == buffers[0].out;
    if !deterministic {
        failures.push(format!("[{label}] output is not deterministic"));
    }

    if label == "design" {
        println!(
            "  design panel={panel_w}x{panel_h} total_mean_ms={total_mean:.2} total_p95_ms={total_p95:.2} within_16_6ms={}",
            total_mean <= FRAME_BUDGET_MS
        );
        println!(
            "    buffers_kib={:.1} output_checksum={checksum} reference_max_diff={reference_diff}",
            buffers_per_panel as f64 / 1024.0
        );
        println!(
            "    luma_variance_before={variance_before:.1} after={variance_after:.1} retained_pct={retained_pct:.1} mean_abs_delta={mean_abs_delta:.2}"
        );
    }

    CaseResult {
        total_mean,
        total_p95,
        buffers_per_panel,
        checksum,
        reference_diff,
        variance_before,
        variance_after,
        retained_pct,
        mean_abs_delta,
        deterministic,
    }
}

struct PanelBuffers {
    low_a: Vec<u8>,
    low_b: Vec<u8>,
    scratch: Vec<u8>,
    out: Vec<u8>,
}

impl PanelBuffers {
    fn new(panel_w: usize, panel_h: usize) -> Self {
        let low_len = (panel_w / FACTOR) * (panel_h / FACTOR) * 4;
        Self {
            low_a: vec![0_u8; low_len],
            low_b: vec![0_u8; low_len],
            scratch: vec![0_u8; low_len],
            out: vec![0_u8; panel_w * panel_h * 4],
        }
    }

    fn bytes(&self) -> usize {
        self.low_a.len() + self.low_b.len() + self.scratch.len() + self.out.len()
    }
}

/// Panel origins (x, y) for a 2-column grid, bottom-aligned in the frame.
fn layout(panel_count: usize, panel_w: usize, panel_h: usize) -> Vec<(usize, usize)> {
    let rows = panel_count.div_ceil(2);
    let top = FRAME_H - rows * panel_h;
    (0..panel_count)
        .map(|index| {
            let col = index % 2;
            let row = index / 2;
            (col * panel_w, top + row * panel_h)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn downsample_blur_upsample(
    frame: &[u8],
    frame_w: usize,
    x0: usize,
    y0: usize,
    panel_w: usize,
    panel_h: usize,
    low_a: &mut [u8],
    scratch: &mut [u8],
    low_b: &mut [u8],
    out: &mut [u8],
) {
    let low_w = panel_w / FACTOR;
    let low_h = panel_h / FACTOR;

    let count = (FACTOR * FACTOR) as u32;
    for y in 0..low_h {
        for x in 0..low_w {
            let mut acc = [0_u32; 4];
            for dy in 0..FACTOR {
                for dx in 0..FACTOR {
                    let index = ((y0 + y * FACTOR + dy) * frame_w + (x0 + x * FACTOR + dx)) * 4;
                    for channel in 0..4 {
                        acc[channel] += u32::from(frame[index + channel]);
                    }
                }
            }
            let index = (y * low_w + x) * 4;
            for channel in 0..4 {
                low_a[index + channel] = (acc[channel] / count) as u8;
            }
        }
    }

    let mut a_is_src = true;
    for _ in 0..PASSES {
        if a_is_src {
            box_blur(low_a, scratch, low_b, low_w, low_h, DOWN_RADIUS);
        } else {
            box_blur(low_b, scratch, low_a, low_w, low_h, DOWN_RADIUS);
        }
        a_is_src = !a_is_src;
    }
    let blurred = if a_is_src { low_a } else { low_b };

    for y in 0..panel_h {
        let sy = (y / FACTOR).min(low_h - 1);
        for x in 0..panel_w {
            let sx = (x / FACTOR).min(low_w - 1);
            let from = (sy * low_w + sx) * 4;
            let to = (y * panel_w + x) * 4;
            out[to..to + 4].copy_from_slice(&blurred[from..from + 4]);
        }
    }
}

fn synthetic_frame() -> Vec<u8> {
    let mut frame = vec![0_u8; FRAME_W * FRAME_H * 4];
    let mut seed = 0x1234_5678_u32;
    for y in 0..FRAME_H {
        for x in 0..FRAME_W {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let index = (y * FRAME_W + x) * 4;
            frame[index] = (x * 255 / FRAME_W) as u8;
            frame[index + 1] = (y * 255 / FRAME_H) as u8;
            frame[index + 2] = (seed >> 24) as u8;
            frame[index + 3] = 255;
        }
    }
    frame
}

fn crop(src: &[u8], width: usize, x0: usize, y0: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let start = ((y0 + y) * width + x0) * 4;
        out.extend_from_slice(&src[start..start + w * 4]);
    }
    out
}

/// Separable box blur with clamped edges. One call does horizontal then vertical.
fn box_blur(
    src: &[u8],
    tmp: &mut [u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
) {
    let window = (2 * radius + 1) as u32;
    let radius = radius as isize;

    for y in 0..height {
        let row = y * width * 4;
        for channel in 0..4 {
            let mut sum = 0_u32;
            for offset in -radius..=radius {
                let x = clamp(offset, width);
                sum += u32::from(src[row + x * 4 + channel]);
            }
            for x in 0..width {
                tmp[row + x * 4 + channel] = (sum / window) as u8;
                let add = clamp(x as isize + radius + 1, width);
                let sub = clamp(x as isize - radius, width);
                sum += u32::from(src[row + add * 4 + channel]);
                sum -= u32::from(src[row + sub * 4 + channel]);
            }
        }
    }

    for x in 0..width {
        for channel in 0..4 {
            let mut sum = 0_u32;
            for offset in -radius..=radius {
                let y = clamp(offset, height);
                sum += u32::from(tmp[(y * width + x) * 4 + channel]);
            }
            for y in 0..height {
                dst[(y * width + x) * 4 + channel] = (sum / window) as u8;
                let add = clamp(y as isize + radius + 1, height);
                let sub = clamp(y as isize - radius, height);
                sum += u32::from(tmp[(add * width + x) * 4 + channel]);
                sum -= u32::from(tmp[(sub * width + x) * 4 + channel]);
            }
        }
    }
}

/// Naive clamped box blur used only to validate the sliding-window version.
fn box_blur_naive(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: isize) {
    let mut tmp = vec![0_u8; src.len()];
    for y in 0..height {
        for x in 0..width {
            for channel in 0..4 {
                let mut sum = 0_u32;
                for offset in -radius..=radius {
                    let sx = clamp(x as isize + offset, width);
                    sum += u32::from(src[(y * width + sx) * 4 + channel]);
                }
                tmp[(y * width + x) * 4 + channel] = (sum / (2 * radius as u32 + 1)) as u8;
            }
        }
    }
    for y in 0..height {
        for x in 0..width {
            for channel in 0..4 {
                let mut sum = 0_u32;
                for offset in -radius..=radius {
                    let sy = clamp(y as isize + offset, height);
                    sum += u32::from(tmp[(sy * width + x) * 4 + channel]);
                }
                dst[(y * width + x) * 4 + channel] = (sum / (2 * radius as u32 + 1)) as u8;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn reference_difference(
    frame: &[u8],
    frame_w: usize,
    x0: usize,
    y0: usize,
    panel_w: usize,
    panel_h: usize,
    fast_low: &[u8],
) -> u8 {
    let low_w = panel_w / FACTOR;
    let low_h = panel_h / FACTOR;
    let mut naive_low = vec![0_u8; low_w * low_h * 4];
    let count = (FACTOR * FACTOR) as u32;
    for y in 0..low_h {
        for x in 0..low_w {
            let mut acc = [0_u32; 4];
            for dy in 0..FACTOR {
                for dx in 0..FACTOR {
                    let index = ((y0 + y * FACTOR + dy) * frame_w + (x0 + x * FACTOR + dx)) * 4;
                    for channel in 0..4 {
                        acc[channel] += u32::from(frame[index + channel]);
                    }
                }
            }
            let index = (y * low_w + x) * 4;
            for channel in 0..4 {
                naive_low[index + channel] = (acc[channel] / count) as u8;
            }
        }
    }

    let mut a = vec![0_u8; low_w * low_h * 4];
    let mut b = vec![0_u8; low_w * low_h * 4];
    a.copy_from_slice(&naive_low);
    for pass in 0..PASSES {
        if pass % 2 == 0 {
            box_blur_naive(&a, &mut b, low_w, low_h, DOWN_RADIUS as isize);
        } else {
            box_blur_naive(&b, &mut a, low_w, low_h, DOWN_RADIUS as isize);
        }
    }
    let reference = if PASSES.is_multiple_of(2) { &a } else { &b };
    reference
        .iter()
        .zip(fast_low)
        .map(|(left, right)| left.abs_diff(*right))
        .max()
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
fn quality(
    frame: &[u8],
    frame_w: usize,
    x0: usize,
    y0: usize,
    panel_w: usize,
    panel_h: usize,
    out: &[u8],
) -> (f64, f64, f64) {
    let mut before = Vec::with_capacity(panel_w * panel_h);
    let mut after = Vec::with_capacity(panel_w * panel_h);
    for y in 0..panel_h {
        for x in 0..panel_w {
            let source = ((y0 + y) * frame_w + (x0 + x)) * 4;
            let target = (y * panel_w + x) * 4;
            before.push(luma(&frame[source..source + 3]));
            after.push(luma(&out[target..target + 3]));
        }
    }
    let delta = before
        .iter()
        .zip(&after)
        .map(|(left, right)| (left - right).abs())
        .sum::<f64>()
        / before.len() as f64;
    (variance(&before), variance(&after), delta)
}

fn luma(rgb: &[u8]) -> f64 {
    0.2126 * f64::from(rgb[0]) + 0.7152 * f64::from(rgb[1]) + 0.0722 * f64::from(rgb[2])
}

fn variance(values: &[f64]) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64
}

fn clamp(index: isize, length: usize) -> usize {
    index.clamp(0, length as isize - 1) as usize
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0_u64, |accumulator, byte| {
        accumulator.wrapping_mul(31).wrapping_add(u64::from(*byte))
    })
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn percentile(values: &[f64], percent: usize) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() - 1) * percent / 100).min(sorted.len() - 1);
    sorted[index]
}

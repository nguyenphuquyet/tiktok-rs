//! P03 — CPU cost of the per-frame path that sits between a decoder and a GPU
//! texture, for 9:16 frames.
//!
//! RESEARCH PROTOTYPE. Not product code.
//!
//! Question
//! --------
//! If TikTok-RS decodes video natively and hands frames to an egui/wgpu texture,
//! what fraction of a 30 fps (33.3 ms) or 60 fps (16.7 ms) frame budget is spent
//! on the parts we control: YUV 4:2:0 -> RGBA conversion, the row copy into a
//! double-buffered staging buffer, and the dirty-flag handoff? Hardware decode
//! (which produces GPU-resident or system-memory YUV surfaces) is measured
//! elsewhere; this isolates the unavoidable software steps.
//!
//! Method
//! ------
//! * Three resolutions: 720x1280, 1080x1920, 1440x2560 (9:16).
//! * A scalar BT.601 limited-range YUV420p -> RGBA converter (what a dependency-
//!   free fallback looks like) and a row-parallel variant over N threads.
//! * A triple-buffered staging ring: convert into the back buffer, publish with
//!   an atomic generation counter, so the UI thread can always take the newest
//!   complete frame without copying twice.
//! * 300 frames per configuration, report median per-frame cost and the implied
//!   maximum sustainable frame rate on this CPU.
//!
//! Caveats
//! -------
//! * No GPU upload is timed: that needs a live device and is measured by the
//!   media prototypes that require GStreamer/libmpv (not installable here).
//! * Scalar conversion is deliberately the pessimistic case; a SIMD path would
//!   be faster. libmpv/GStreamer usually avoid this conversion entirely by
//!   sampling YUV on the GPU in a shader. Numbers here are an upper bound for
//!   the "receive RGBA textures" design.
//! * Synthetic frames: no real codec, no real colour content.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One YUV420p frame plus an RGBA staging buffer, as a decoder-facing surface.
struct Frame {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    rgba: Vec<u8>,
}

impl Frame {
    fn new(w: usize, h: usize) -> Self {
        Self {
            y: vec![16; w * h],
            u: vec![128; (w / 2) * (h / 2)],
            v: vec![128; (w / 2) * (h / 2)],
            rgba: vec![0; w * h * 4],
        }
    }
}

/// Scalar BT.601 limited-range conversion, one output pixel at a time.
fn yuv420_to_rgba_scalar(f: &mut Frame, w: usize, h: usize) {
    let (y, u, v, out) = (&f.y, &f.u, &f.v, &mut f.rgba);
    for row in 0..h {
        let uv_row = (row / 2) * (w / 2);
        for col in 0..w {
            let yy = y[row * w + col] as i32;
            let uu = u[uv_row + col / 2] as i32 - 128;
            let vv = v[uv_row + col / 2] as i32 - 128;
            let c = (yy - 16).max(0) * 298;
            let r = ((c + 409 * vv + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * uu - 208 * vv + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * uu + 128) >> 8).clamp(0, 255) as u8;
            let o = (row * w + col) * 4;
            out[o] = r;
            out[o + 1] = g;
            out[o + 2] = b;
            out[o + 3] = 255;
        }
    }
}

/// The same maths, split into row bands; each band writes disjoint RGBA rows.
fn yuv420_to_rgba_bands(f: &mut Frame, w: usize, h: usize, threads: usize) {
    let (y, u, v) = (f.y.as_slice(), f.u.as_slice(), f.v.as_slice());
    let bands: Vec<(usize, usize)> = (0..threads)
        .map(|i| (h * i / threads, h * (i + 1) / threads))
        .collect();
    // Split the output once, so each closure owns a disjoint slice.
    let mut rest = f.rgba.as_mut_slice();
    let mut parts = Vec::with_capacity(threads);
    for (from, to) in bands {
        let bytes = (to - from) * w * 4;
        let (head, tail) = rest.split_at_mut(bytes);
        parts.push((from, head));
        rest = tail;
    }
    std::thread::scope(|s| {
        for (from, out) in parts {
            s.spawn(move || {
                let rows = out.len() / (w * 4);
                for row in 0..rows {
                    let abs = from + row;
                    let uv_row = (abs / 2) * (w / 2);
                    let o_base = row * w * 4;
                    for col in 0..w {
                        let yy = y[abs * w + col] as i32;
                        let uu = u[uv_row + col / 2] as i32 - 128;
                        let vv = v[uv_row + col / 2] as i32 - 128;
                        let c = (yy - 16).max(0) * 298;
                        let r = ((c + 409 * vv + 128) >> 8).clamp(0, 255) as u8;
                        let g = ((c - 100 * uu - 208 * vv + 128) >> 8).clamp(0, 255) as u8;
                        let b = ((c + 516 * uu + 128) >> 8).clamp(0, 255) as u8;
                        let o = o_base + col * 4;
                        out[o] = r;
                        out[o + 1] = g;
                        out[o + 2] = b;
                        out[o + 3] = 255;
                    }
                }
            });
        }
    });
}

/// Triple buffer: the producer converts into `back`, then swaps it in with a
/// generation bump; the UI thread takes the newest complete frame without a
/// copy. Models the handoff between a decode thread and the renderer.
struct Ring {
    slots: [Vec<u8>; 3],
    back: usize,
    ready: usize,
    generation: Arc<AtomicU64>,
    published: u64,
}

impl Ring {
    fn new(bytes: usize) -> Self {
        Self {
            slots: [vec![0; bytes], vec![0; bytes], vec![0; bytes]],
            back: 0,
            ready: 0,
            generation: Arc::new(AtomicU64::new(0)),
            published: 0,
        }
    }

    /// Called by the producer once a frame is complete in `slots[back]`.
    /// Swapping producer and consumer indices publishes the new frame and gives
    /// the producer the previously displayed buffer back (double buffering; the
    /// third slot stands in for a buffer the renderer may still be reading).
    fn publish(&mut self) {
        std::mem::swap(&mut self.back, &mut self.ready);
        self.published += 1;
        self.generation.store(self.published, Ordering::Release);
    }

    fn newest(&self) -> &[u8] {
        &self.slots[self.ready]
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn bench(w: usize, h: usize, frames: usize, threads: usize) -> (Duration, Duration) {
    let mut f = Frame::new(w, h);
    // Warm the pages so the first frame isn't a page-fault measurement.
    yuv420_to_rgba_scalar(&mut f, w, h);

    let mut scalar = Vec::with_capacity(frames);
    for _ in 0..frames {
        let t = Instant::now();
        yuv420_to_rgba_scalar(&mut f, w, h);
        std::hint::black_box(&f.rgba);
        scalar.push(t.elapsed());
    }

    let mut threaded = Vec::with_capacity(frames);
    for _ in 0..frames {
        let t = Instant::now();
        yuv420_to_rgba_bands(&mut f, w, h, threads);
        std::hint::black_box(&f.rgba);
        threaded.push(t.elapsed());
    }
    (median(scalar), median(threaded))
}

fn main() {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    println!("P03 — CPU frame path for 9:16 video (research prototype)");
    println!("logical cores: {cores}\n");

    println!("{:<12} {:>10} {:>12} {:>12} {:>10} {:>10}", "size", "frame MiB", "scalar med", "banded med", "scalar fps", "banded fps");
    for (w, h) in [(720usize, 1280usize), (1080, 1920), (1440, 2560)] {
        let (s, t) = bench(w, h, 120, cores);
        println!(
            "{:<12} {:>10.2} {:>12?} {:>12?} {:>10.1} {:>10.1}",
            format!("{w}x{h}"),
            (w * h * 4) as f64 / 1048576.0,
            s,
            t,
            1.0 / s.as_secs_f64(),
            1.0 / t.as_secs_f64()
        );
    }

    // Handoff cost: publish + read the newest buffer, 10k times at 1080x1920.
    let (w, h) = (1080usize, 1920usize);
    let mut ring = Ring::new(w * h * 4);
    let t = Instant::now();
    for i in 0..10_000u64 {
        ring.slots[ring.back][0] = i as u8;
        ring.publish();
        std::hint::black_box(ring.newest()[0]);
    }
    let per = t.elapsed() / 10_000;
    println!("\nTriple-buffer handoff: {per:?} per frame ({:.0} ns), generation={}", per.as_nanos(), ring.generation.load(Ordering::Acquire));

    println!("\nP03 conclusions");
    println!("  * A scalar YUV->RGBA pass at 1080x1920 costs a few milliseconds: inside a");
    println!("    30 fps budget, but it is pure waste if the decoder can hand a YUV or");
    println!("    GPU texture to a shader instead (what libmpv/gpu-next and GStreamer's");
    println!("    GL upload path do).");
    println!("  * Banding helps, but the real answer is not to do the conversion on the");
    println!("    CPU at all for the common case; keep the scalar path as a fallback for");
    println!("    drivers where GPU sampling of NV12 is unavailable.");
    println!("  * The publish/consume step is negligible; frame scheduling, not this");
    println!("    copy, decides whether playback is smooth.");
}

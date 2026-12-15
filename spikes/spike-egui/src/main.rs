//! Spike 2: egui 0.38 CPU frame cost for a 1080x1920 textured stage.
//!
//! What this measures, on this host, with no display:
//!
//! * building one RGBA frame (a stand-in for a decoded video frame),
//! * `TextureHandle::set` (the CPU-side texture bookkeeping),
//! * `Context::run_ui` layout + paint-list construction for a full-screen
//!   textured image plus the controls the design needs (title bar, action rail,
//!   caption plate, progress bar),
//! * `Context::tessellate` and the resulting vertex/index counts,
//! * a CPU memcpy of the frame into a staging buffer, which is what a GL
//!   backend does before `glTexSubImage2D`. **The GPU upload and the present are
//!   not measured**; the host GPU (GeForce GT 420, Fermi) is not representative.
//!
//! The default mode is headless and deterministic. `--window` runs the same
//! stage through eframe/glow when a desktop session is available; it is opt-in
//! because CI must never require a display.
//!
//! Exit codes: 0 = PASS, 1 = FAIL, 2 = BLOCKED.

use std::process::ExitCode;
use std::time::Instant;

use egui::{
    Align2, Color32, ColorImage, Context, FontId, Pos2, RawInput, Rect, TextureHandle,
    TextureOptions, Vec2, epaint::Primitive,
};

const STAGE_W: usize = 1080;
const STAGE_H: usize = 1920;
const FRAME_BUDGET_MS: f64 = 1000.0 / 60.0;
const WARMUP_FRAMES: usize = 30;
const MEASURED_FRAMES: usize = 180;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!(
            "usage: spike-egui [--headless] [--window]\n\
             --headless (default) measures CPU layout/tessellation/texture work.\n\
             --window opens an eframe window for presented-FPS numbers (not CI-safe)."
        );
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|argument| argument == "--window") {
        #[cfg(feature = "window")]
        {
            return window_mode();
        }
        #[cfg(not(feature = "window"))]
        {
            eprintln!(
                "spike=egui verdict=BLOCKED reason=window-feature-disabled (rebuild with --features window)"
            );
            return ExitCode::from(2);
        }
    }

    headless()
}

// ---------------------------------------------------------------------------
// Headless mode
// ---------------------------------------------------------------------------

fn headless() -> ExitCode {
    println!(
        "spike=egui mode=headless egui=0.38 stage={STAGE_W}x{STAGE_H} ppp=1.0 budget_ms={FRAME_BUDGET_MS:.2}"
    );
    println!(
        "  host_cpu={} os={} arch={}",
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown".to_owned()),
        std::env::consts::OS,
        std::env::consts::ARCH
    );

    let ctx = Context::default();
    ctx.set_visuals(egui::Visuals::dark());

    let mut texture: TextureHandle = ctx.load_texture(
        "stage",
        ColorImage::filled([STAGE_W, STAGE_H], Color32::BLACK),
        TextureOptions::LINEAR,
    );
    let stage_id = texture.id();
    let mut staging = vec![Color32::BLACK; STAGE_W * STAGE_H];

    let mut wall_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut image_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut set_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut ui_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut tess_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut upload_ms = Vec::with_capacity(MEASURED_FRAMES);
    let mut checksums = Vec::with_capacity(MEASURED_FRAMES);
    let mut vertex_counts = Vec::with_capacity(MEASURED_FRAMES);
    let mut index_counts = Vec::with_capacity(MEASURED_FRAMES);
    let mut upload_bytes_total = 0_u64;
    let mut max_uploads_per_frame = 0_usize;
    let mut pixels_per_point = 1.0_f32;

    let rss_before = process::working_set_mb();
    let cpu_before = process::cpu_seconds();
    let started_at = Instant::now();

    for frame_index in 0..(WARMUP_FRAMES + MEASURED_FRAMES) {
        let measuring = frame_index >= WARMUP_FRAMES;
        let time = started_at.elapsed().as_secs_f64();
        let frame_started = Instant::now();

        // A new decoded frame arrives every tick. Building it is part of the
        // frame budget even though the real client would get it from openh264.
        let image_started = Instant::now();
        let image = stage_frame(frame_index);
        let image_elapsed = image_started.elapsed().as_secs_f64() * 1000.0;

        let set_started = Instant::now();
        texture.set(image, TextureOptions::LINEAR);
        let set_elapsed = set_started.elapsed().as_secs_f64() * 1000.0;

        let raw_input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(STAGE_W as f32, STAGE_H as f32),
            )),
            max_texture_side: Some(16_384),
            time: Some(time),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            ..Default::default()
        };

        let ui_started = Instant::now();
        let output = ctx.run_ui(raw_input, |ui| paint_stage(ui, stage_id));
        let ui_elapsed = ui_started.elapsed().as_secs_f64() * 1000.0;
        pixels_per_point = output.pixels_per_point;

        let tess_started = Instant::now();
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        let tess_elapsed = tess_started.elapsed().as_secs_f64() * 1000.0;

        // Apply the texture deltas the way a backend would: copy stage pixels
        // into a persistent staging buffer and count what would be uploaded.
        // This is a CPU memcpy, not a GPU upload.
        let upload_started = Instant::now();
        let mut uploads = 0_usize;
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                uploads += 1;
                let bytes =
                    delta.image.width() * delta.image.height() * delta.image.bytes_per_pixel();
                upload_bytes_total += bytes as u64;
                if *id == stage_id {
                    let egui::epaint::ImageData::Color(image) = &delta.image;
                    let pixels = image.pixels();
                    if pixels.len() == staging.len() {
                        staging.copy_from_slice(pixels);
                    }
                }
            }
        }
        let upload_elapsed = upload_started.elapsed().as_secs_f64() * 1000.0;
        max_uploads_per_frame = max_uploads_per_frame.max(uploads);
        // Deltas are owned by this output; a backend must consume them.
        let mut delta = output.textures_delta;
        delta.clear();

        let (vertices, indices, checksum) = primitive_stats(&primitives);
        let wall_elapsed = frame_started.elapsed().as_secs_f64() * 1000.0;

        if measuring {
            wall_ms.push(wall_elapsed);
            image_ms.push(image_elapsed);
            set_ms.push(set_elapsed);
            ui_ms.push(ui_elapsed);
            tess_ms.push(tess_elapsed);
            upload_ms.push(upload_elapsed);
            checksums.push(checksum);
            vertex_counts.push(vertices);
            index_counts.push(indices);
        }
    }

    let elapsed = started_at.elapsed();
    let rss_after = process::working_set_mb();
    let cpu_after = process::cpu_seconds();

    let deterministic = checksums.windows(2).all(|pair| pair[0] == pair[1])
        && vertex_counts.windows(2).all(|pair| pair[0] == pair[1])
        && index_counts.windows(2).all(|pair| pair[0] == pair[1]);
    let p50 = percentile(&wall_ms, 50);
    let p95 = percentile(&wall_ms, 95);
    let p99 = percentile(&wall_ms, 99);
    let worst = one_percent_low(&wall_ms);
    let jitter = stddev(&wall_ms);
    let fps_from_p50 = 1000.0 / p50;
    let within_budget = p99 <= FRAME_BUDGET_MS;
    let vertices = vertex_counts.first().copied().unwrap_or(0);
    let indices = index_counts.first().copied().unwrap_or(0);
    let checksum = checksums.first().copied().unwrap_or(0);

    println!(
        "  frames={MEASURED_FRAMES} warmup={WARMUP_FRAMES} ppp={pixels_per_point} elapsed_s={:.2}",
        elapsed.as_secs_f64()
    );
    println!(
        "  frame_ms p50={p50:.3} p95={p95:.3} p99={p99:.3} worst1pct_avg={worst:.3} jitter_sd={jitter:.3} fps_from_p50={fps_from_p50:.1}"
    );
    println!(
        "  components_mean_ms image={:.3} texture_set={:.3} ui={:.3} tessellate={:.3} upload_copy={:.3}",
        mean(&image_ms),
        mean(&set_ms),
        mean(&ui_ms),
        mean(&tess_ms),
        mean(&upload_ms)
    );
    println!(
        "  mesh vertices={vertices} indices={indices} checksum={checksum} deterministic={deterministic} uploads_max_per_frame={max_uploads_per_frame}"
    );
    println!(
        "  texture_bytes_total={upload_bytes_total} ({:.1} MiB over {MEASURED_FRAMES} frames)",
        upload_bytes_total as f64 / (1024.0 * 1024.0)
    );
    println!(
        "  rss_before_mb={} rss_after_mb={} cpu_seconds={}",
        format_mb(rss_before),
        format_mb(rss_after),
        format_cpu(cpu_before, cpu_after)
    );
    println!("  not measured: GPU upload, present, VSync, compositor; no display in headless mode");
    println!(
        "  within_60hz_cpu_budget={within_budget} (p99 {p99:.3} ms vs {FRAME_BUDGET_MS:.3} ms)"
    );

    let passed = deterministic && vertices > 0 && indices > 0 && within_budget;
    if passed {
        println!("spike=egui verdict=PASS");
        ExitCode::SUCCESS
    } else {
        if !deterministic {
            eprintln!("  FAIL: tessellation output changed between identical frames");
        }
        if vertices == 0 || indices == 0 {
            eprintln!("  FAIL: the stage produced no mesh");
        }
        if !within_budget {
            eprintln!(
                "  FAIL: CPU frame p99 {p99:.3} ms exceeds the 60 Hz budget {FRAME_BUDGET_MS:.3} ms"
            );
        }
        println!("spike=egui verdict=FAIL");
        ExitCode::FAILURE
    }
}

/// A stand-in for one decoded RGBA video frame. Deterministic in `frame`.
fn stage_frame(frame: usize) -> ColorImage {
    let mut pixels = Vec::with_capacity(STAGE_W * STAGE_H);
    let shift = (frame % 256) as u32;
    for y in 0..STAGE_H {
        for x in 0..STAGE_W {
            let r = ((x * 255 / STAGE_W) as u32 + shift) as u8;
            let g = (y * 255 / STAGE_H) as u8;
            let b = (((x + y + frame * 3) & 0xff) as u32) as u8;
            pixels.push(Color32::from_rgb(r, g, b));
        }
    }
    ColorImage::new([STAGE_W, STAGE_H], pixels)
}

/// The surfaces the design actually draws: a full-bleed video image, a title
/// bar, an action rail with five buttons, a caption plate, and a progress bar.
fn paint_stage(ui: &mut egui::Ui, texture: egui::TextureId) {
    let screen = ui.ctx().input(|input| input.viewport_rect());
    let painter = ui.painter();

    painter.image(
        texture,
        screen,
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    // Title bar.
    painter.rect_filled(
        Rect::from_min_size(screen.min, Vec2::new(screen.width(), 104.0)),
        0.0,
        Color32::from_black_alpha(150),
    );
    painter.text(
        screen.min + Vec2::new(28.0, 34.0),
        Align2::LEFT_TOP,
        "Following",
        FontId::proportional(30.0),
        Color32::WHITE,
    );
    painter.text(
        screen.min + Vec2::new(screen.width() - 28.0, 36.0),
        Align2::RIGHT_TOP,
        "Live",
        FontId::proportional(24.0),
        Color32::from_rgb(255, 90, 110),
    );

    // Action rail on the right.
    for slot in 0..5 {
        let center = Pos2::new(
            screen.width() - 64.0,
            screen.height() - 560.0 + slot as f32 * 92.0,
        );
        painter.circle_filled(center, 28.0, Color32::from_black_alpha(120));
        painter.circle_stroke(
            center,
            28.0,
            egui::Stroke::new(1.5, Color32::from_white_alpha(180)),
        );
        painter.text(
            center,
            Align2::CENTER_CENTER,
            ["+", "like", "reply", "save", "sound"][slot],
            FontId::proportional(13.0),
            Color32::WHITE,
        );
    }

    // Caption plate: the frosted panel proxy (blur cost is measured separately).
    let plate = Rect::from_min_size(
        Pos2::new(28.0, screen.height() - 400.0),
        Vec2::new(screen.width() - 152.0, 236.0),
    );
    painter.rect_filled(plate, 20.0, Color32::from_black_alpha(150));
    painter.text(
        plate.min + Vec2::new(22.0, 24.0),
        Align2::LEFT_TOP,
        "caption fixture line",
        FontId::proportional(26.0),
        Color32::WHITE,
    );
    for line in 0..3 {
        painter.text(
            plate.min + Vec2::new(22.0, 70.0 + line as f32 * 34.0),
            Align2::LEFT_TOP,
            "hashtag #fixture #offline",
            FontId::proportional(20.0),
            Color32::from_white_alpha(210),
        );
    }

    // Progress bar.
    let track = Rect::from_min_size(
        Pos2::new(28.0, screen.height() - 96.0),
        Vec2::new(screen.width() - 56.0, 6.0),
    );
    painter.rect_filled(track, 3.0, Color32::from_white_alpha(70));
    let fill = Rect::from_min_size(track.min, Vec2::new(track.width() * 0.42, 6.0));
    painter.rect_filled(fill, 3.0, Color32::WHITE);
}

fn primitive_stats(primitives: &[egui::ClippedPrimitive]) -> (usize, usize, u64) {
    let mut vertices = 0_usize;
    let mut indices = 0_usize;
    let mut checksum = 0_u64;
    for clipped in primitives {
        if let Primitive::Mesh(mesh) = &clipped.primitive {
            vertices += mesh.vertices.len();
            indices += mesh.indices.len();
            for vertex in &mesh.vertices {
                checksum = checksum
                    .wrapping_mul(31)
                    .wrapping_add(u64::from(vertex.pos.x.to_bits()));
                checksum = checksum
                    .wrapping_mul(31)
                    .wrapping_add(u64::from(vertex.pos.y.to_bits()));
            }
            for index in &mesh.indices {
                checksum = checksum.wrapping_mul(31).wrapping_add(u64::from(*index));
            }
        }
    }
    (vertices, indices, checksum)
}

// ---------------------------------------------------------------------------
// Window mode (opt-in; requires a desktop session)
// ---------------------------------------------------------------------------

#[cfg(feature = "window")]
fn window_mode() -> ExitCode {
    println!("spike=egui mode=window egui=0.38 eframe=0.38 backend=glow stage={STAGE_W}x{STAGE_H}");
    println!("  note: presented FPS includes VSync, compositor and this host's GPU; not portable");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("spike-egui 1080x1920 stage")
            .with_inner_size([540.0, 960.0]),
        ..Default::default()
    };

    let result = eframe::run_native(
        "spike-egui",
        options,
        Box::new(|cc| Ok(Box::new(WindowApp::new(&cc.egui_ctx)))),
    );

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("spike=egui verdict=BLOCKED reason=window:{error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(feature = "window")]
struct WindowApp {
    ctx: Context,
    texture: TextureHandle,
    frames: usize,
    wall_ms: Vec<f64>,
    last: Instant,
    started: Instant,
    cpu_before: Option<f64>,
    closed: bool,
}

#[cfg(feature = "window")]
impl WindowApp {
    fn new(ctx: &Context) -> Self {
        let texture = ctx.load_texture(
            "stage",
            ColorImage::filled([STAGE_W, STAGE_H], Color32::BLACK),
            TextureOptions::LINEAR,
        );
        Self {
            ctx: ctx.clone(),
            texture,
            frames: 0,
            wall_ms: Vec::new(),
            last: Instant::now(),
            started: Instant::now(),
            cpu_before: process::cpu_seconds(),
            closed: false,
        }
    }
}

#[cfg(feature = "window")]
impl eframe::App for WindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        if self.frames > 0 {
            self.wall_ms
                .push(now.duration_since(self.last).as_secs_f64() * 1000.0);
        }
        self.last = now;
        self.frames += 1;

        self.texture
            .set(stage_frame(self.frames), TextureOptions::LINEAR);
        paint_stage(ui, self.texture.id());

        if self.frames >= MEASURED_FRAMES && !self.closed {
            self.closed = true;
            let elapsed = self.started.elapsed().as_secs_f64();
            let cpu_after = process::cpu_seconds();
            let measured = &self.wall_ms[1..];
            let fps = (self.frames - 1) as f64 / elapsed;
            println!(
                "  frames={} wall_s={elapsed:.3} fps={fps:.1} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3}",
                self.frames,
                percentile(measured, 50),
                percentile(measured, 95),
                percentile(measured, 99)
            );
            println!(
                "  rss_mb={} cpu_seconds={}",
                format_mb(process::working_set_mb()),
                format_cpu(self.cpu_before, cpu_after)
            );
            println!("spike=egui verdict=PASS mode=window");
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.closed {
            self.ctx.request_repaint();
        }
    }
}

// ---------------------------------------------------------------------------
// Statistics
// ---------------------------------------------------------------------------

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn percentile(values: &[f64], percent: usize) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() - 1) * percent / 100).min(sorted.len() - 1);
    sorted[index]
}

fn one_percent_low(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let worst_count = (sorted.len() / 100).max(1);
    let tail = &sorted[sorted.len() - worst_count..];
    mean(tail)
}

fn stddev(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let average = mean(values);
    let variance = values
        .iter()
        .map(|value| (value - average).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    variance.sqrt()
}

fn format_mb(value: Option<f64>) -> String {
    value.map_or_else(|| "unavailable".to_owned(), |mb| format!("{mb:.1}"))
}

fn format_cpu(before: Option<f64>, after: Option<f64>) -> String {
    match (before, after) {
        (Some(before), Some(after)) => format!("{:.3}", (after - before).max(0.0)),
        _ => "unavailable".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Minimal Windows process counters (no extra dependency)
// ---------------------------------------------------------------------------

mod process {
    #[cfg(windows)]
    mod win {
        use core::ffi::c_void;

        #[repr(C)]
        #[derive(Default)]
        struct FileTime {
            low: u32,
            high: u32,
        }

        impl FileTime {
            fn seconds(&self) -> f64 {
                let ticks = (u64::from(self.high) << 32) | u64::from(self.low);
                ticks as f64 / 10_000_000.0
            }
        }

        #[repr(C)]
        struct MemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }

        impl Default for MemoryCounters {
            fn default() -> Self {
                Self {
                    cb: core::mem::size_of::<Self>() as u32,
                    page_fault_count: 0,
                    peak_working_set_size: 0,
                    working_set_size: 0,
                    quota_peak_paged_pool_usage: 0,
                    quota_paged_pool_usage: 0,
                    quota_peak_non_paged_pool_usage: 0,
                    quota_non_paged_pool_usage: 0,
                    pagefile_usage: 0,
                    peak_pagefile_usage: 0,
                }
            }
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut c_void,
                counters: *mut MemoryCounters,
                cb: u32,
            ) -> i32;
            fn GetProcessTimes(
                process: *mut c_void,
                creation: *mut FileTime,
                exit: *mut FileTime,
                kernel: *mut FileTime,
                user: *mut FileTime,
            ) -> i32;
        }

        pub fn working_set_mb() -> Option<f64> {
            let mut counters = MemoryCounters::default();
            let ok =
                unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
            (ok != 0).then(|| counters.working_set_size as f64 / (1024.0 * 1024.0))
        }

        pub fn cpu_seconds() -> Option<f64> {
            let mut creation = FileTime::default();
            let mut exit = FileTime::default();
            let mut kernel = FileTime::default();
            let mut user = FileTime::default();
            let ok = unsafe {
                GetProcessTimes(
                    GetCurrentProcess(),
                    &mut creation,
                    &mut exit,
                    &mut kernel,
                    &mut user,
                )
            };
            (ok != 0).then(|| kernel.seconds() + user.seconds())
        }
    }

    #[cfg(windows)]
    pub use win::{cpu_seconds, working_set_mb};

    #[cfg(not(windows))]
    pub fn working_set_mb() -> Option<f64> {
        None
    }

    #[cfg(not(windows))]
    pub fn cpu_seconds() -> Option<f64> {
        None
    }
}

//! Phase 1 binary: the desktop shell, a headless frame bench, screenshots and
//! the Phase 0 capability/fixture commands.
//!
//! There is no network in this binary. The feed comes from a saved HTML fixture
//! through `tiktok-app` and `tiktok-parser`. Media stays a deterministic poster
//! until an authorized H.264 GOP unblocks Spike 1.
//!
//! The `window` feature is on by default. CI builds with `--no-default-features`
//! so no display or GPU is required; `--bench` is headless either way.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

#[cfg(feature = "window")]
use std::sync::Arc;
#[cfg(feature = "window")]
use std::sync::atomic::{AtomicBool, Ordering};

use tiktok_app::{FeedService, FixtureFeed};
use tiktok_core::{AuthCapabilityMap, Capability, CapabilityMap, DefaultCapabilityMap};
use tiktok_media::{Codec, Variant, select_variant};
use tiktok_parser::{Item, parse_foryou_html};
use tiktok_ui::{FeedCard, Language, NavMode, Route, Shell, ThemeMode, state_for};

#[cfg(feature = "window")]
use tiktok_platform::{AppPaths, InstanceLock, PlatformError};

const HELP: &str = "\
tiktok-rs — Phase 1 desktop shell (offline fixtures only)

USAGE:
    tiktok-rs [--fixture <path>] [--window]
    tiktok-rs --screenshot <out.png> [options]
    tiktok-rs --bench [--fixture <path>]
    tiktok-rs --caps [--auth-map] [--json]
    tiktok-rs [--version] [--help]

OPTIONS:
    -V, --version        Print the workspace version and exit
    -h, --help           Print this help and exit
        --caps           Print the compiled-in capability table
        --auth-map       Describe the opt-in auth-webview map (design only)
        --json           Print the capability table as JSON
        --fixture <path> Saved /foryou HTML (default: tests/fixtures/web/foryou.body.txt)
        --window         Run the real desktop window (default when no action is given)
        --bench          Headless egui frame-time bench at 1280x800; CI safe
        --screenshot <p> Capture one frame to <p> (requires the window feature)
        --route <path>   Initial route, e.g. /foryou, /gallery, /settings
        --theme <mode>   light (default) or dark
        --lang <lang>    vi (default) or en
        --nav <mode>     auto (default), expanded, rail or hidden
        --glass <on/off> Glass panels or the solid fallback (default on)
        --motion <mode>  full (default) or reduced
        --item <n>       Start the pager at item n (0-based)
        --frames <n>     Frames to wait before a screenshot (default 16)
        --size <WxH>     Window/screenshot size (default 1280x800, min 960x640)

The binary never performs a live TikTok request. Gated capabilities are shown,
not retried. Media is a deterministic poster, not a decoder.
";

fn main() -> ExitCode {
    let _ = tiktok_telemetry::init(tiktok_telemetry::Level::WARN);
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(CliError::Usage(message)) => {
            eprintln!("error: {message}");
            eprintln!();
            println!("{HELP}");
            ExitCode::from(2)
        }
        Err(CliError::Failed(message)) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    Failed(String),
}

#[derive(Debug, Clone)]
struct Options {
    fixture: Option<PathBuf>,
    route: Option<Route>,
    theme: ThemeMode,
    language: Language,
    nav: NavMode,
    glass: bool,
    reduced: bool,
    item: Option<usize>,
    frames: u64,
    size: (u32, u32),
}

impl Default for Options {
    fn default() -> Self {
        Self {
            fixture: None,
            route: None,
            theme: ThemeMode::default(),
            language: Language::default(),
            nav: NavMode::Auto,
            glass: true,
            reduced: false,
            item: None,
            frames: 16,
            size: (1280, 800),
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, CliError> {
    let mut options = Options::default();
    let mut caps = false;
    let mut json = false;
    let mut auth = false;
    let mut window = false;
    let mut bench = false;
    let mut screenshot: Option<PathBuf> = None;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--version" | "-V" => return Ok(print_version()),
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--caps" => caps = true,
            "--json" => json = true,
            "--auth-map" => auth = true,
            "--window" => window = true,
            "--bench" => bench = true,
            "--fixture" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--fixture requires a path".to_owned()))?;
                options.fixture = Some(PathBuf::from(path));
            }
            "--screenshot" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--screenshot requires a path".to_owned()))?;
                screenshot = Some(PathBuf::from(path));
            }
            "--route" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--route requires a path".to_owned()))?;
                options.route = Some(Route::parse(path));
            }
            "--theme" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--theme requires light or dark".to_owned()))?;
                options.theme = ThemeMode::parse(value)
                    .ok_or_else(|| CliError::Usage(format!("unknown theme `{value}`")))?;
            }
            "--lang" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--lang requires vi or en".to_owned()))?;
                options.language = Language::parse(value)
                    .ok_or_else(|| CliError::Usage(format!("unknown language `{value}`")))?;
            }
            "--nav" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--nav requires a mode".to_owned()))?;
                options.nav = NavMode::parse(value)
                    .ok_or_else(|| CliError::Usage(format!("unknown nav mode `{value}`")))?;
            }
            "--glass" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--glass requires on or off".to_owned()))?;
                options.glass = match value.as_str() {
                    "on" => true,
                    "off" => false,
                    other => {
                        return Err(CliError::Usage(format!(
                            "--glass expects on or off, got `{other}`"
                        )));
                    }
                };
            }
            "--motion" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    CliError::Usage("--motion requires full or reduced".to_owned())
                })?;
                options.reduced = match value.as_str() {
                    "full" => false,
                    "reduced" => true,
                    other => {
                        return Err(CliError::Usage(format!(
                            "--motion expects full or reduced, got `{other}`"
                        )));
                    }
                };
            }
            "--item" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--item requires a number".to_owned()))?;
                options.item = Some(
                    value
                        .parse()
                        .map_err(|_| CliError::Usage(format!("invalid item `{value}`")))?,
                );
            }
            "--frames" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--frames requires a number".to_owned()))?;
                options.frames = value
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid frame count `{value}`")))?;
            }
            "--size" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--size requires WxH".to_owned()))?;
                let (width, height) = value
                    .split_once(['x', 'X'])
                    .ok_or_else(|| CliError::Usage(format!("invalid size `{value}`")))?;
                let width = width
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid width in `{value}`")))?;
                let height = height
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid height in `{value}`")))?;
                options.size = (width, height);
            }
            other => {
                return Err(CliError::Usage(format!("unknown argument `{other}`")));
            }
        }
        index += 1;
    }

    if caps {
        if auth {
            print_caps(
                &AuthCapabilityMap,
                "auth-webview capability map — design only (Phase 8, not implemented)",
                json,
            )?;
        } else {
            print_caps(
                &DefaultCapabilityMap,
                "default capability map — anonymous build",
                json,
            )?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(path) = screenshot {
        return screenshot_mode(&options, &path);
    }
    if bench {
        return bench_mode(&options);
    }
    if window {
        return window_mode(&options);
    }
    if let Some(path) = options.fixture.clone() {
        demo_fixture(&path)?;
        return Ok(ExitCode::SUCCESS);
    }

    // No action: open the window when it is compiled in, otherwise explain.
    window_mode(&options)
}

fn print_version() -> ExitCode {
    println!("tiktok-rs {}", env!("CARGO_PKG_VERSION"));
    ExitCode::SUCCESS
}

fn default_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/web/foryou.body.txt")
}

fn fixture_path(options: &Options) -> PathBuf {
    options.fixture.clone().unwrap_or_else(default_fixture)
}

fn load_cards(path: &Path) -> (Vec<FeedCard>, Option<String>) {
    let service = FeedService::new(
        Box::new(FixtureFeed::new(path)),
        Box::new(DefaultCapabilityMap),
    );
    match service.load() {
        Ok(page) => (page.items.iter().map(card_from_item).collect(), None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    }
}

/// Inter (bundled in `tiktok-ui`) covers Latin, Greek, Cyrillic and Vietnamese.
/// This filter is a safety net for the rest of the fixture: a glyph outside the
/// bundled faces (emoji, CJK, rare symbols) would draw as a tofu box, so view
/// models keep only characters the interface can actually render. Decomposed
/// Vietnamese is composed first; the precomposed letters live in Latin Extended
/// Additional (U+1EA0–U+1EFF) as well as Latin-1/Extended-A.
fn keep_glyphs(text: &str, collapse_to_space: bool) -> String {
    fn supported(ch: char) -> bool {
        ch.is_ascii()
            || ('\u{00A0}'..='\u{024F}').contains(&ch)
            || ('\u{1E00}'..='\u{1EFF}').contains(&ch)
            || matches!(
                ch,
                '—' | '–'
                    | '‘'
                    | '’'
                    | '“'
                    | '”'
                    | '…'
                    | '·'
                    | '•'
                    | '×'
                    | '→'
                    | '←'
                    | '↑'
                    | '↓'
            )
    }
    // The fixture HTML stores some Vietnamese text decomposed. Compose it
    // first: the bundled font has the precomposed letters, not the combining
    // marks, which would otherwise draw as boxes.
    let text: String = unicode_normalization::UnicodeNormalization::nfc(text).collect();
    let mut out = String::with_capacity(text.len());
    let mut dropped = false;
    for ch in text.chars() {
        if supported(ch) {
            out.push(ch);
            dropped = false;
        } else if collapse_to_space && !dropped {
            out.push(' ');
            dropped = true;
        }
    }
    if collapse_to_space {
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        out
    }
}

fn card_from_item(item: &Item) -> FeedCard {
    let stats = &item.stats_v2;
    let use_v2 = stats.digg_count > 0
        || stats.comment_count > 0
        || stats.share_count > 0
        || stats.play_count > 0;
    let (likes, comments, shares, plays) = if use_v2 {
        (
            stats.digg_count,
            stats.comment_count,
            stats.share_count,
            stats.play_count,
        )
    } else {
        (
            item.stats.digg_count,
            item.stats.comment_count,
            item.stats.share_count,
            item.stats.play_count,
        )
    };

    let mut hashtags: Vec<String> = item
        .challenges
        .iter()
        .map(|challenge| keep_glyphs(challenge.title.trim(), false))
        .filter(|title| !title.is_empty())
        .collect();
    if hashtags.is_empty() {
        for extra in &item.text_extra {
            if let Some(name) = &extra.hashtag_name {
                let name = keep_glyphs(name.trim(), false);
                if !name.is_empty() {
                    hashtags.push(name);
                }
            }
        }
    }
    hashtags.dedup();

    let handle = if item.author.unique_id.trim().is_empty() {
        "unknown".to_owned()
    } else {
        item.author.unique_id.trim().to_owned()
    };
    let author_name = if item.author.nickname.trim().is_empty() {
        handle.clone()
    } else {
        keep_glyphs(item.author.nickname.trim(), true)
    };

    let caption = keep_glyphs(item.caption(), true);
    let caption = if caption.is_empty() {
        "(no caption)".to_owned()
    } else {
        caption
    };

    FeedCard {
        id: item.id.clone(),
        author_handle: handle,
        author_name,
        caption,
        hashtags,
        music: item
            .music
            .as_ref()
            .map(|music| keep_glyphs(&music.title, true))
            .filter(|title| !title.is_empty()),
        likes,
        comments,
        shares,
        plays,
        duration_s: item.video.duration,
        width: item.video.width,
        height: item.video.height,
        published: item.create_time.map(format_date),
    }
}

/// `dd/mm/yyyy` from a Unix timestamp (UTC), using the civil-from-days
/// algorithm. The fixture's `create_time` is the only date source in Phase 1.
fn format_date(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{day:02}/{month:02}/{year}")
}

#[cfg(feature = "window")]
fn apply_options(shell: &mut Shell, options: &Options, path: &Path, instance: Option<String>) {
    shell.set_theme(options.theme);
    shell.set_language(options.language);
    shell.set_nav(options.nav);
    shell.set_glass_enabled(options.glass);
    shell.set_reduced_motion(options.reduced);
    if let Some(item) = options.item {
        shell.pager.jump_to(item);
    }
    if let Some(route) = &options.route {
        shell.navigate(route.clone());
    }
    shell.environment.fixture = Some(path.display().to_string());
    shell.environment.instance = instance;
    if let Ok(paths) = AppPaths::for_app("tiktok-rs") {
        shell.environment.data_dir = Some(paths.data_dir.display().to_string());
    }
}

// ---------------------------------------------------------------------------
// Capability table and fixture demo (Phase 0, preserved)
// ---------------------------------------------------------------------------

fn print_caps(map: &dyn CapabilityMap, heading: &str, json: bool) -> Result<(), CliError> {
    if json {
        let rows: Vec<serde_json::Value> = Capability::ALL
            .iter()
            .map(|capability| {
                let state = state_for(map, *capability);
                serde_json::json!({
                    "capability": format!("{capability:?}"),
                    "label": capability.label(),
                    "state": state.tag(),
                    "barrier": state.code(),
                    "detail": state.reason(),
                })
            })
            .collect();
        let text = serde_json::to_string_pretty(&rows)
            .map_err(|error| CliError::Failed(error.to_string()))?;
        println!("{text}");
        return Ok(());
    }

    println!("{heading}");
    println!(
        "{:<30} {:<30} {:<12} {:<4} detail",
        "capability", "label", "state", "code"
    );
    for capability in Capability::ALL {
        let state = state_for(map, capability);
        println!(
            "{:<30} {:<30} {:<12} {:<4} {}",
            format!("{capability:?}"),
            capability.label(),
            state.tag(),
            state.code().unwrap_or("-"),
            state.reason()
        );
    }
    Ok(())
}

fn demo_fixture(path: &Path) -> Result<(), CliError> {
    let html = std::fs::read_to_string(path)
        .map_err(|error| CliError::Failed(format!("read {}: {error}", path.display())))?;
    let page = parse_foryou_html(&html).map_err(|error| CliError::Failed(error.to_string()))?;

    println!("fixture={}", path.display());
    println!("status={} items={}", page.status_code, page.items.len());
    for (index, item) in page.items.iter().enumerate() {
        let variants: Vec<Variant> = item
            .video
            .bitrate_info
            .iter()
            .filter_map(|info| {
                let url = info.first_url()?;
                let address = info.play_addr.as_ref();
                Some(Variant::new(
                    url,
                    address.map_or(item.video.width, |a| a.width),
                    address.map_or(item.video.height, |a| a.height),
                    info.bitrate,
                    info.codec_type
                        .as_deref()
                        .map(Codec::from_wire)
                        .unwrap_or(Codec::Unknown),
                    info.gear_name.clone(),
                ))
            })
            .collect();
        let best = select_variant(&variants, 1080)
            .map(|variant| variant.gear_name.as_str())
            .unwrap_or("none");
        println!(
            "  #{} id={} author_id={} {}x{} {}s digg={} variants={} best={}",
            index + 1,
            item.id,
            item.author.id,
            item.video.width,
            item.video.height,
            item.video.duration,
            item.stats.digg_count,
            variants.len(),
            best,
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Window and screenshot
// ---------------------------------------------------------------------------

#[cfg(feature = "window")]
fn window_mode(options: &Options) -> Result<ExitCode, CliError> {
    run_window(options, None)
}

#[cfg(not(feature = "window"))]
fn window_mode(_options: &Options) -> Result<ExitCode, CliError> {
    eprintln!(
        "error: this build was compiled without the `window` feature. \
         Build with `--features window`, or use --bench/--fixture/--caps."
    );
    Ok(ExitCode::from(2))
}

#[cfg(feature = "window")]
fn screenshot_mode(options: &Options, path: &Path) -> Result<ExitCode, CliError> {
    run_window(options, Some(path.to_owned()))
}

#[cfg(not(feature = "window"))]
fn screenshot_mode(_options: &Options, _path: &Path) -> Result<ExitCode, CliError> {
    eprintln!("error: --screenshot needs the `window` feature. Build with `--features window`.");
    Ok(ExitCode::from(2))
}

#[cfg(feature = "window")]
fn run_window(options: &Options, screenshot: Option<PathBuf>) -> Result<ExitCode, CliError> {
    let path = fixture_path(options);
    let (feed, error) = load_cards(&path);
    let mut shell = Shell::new(feed);
    shell.feed_error = error;

    let mut lock: Option<InstanceLock> = None;
    let mut instance = None;
    if let Ok(paths) = AppPaths::for_app("tiktok-rs") {
        if let Err(source) = paths.ensure_dirs() {
            eprintln!("warning: cannot create app-data directories: {source}");
        }
        match InstanceLock::acquire(&paths.data_dir) {
            Ok(held) => {
                instance = Some(format!("lock held at {}", held.path().display()));
                lock = Some(held);
            }
            Err(PlatformError::AlreadyRunning { pid }) => {
                println!(
                    "tiktok-rs is already running (pid {}). This build is single-instance.",
                    pid.map_or_else(|| "unknown".to_owned(), |pid| pid.to_string())
                );
                return Ok(ExitCode::SUCCESS);
            }
            Err(source) => {
                eprintln!("warning: single-instance lock unavailable: {source}");
            }
        }
    }
    apply_options(&mut shell, options, &path, instance);

    let screenshot_job = screenshot.map(|path| ScreenshotJob {
        path,
        warmup: options.frames.max(2),
        frames: 0,
        requested: false,
        done: Arc::new(AtomicBool::new(false)),
        failed: Arc::new(AtomicBool::new(false)),
    });
    let failed = screenshot_job.as_ref().map(|job| Arc::clone(&job.failed));

    let app = WindowApp {
        shell,
        screenshot: screenshot_job,
    };
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("tiktok-rs — Phase 1")
            .with_inner_size([options.size.0 as f32, options.size.1 as f32])
            .with_min_inner_size([960.0, 640.0])
            .with_decorations(false),
        ..Default::default()
    };
    let result = eframe::run_native(
        "tiktok-rs",
        native_options,
        Box::new(move |cc| {
            tiktok_ui::install_fonts(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    );
    drop(lock);

    match result {
        Ok(()) => {
            if failed.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                Ok(ExitCode::FAILURE)
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        Err(error) => {
            eprintln!("window failed: {error}");
            Ok(ExitCode::from(2))
        }
    }
}

#[cfg(feature = "window")]
struct ScreenshotJob {
    path: PathBuf,
    warmup: u64,
    frames: u64,
    requested: bool,
    done: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

#[cfg(feature = "window")]
struct WindowApp {
    shell: Shell,
    screenshot: Option<ScreenshotJob>,
}

#[cfg(feature = "window")]
impl eframe::App for WindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.shell.ui(ui);

        if let Some(job) = &mut self.screenshot {
            job.frames += 1;
            if !job.requested && job.frames >= job.warmup {
                job.requested = true;
                let path = job.path.clone();
                let done = Arc::clone(&job.done);
                let failed = Arc::clone(&job.failed);
                ui.ctx().request_screenshot(move |image| {
                    match save_png(&path, &image) {
                        Ok(()) => {
                            println!(
                                "screenshot={} {}x{}",
                                path.display(),
                                image.width(),
                                image.height()
                            );
                        }
                        Err(error) => {
                            eprintln!("screenshot failed: {error}");
                            failed.store(true, Ordering::SeqCst);
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                });
            }
            if job.requested && job.done.load(Ordering::SeqCst) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // A headless/invisible window must not hang forever.
            if job.frames > job.warmup + 240 {
                eprintln!("screenshot timed out");
                job.failed.store(true, Ordering::SeqCst);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(feature = "window")]
fn save_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let file = std::fs::File::create(path)
        .map_err(|error| format!("create {}: {error}", path.display()))?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        image.width() as u32,
        image.height() as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| format!("png header: {error}"))?;
    writer
        .write_image_data(image.as_raw())
        .map_err(|error| format!("png data: {error}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Headless bench
// ---------------------------------------------------------------------------

fn bench_mode(options: &Options) -> Result<ExitCode, CliError> {
    let path = fixture_path(options);
    let (feed, error) = load_cards(&path);
    if feed.is_empty() {
        return Err(CliError::Failed(format!(
            "no feed items from {}: {}",
            path.display(),
            error.unwrap_or_else(|| "unknown parse failure".to_owned())
        )));
    }

    let mut failures = Vec::new();
    let for_you = bench_route(options, feed.clone(), Route::ForYou, 300)?;
    println!(
        "bench route=/foryou frames={} screen={}x{} p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms glass={}/{} fallbacks={}",
        for_you.samples,
        options.size.0,
        options.size.1,
        for_you.p50,
        for_you.p95,
        for_you.p99,
        for_you.max,
        for_you.glass_used,
        for_you.glass_max,
        for_you.glass_fallbacks
    );
    if for_you.p99 >= 16.6 {
        failures.push(format!("For You p99 {:.3} ms exceeds 16.6 ms", for_you.p99));
    }
    if for_you.glass_used > 4 || for_you.glass_used > for_you.glass_max {
        failures.push(format!(
            "For You drew {} blurred panels (cap {})",
            for_you.glass_used, for_you.glass_max
        ));
    }

    let gallery = bench_route(options, feed.clone(), Route::Gallery, 160)?;
    println!(
        "bench route=/gallery frames={} p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms glass={}/{} fallbacks={}",
        gallery.samples,
        gallery.p50,
        gallery.p95,
        gallery.p99,
        gallery.max,
        gallery.glass_used,
        gallery.glass_max,
        gallery.glass_fallbacks
    );
    if gallery.glass_used > 4 {
        failures.push(format!(
            "gallery drew {} blurred panels",
            gallery.glass_used
        ));
    }

    println!("bench note=cpu layout+paint-list+tessellation only; the GPU present is not measured");
    if failures.is_empty() {
        println!("bench verdict=PASS");
        Ok(ExitCode::SUCCESS)
    } else {
        for failure in &failures {
            eprintln!("bench FAIL: {failure}");
        }
        println!("bench verdict=FAIL");
        Ok(ExitCode::FAILURE)
    }
}

struct BenchResult {
    samples: usize,
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
    glass_used: usize,
    glass_max: usize,
    glass_fallbacks: usize,
}

fn bench_route(
    options: &Options,
    feed: Vec<FeedCard>,
    route: Route,
    frames: usize,
) -> Result<BenchResult, CliError> {
    let context = egui::Context::default();
    tiktok_ui::install_fonts(&context);
    let mut shell = Shell::new(feed);
    shell.set_theme(options.theme);
    shell.set_language(options.language);
    shell.set_nav(options.nav);
    shell.set_glass_enabled(options.glass);
    shell.set_reduced_motion(options.reduced);
    if route != Route::ForYou {
        shell.navigate(route);
    }
    let screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(options.size.0 as f32, options.size.1 as f32),
    );
    let mut samples = Vec::with_capacity(frames);
    let mut glass_used = 0;
    let mut glass_max = 0;
    let mut glass_fallbacks = 0;

    for frame in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(frame as f64 / 120.0),
            focused: true,
            ..Default::default()
        };
        let started = Instant::now();
        let mut output = context.run_ui(raw, |ui| shell.ui(ui));
        let elapsed = started.elapsed();
        let _ = context.tessellate(output.shapes, output.pixels_per_point);
        // Headless: no painter consumes the uploads.
        output.textures_delta.clear();
        if frame >= 30 {
            samples.push(elapsed.as_secs_f64() * 1000.0);
        }
        let (used, fallbacks) = shell.last_glass();
        if used > glass_used {
            glass_used = used;
            glass_max = glass_max.max(used);
            glass_fallbacks = fallbacks;
        }
    }

    if samples.is_empty() {
        return Err(CliError::Failed("bench collected no samples".to_owned()));
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50 = percentile(&samples, 50.0);
    let p95 = percentile(&samples, 95.0);
    let p99 = percentile(&samples, 99.0);
    let max = samples.last().copied().unwrap_or(0.0);
    Ok(BenchResult {
        samples: samples.len(),
        p50,
        p95,
        p99,
        max,
        glass_used,
        glass_max: glass_max.max(4),
        glass_fallbacks,
    })
}

fn percentile(sorted: &[f64], percent: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (percent / 100.0 * (sorted.len() - 1) as f64).round() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixture_maps_to_two_cards_with_real_dimensions() {
        let (cards, error) = load_cards(&default_fixture());
        assert!(error.is_none(), "{error:?}");
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].id, "7697248772358769938");
        assert_eq!(cards[0].width, 576);
        assert_eq!(cards[0].height, 1024);
        assert!(!cards[0].author_handle.is_empty());
        assert!(cards.iter().all(|card| card.duration_s > 0));
    }

    #[test]
    fn percentiles_are_stable() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&values, 50.0), 51.0);
        assert_eq!(percentile(&values, 99.0), 99.0);
        assert_eq!(percentile(&[], 99.0), 0.0);
    }

    #[test]
    fn unsupported_glyphs_never_reach_the_default_font() {
        // Mojibake from the saved fixture and any emoji would be tofu boxes.
        assert_eq!(
            keep_glyphs("caf\u{00E9} \u{1F3B5} beat", true),
            "caf\u{00E9} beat"
        );
        // The fixture stores Vietnamese decomposed; NFC must compose it.
        assert_eq!(keep_glyphs("Kha\u{0301}ch", true), "Kh\u{00E1}ch");
        // Precomposed Vietnamese lives in Latin Extended Additional, not just
        // Latin-1/Extended-A. Dropping U+1EA0–U+1EFF silently deleted letters.
        assert_eq!(
            keep_glyphs("Kh\u{00E1}ch n\u{00E0}o ch\u{1EE5}p daily n\u{1EEF}a", true),
            "Kh\u{00E1}ch n\u{00E0}o ch\u{1EE5}p daily n\u{1EEF}a"
        );
        assert_eq!(
            keep_glyphs(
                "Nguy\u{1EC5}n Th\u{1ECB} B\u{1EA3}o \u{0110}\u{1EA1}i",
                true
            ),
            "Nguy\u{1EC5}n Th\u{1ECB} B\u{1EA3}o \u{0110}\u{1EA1}i"
        );
        assert_eq!(keep_glyphs("a\u{4E2D}b", false), "ab");
        assert_eq!(keep_glyphs("one  \u{1F600}   two", true), "one two");
        assert_eq!(keep_glyphs("\u{1F600}", true), "");
        assert_eq!(
            keep_glyphs("\u{2192} \u{00D7} \u{00B7}", true),
            "\u{2192} \u{00D7} \u{00B7}"
        );
    }
}

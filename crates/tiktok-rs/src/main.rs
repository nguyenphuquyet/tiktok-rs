//! Phase 8 binary: the desktop shell, a local-only SQLite saved/liked/watch
//! library, the live read data plane, streaming media through a bounded disk
//! cache, an isolated WebView sign-in window (`wry` + `tao`/WebView2/WebKitGTK),
//! SQLite-persisted authenticated sessions, signed reads/mutations/upload and
//! the native H.264/AAC-LC pipeline. Release builds are a native Windows GUI
//! subsystem executable with an embedded multi-resolution icon and no console
//! window; pausing settles the audio/video workers and the shell stops
//! repainting until input or background work wakes it.
//!
//! The default run reads the live data plane directly from the edge: the
//! public anonymous surfaces (For You sample, cover thumbnails, comments, the
//! `@tiktok` profile header, suggestions and oEmbed) work without an account,
//! while Following, the profile video grid, Like/Bookmark/Follow/Comment and
//! MP4 upload require the explicit isolated sign-in window. Captured TikTok
//! session cookies are persisted in the local SQLite database and injected
//! only into `tiktok.com` requests; signing still executes TikTok's public
//! `webmssdk.js` in QuickJS and the client never solves a CAPTCHA or WAF
//! challenge or bypasses rate limits. When the connection fails or the edge
//! refuses, the app shows a localized error instead of silently substituting
//! saved fixtures or a local clip; `--offline` and `--fixture` remain explicit
//! ways to read saved fixture data. The active clip streams progressively from
//! the allow-listed CDN over HTTP Range requests: `ftyp`/`moov` metadata is
//! parsed first (including a trailing `moov` fetched from the tail), the first
//! 1.5-2 MiB chunk starts playback immediately from a shared growing buffer,
//! and the worker keeps fetching sequential 1.5-2 MiB chunks until the whole
//! file is buffered and cached; a seek to an unbuffered timestamp temporarily
//! prioritizes the target keyframe chunk and then resumes filling the remaining
//! gaps. Up to five upcoming items prefetch covers and media in the background;
//! switching items cancels the old stream immediately via an `AtomicBool`. A
//! fully streamed clip is written atomically to a bounded LRU cache. On an
//! expired URL, challenge or malformed container the app replays the cached
//! clip if one exists, otherwise it shows a localized media error and the
//! poster; no automatic local clip is opened. `--offline` opens no socket (a
//! cache hit may still replay), and `--media` explicitly opens a local MP4.
//!
//! The `window` feature is on by default and carries the native window, the
//! isolated WebView sign-in window and the MP4 picker. CI builds with
//! `--no-default-features` so no display, GPU, browser engine or WebView
//! development package is required; `--bench`, `--media-bench` and
//! `--memory-bench` are headless either way. AAC-LC audio is decoded and sent
//! to the host output, or to a real-time null sink when no device exists.

#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(feature = "window")]
use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(feature = "window")]
use std::sync::Arc;
#[cfg(feature = "window")]
use std::sync::atomic::Ordering;
#[cfg(feature = "window")]
use std::sync::{Mutex, mpsc};

use tiktok_app::{
    AnonymousClient, AppError, CommentService, DecodedPoster, FeedService, FixtureFeed,
    LiveFeedService, MediaService, OEmbedService, ProfileService, SuggestService, ThumbnailService,
    Url, decode_cover, open_memory_store,
};
#[cfg(feature = "window")]
use tiktok_app::{
    FeedMore, MediaCache, MediaPayload, MediaSource, SearchService, SocialService, StreamPump,
    UploadResult, UploadService,
};
#[cfg(any(feature = "window", test))]
use tiktok_app::{LibraryItemRecord, LibraryService, SessionCookie};
#[cfg(any(feature = "window", test))]
use tiktok_core::Barrier;
use tiktok_core::{AuthCapabilityMap, Capability, CapabilityMap, DefaultCapabilityMap};
use tiktok_media::{
    AudioOutputMode, Codec, DEFAULT_READY_FRAMES, Movie, OpenH264Backend, PlaybackEngine,
    PlayerOptions, Variant, VideoBackend, select_variant,
};
#[cfg(feature = "window")]
use tiktok_parser::SearchPage;
use tiktok_parser::{
    CommentPage, FeedPage, Item, ProfileHeader, parse_comments, parse_foryou_html,
    parse_profile_html, parse_suggestions,
};
use tiktok_ui::{
    CommentThread, CommentView, FeedCard, Language, NavMode, ProfileView, Route, Shell,
    SuggestionView, ThemeMode, state_for,
};
#[cfg(any(feature = "window", test))]
use tiktok_ui::{LibraryIntent, LibraryItemView};

#[cfg(feature = "window")]
use tiktok_platform::{AppPaths, InstanceLock, PlatformError};
#[cfg(feature = "window")]
use tiktok_ui::{
    CacheStatusUi, PlaybackAudioUi, PlaybackSourceUi, PlaybackUiSnapshot, SearchUserView,
    SocialIntent, UploadIntent,
};

const HELP: &str = "\
tiktok-rs — Phase 8 desktop shell (isolated WebView sign-in, persisted SQLite session, signed reads/mutations/upload, local library, streaming media cache)

USAGE:
    tiktok-rs [--offline] [--fixture <path>] [--media <path> | --no-media]
              [--seek <seconds>] [--paused] [--audio <auto|silent|off>] [--window]
              [--cache-budget-mib <n>]
    tiktok-rs --screenshot <out.png> [media/options]
    tiktok-rs --live-probe [--json]
    tiktok-rs --bench [--offline] [--fixture <path>]
    tiktok-rs --media-bench [--media <path>]
    tiktok-rs --memory-bench [--media <path>] [--items <n>]
    tiktok-rs --caps [--auth-map] [--json]
    tiktok-rs [--version] [--help]

OPTIONS:
    -V, --version        Print the workspace version and exit
    -h, --help           Print this help and exit
        --caps           Print the compiled-in capability table
        --auth-map       Describe the authenticated WebView capability map
        --json           Print the capability table or probe report as JSON
        --offline        Never open a socket; read saved fixtures and replay cached media
        --fixture <path> Read /foryou HTML from a file instead of the live edge
                         (default fixture path: tests/fixtures/web/foryou.body.txt)
        --live-probe     Bounded anonymous public read probe; prints redacted states
        --open-comments  Start with the read-only comment drawer open
        --window         Run the real desktop window (default when no action is given)
        --media <path>   Local MP4 to decode (overrides the live media stream)
        --no-media       Never decode video; keep the poster fallback
        --seek <seconds> Initial playback position (clamped to the clip duration)
        --paused         Start paused (with --seek, shows the seek preview frame)
        --audio <mode>   auto (default; null sink if no device), silent or off
        --cache-budget-mib <n>
                         On-disk media-cache budget in MiB (default 384)
        --bench          Headless egui frame-time bench at 1280x800; CI safe
        --media-bench    Headless open/decode/seek/switch bench; CI safe
                         (default clip: committed 0.5 s-GOP fixture; --media overrides)
        --memory-bench   Cycle N feed items headlessly and report real process RSS
                         (default --items 20; audio defaults to silent)
        --items <n>      Item count for --memory-bench (default 20)
        --screenshot <p> Capture one frame to <p> (requires the window feature)
        --route <path>   Initial route, e.g. /foryou, /profile/tiktok, /search/tiktok
        --theme <mode>   light (default) or dark
        --lang <lang>    vi (default) or en
        --nav <mode>     auto (default), expanded, rail or hidden
        --glass <on/off> Glass panels or the solid fallback (default on)
        --motion <mode>  full (default) or reduced
        --item <n>       Start the pager at item n (0-based)
        --frames <n>     Frames to wait before a screenshot (default 16)
        --size <WxH>     Window/screenshot size (default 1280x800, min 960x640)

The default run reads the live data plane directly from the edge: the public
anonymous surfaces (For You sample, covers, comments, profile header,
suggestions, oEmbed) work without an account, while Following, the profile
video grid, Like/Bookmark/Follow/Comment and MP4 upload require the explicit
isolated sign-in window. Captured TikTok session cookies are stored in the
local SQLite database and sent only to tiktok.com; signing still executes
TikTok's public webmssdk.js in QuickJS and the client never solves a CAPTCHA,
WAF challenge or rate limit. Use --offline or --fixture to read saved fixture
data explicitly. The active clip streams from the allow-listed CDN
progressively over HTTP Range requests: `ftyp`/`moov` metadata is parsed first
(a trailing `moov` is fetched from the tail), the first 1.5-2 MiB chunk starts
playback immediately, and the worker downloads sequential 1.5-2 MiB chunks
continuously from start to end until the whole file is buffered and cached (no
playback-buffer threshold). Seeking outside the buffered region temporarily
prioritizes the target keyframe chunk and then resumes filling the remaining
gaps. Up to five upcoming items prefetch covers and media in the background;
switching items cancels the old stream immediately. A fully streamed clip is
written atomically to a bounded least-recently-used disk cache. An expired URL
(403), challenge or malformed container replays the cached clip when available,
otherwise it shows a localized media error and the poster. `--offline` opens no
socket and can replay a cached clip; without a cached clip it shows the poster.
`--media <path>` explicitly plays a local MP4, labeled as a local file. AAC-LC,
HE-AAC and HE-AACv2 audio is decoded in-process and routed to the default output
device, or to a real-time null sink when no device is available (headless). The
audio clock drives video presentation; speed changes resample linearly. The
window feature carries the native UI, the isolated WebView sign-in window and
the native MP4 picker; --no-default-features builds headless.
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
    offline: bool,
    open_comments: bool,
    route: Option<Route>,
    theme: ThemeMode,
    language: Language,
    nav: NavMode,
    glass: bool,
    reduced: bool,
    item: Option<usize>,
    frames: u64,
    size: (u32, u32),
    media: Option<PathBuf>,
    no_media: bool,
    seek_s: Option<f64>,
    paused: bool,
    audio: AudioOutputMode,
    audio_explicit: bool,
    cache_budget_mib: u64,
    items: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            fixture: None,
            offline: false,
            open_comments: false,
            route: None,
            theme: ThemeMode::default(),
            language: Language::default(),
            nav: NavMode::Auto,
            glass: true,
            reduced: false,
            item: None,
            frames: 16,
            size: (1280, 800),
            media: None,
            no_media: false,
            seek_s: None,
            paused: false,
            audio: AudioOutputMode::Auto,
            audio_explicit: false,
            cache_budget_mib: 384,
            items: 20,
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
    let mut media_bench = false;
    let mut memory_bench = false;
    let mut live_probe = false;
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
            "--offline" => options.offline = true,
            "--open-comments" => options.open_comments = true,
            "--live-probe" => live_probe = true,
            "--window" => window = true,
            "--bench" => bench = true,
            "--media-bench" => media_bench = true,
            "--memory-bench" => memory_bench = true,
            "--no-media" => options.no_media = true,
            "--paused" => options.paused = true,
            "--audio" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    CliError::Usage("--audio requires auto, silent or off".to_owned())
                })?;
                options.audio = AudioOutputMode::parse(value).ok_or_else(|| {
                    CliError::Usage(format!(
                        "--audio expects auto, silent or off, got `{value}`"
                    ))
                })?;
                options.audio_explicit = true;
            }
            "--items" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--items requires a number".to_owned()))?;
                let count: usize = value
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid item count `{value}`")))?;
                if count == 0 {
                    return Err(CliError::Usage(
                        "--items expects a positive count".to_owned(),
                    ));
                }
                options.items = count;
            }
            "--cache-budget-mib" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    CliError::Usage("--cache-budget-mib requires a number".to_owned())
                })?;
                let mib: u64 = value
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid cache budget `{value}`")))?;
                if !(16..=4096).contains(&mib) {
                    return Err(CliError::Usage(format!(
                        "--cache-budget-mib expects 16..=4096, got `{value}`"
                    )));
                }
                options.cache_budget_mib = mib;
            }
            "--media" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--media requires a path".to_owned()))?;
                options.media = Some(PathBuf::from(path));
            }
            "--seek" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::Usage("--seek requires seconds".to_owned()))?;
                let seconds: f64 = value
                    .parse()
                    .map_err(|_| CliError::Usage(format!("invalid seek time `{value}`")))?;
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err(CliError::Usage(format!(
                        "--seek expects a non-negative number, got `{value}`"
                    )));
                }
                options.seek_s = Some(seconds);
            }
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

    if options.media.is_some() && options.no_media {
        return Err(CliError::Usage(
            "--media cannot be combined with --no-media".to_owned(),
        ));
    }

    if caps {
        if auth {
            print_caps(
                &AuthCapabilityMap,
                "auth-webview capability map — Phase 8 isolated window",
                json,
            )?;
        } else {
            print_caps(
                &DefaultCapabilityMap,
                "default capability map — Phase 8 desktop build",
                json,
            )?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    if live_probe {
        if options.offline {
            return Err(CliError::Usage(
                "--live-probe cannot be combined with --offline".to_owned(),
            ));
        }
        return live_probe_mode(options.language, json);
    }

    if memory_bench {
        if options.no_media {
            return Err(CliError::Usage(
                "--memory-bench requires a media file; drop --no-media".to_owned(),
            ));
        }
        return memory_bench_mode(&options);
    }

    if media_bench {
        if options.no_media {
            return Err(CliError::Usage(
                "--media-bench requires a media file; drop --no-media".to_owned(),
            ));
        }
        return media_bench_mode(&options);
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

/// Resolve an explicitly requested local MP4 (`--media`). Without `--media`
/// there is no automatic local clip: live streaming or replaying cached media
/// is used, and the poster stands in when neither is available. `--no-media`
/// disables video entirely, and an explicit `--media` path must exist.
fn local_media_candidate(options: &Options) -> Result<Option<PathBuf>, CliError> {
    if options.no_media {
        return Ok(None);
    }
    if let Some(path) = &options.media {
        if !path.is_file() {
            return Err(CliError::Failed(format!(
                "media file not found: {}",
                path.display()
            )));
        }
        return Ok(Some(path.clone()));
    }
    Ok(None)
}

/// The bench needs a deterministic clip whose GOP is short enough to measure
/// seek latency rather than a single long GOP. An explicit `--media` path
/// still wins, so the authorised source clip can be measured deliberately.
fn bench_media_candidate(options: &Options) -> Result<PathBuf, CliError> {
    if options.media.is_some() {
        return local_media_candidate(options)?
            .ok_or_else(|| CliError::Failed("no media file found for --media-bench".to_owned()));
    }
    if options.no_media {
        return Err(CliError::Failed(
            "--media-bench cannot run with --no-media".to_owned(),
        ));
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bench_fixture = manifest.join("../../tests/fixtures/media/testh264_seek.mp4");
    if bench_fixture.is_file() {
        return Ok(bench_fixture);
    }
    Err(CliError::Failed(
        "no media file found for --media-bench".to_owned(),
    ))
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
/// algorithm. The item's `create_time` is the only date source in the UI.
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

/// Project one UI feed card into the local SQLite library snapshot record. The
/// record starts with neutral user flags; the store preserves the persisted
/// flags on conflict and only refreshes the metadata snapshot.
#[cfg(any(feature = "window", test))]
fn library_record_from_card(card: &FeedCard) -> LibraryItemRecord {
    LibraryItemRecord {
        id: card.id.clone(),
        author_handle: card.author_handle.clone(),
        author_name: card.author_name.clone(),
        caption: card.caption.clone(),
        hashtags: card.hashtags.clone(),
        music: card.music.clone(),
        likes: card.likes,
        comments: card.comments,
        shares: card.shares,
        plays: card.plays,
        duration_s: card.duration_s,
        width: card.width,
        height: card.height,
        published: card.published.clone(),
        liked: false,
        bookmarked: false,
        saved_at: None,
        last_viewed_at: None,
        cached_at: None,
        view_count: 0,
    }
}

/// Project one persisted local library row back into the UI view model.
#[cfg(any(feature = "window", test))]
fn library_view_from_record(record: LibraryItemRecord) -> LibraryItemView {
    LibraryItemView {
        card: FeedCard {
            id: record.id,
            author_handle: record.author_handle,
            author_name: record.author_name,
            caption: record.caption,
            hashtags: record.hashtags,
            music: record.music,
            likes: record.likes,
            comments: record.comments,
            shares: record.shares,
            plays: record.plays,
            duration_s: record.duration_s,
            width: record.width,
            height: record.height,
            published: record.published,
        },
        liked: record.liked,
        bookmarked: record.bookmarked,
        saved_at: record.saved_at,
        last_viewed_at: record.last_viewed_at,
        cached_at: record.cached_at,
        view_count: record.view_count,
    }
}

/// Apply one local library intent to SQLite. Nothing is sent to a server.
#[cfg(any(feature = "window", test))]
fn apply_library_intent(
    library: &LibraryService,
    intent: LibraryIntent,
    now: u64,
) -> Result<(), AppError> {
    match intent {
        LibraryIntent::Viewed(card) => library.record_view(&library_record_from_card(&card), now),
        LibraryIntent::SetLiked { card, liked } => {
            library.set_liked(&library_record_from_card(&card), liked, now)
        }
        LibraryIntent::SetBookmarked { card, bookmarked } => {
            library.set_bookmarked(&library_record_from_card(&card), bookmarked, now)
        }
        LibraryIntent::ClearHistory => library.clear_history().map(|_| ()),
    }
}

/// Push the persisted saved/liked/history lists (and the local search results
/// for `query`, when on the search route) into the shell.
#[cfg(feature = "window")]
fn refresh_library_shell(shell: &mut Shell, library: &LibraryService, query: Option<&str>) {
    let (saved, liked, history) = match (library.saved(), library.liked(), library.history()) {
        (Ok(saved), Ok(liked), Ok(history)) => (saved, liked, history),
        (saved, liked, history) => {
            for error in [
                saved.as_ref().err(),
                liked.as_ref().err(),
                history.as_ref().err(),
            ]
            .into_iter()
            .flatten()
            {
                eprintln!(
                    "warning: local library read failed: {}",
                    error_category(error)
                );
            }
            return;
        }
    };
    shell.set_library(
        saved.into_iter().map(library_view_from_record).collect(),
        liked.into_iter().map(library_view_from_record).collect(),
        history.into_iter().map(library_view_from_record).collect(),
    );
    if let Some(query) = query {
        match library.search(query) {
            Ok(records) => shell.set_local_search_results(
                query.to_owned(),
                records.into_iter().map(library_view_from_record).collect(),
            ),
            Err(error) => eprintln!(
                "warning: local library search failed: {}",
                error_category(&error)
            ),
        }
    }
}

#[cfg(feature = "window")]
fn apply_options(
    shell: &mut Shell,
    options: &Options,
    path: &Path,
    instance: Option<String>,
    source: Option<String>,
) {
    shell.set_theme(options.theme);
    shell.set_language(options.language);
    shell.set_nav(options.nav);
    shell.set_glass_enabled(options.glass);
    shell.set_reduced_motion(options.reduced);
    if let Some(item) = options.item {
        shell.pager.jump_to(item);
    }
    if let Some(route) = &options.route {
        if let Route::Search(query) = route {
            shell.search_query = query.clone();
        }
        shell.navigate(route.clone());
    }
    shell.environment.fixture = Some(path.display().to_string());
    shell.environment.instance = instance;
    shell.environment.source = source;
    if let Ok(paths) = AppPaths::for_app("tiktok-rs") {
        shell.environment.data_dir = Some(paths.data_dir.display().to_string());
    }
}

// ---------------------------------------------------------------------------
// Phase 2: fixture/live read data for the shell
// ---------------------------------------------------------------------------

fn fixture_file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web")
        .join(name)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// The media service inputs collected during the read phase: an optional
/// identity-free client (absent offline), the selected URL per item and the
/// cover URL per item. The cache itself is opened once the window is created.
#[cfg(feature = "window")]
struct LoadedMedia {
    client: Option<AnonymousClient>,
    feed_client: Option<AnonymousClient>,
    urls: HashMap<String, String>,
    covers: HashMap<String, String>,
    allow_streaming: bool,
}

#[derive(Default)]
struct Loaded {
    cards: Vec<FeedCard>,
    feed_error: Option<String>,
    posters: Vec<(String, DecodedPoster)>,
    comment_thread: Option<CommentThread>,
    comments_error: Option<String>,
    profile: Option<ProfileView>,
    suggestions: Vec<SuggestionView>,
    suggestions_error: Option<String>,
    #[cfg(feature = "window")]
    media: Option<LoadedMedia>,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    source_note: Option<String>,
}

/// Redacted category for an app error. Never includes a URL, query, body or
/// cookie value; the probe and fallback notes use this string only.
fn error_category(error: &AppError) -> String {
    match error {
        AppError::Parse(_) => "parse-error".to_owned(),
        AppError::Io(_) => "io-error".to_owned(),
        AppError::Gated { capability, .. } => format!("gated:{capability:?}"),
        AppError::Blocked { barrier, .. } => format!("blocked:{}", barrier.id()),
        AppError::Transport { status } => format!("http:{status}"),
        AppError::RateLimited { retry_after } => match retry_after {
            Some(seconds) => format!("rate-limited:retry-after={seconds}s"),
            None => "rate-limited".to_owned(),
        },
        AppError::Network { message } => format!("network:{message}"),
        AppError::Policy(_) => "policy".to_owned(),
        AppError::Image(_) => "image-error".to_owned(),
        AppError::Empty => "empty".to_owned(),
        AppError::TooLarge { .. } => "too-large".to_owned(),
        AppError::Media(_) => "media-error".to_owned(),
        AppError::Cache(_) => "cache-error".to_owned(),
        AppError::Cancelled => "cancelled".to_owned(),
    }
}

/// Localized honest explanation for a failed public read. Uses categories only.
fn describe_error(error: &AppError, language: Language) -> String {
    let vi = matches!(language, Language::Vi);
    match error {
        AppError::Blocked { .. } => {
            if vi {
                "Bị chặn bởi thử thách WAF của edge (B1); client không giải thử thách.".to_owned()
            } else {
                "Blocked by the edge's WAF challenge (B1); the client does not solve it.".to_owned()
            }
        }
        AppError::RateLimited { retry_after } => {
            let hint = retry_after
                .map(|seconds| format!(" Retry-After={seconds}s."))
                .unwrap_or_default();
            if vi {
                format!("Bị giới hạn tần suất (HTTP 429).{hint}")
            } else {
                format!("Rate limited by the edge (HTTP 429).{hint}")
            }
        }
        AppError::Network { .. } => {
            if vi {
                "Lỗi kết nối mạng khi tải dữ liệu công khai (không thử lại).".to_owned()
            } else {
                "Network error: could not connect while loading public data (no retry).".to_owned()
            }
        }
        other => {
            let category = error_category(other);
            if vi {
                format!(
                    "Không tải được dữ liệu công khai ({category}). Dùng --offline cho fixture."
                )
            } else {
                format!("Could not load public data ({category}). Use --offline for fixtures.")
            }
        }
    }
}

/// Localized explanation for a failed live feed load. Network failures say so
/// directly and tell the user to check the connection and reopen the app.
#[cfg(feature = "window")]
fn describe_feed_error(error: &AppError, language: Language) -> String {
    match error {
        AppError::Network { .. } => match language {
            Language::Vi => {
                "Không có kết nối mạng: không tải được feed trực tuyến. Hãy kiểm tra kết nối rồi mở lại ứng dụng.".to_owned()
            }
            Language::En => {
                "No network connection: the live feed could not be loaded. Check your connection and reopen the app.".to_owned()
            }
        },
        other => describe_error(other, language),
    }
}

#[cfg(feature = "window")]
fn describe_empty_feed_error(language: Language) -> String {
    match language {
        Language::Vi => {
            "Feed trực tuyến không trả về mục nào. Hãy kiểm tra kết nối rồi mở lại ứng dụng."
                .to_owned()
        }
        Language::En => {
            "The live feed returned no items. Check your connection and reopen the app.".to_owned()
        }
    }
}

/// Localized explanation for an authenticated/signed action failure. Unlike
/// the public read helper, authentication failures never masquerade as a WAF
/// challenge, and raw service reasons (which may contain URLs or bodies) are
/// never shown.
#[cfg(any(feature = "window", test))]
fn describe_action_error(error: &AppError, language: Language) -> String {
    let vi = matches!(language, Language::Vi);
    match error {
        AppError::Blocked {
            barrier: Barrier::Authentication,
            ..
        } => {
            if vi {
                "Phiên đăng nhập TikTok chưa có hoặc đã hết hạn. Hãy đăng nhập lại bằng cửa sổ riêng tư."
                    .to_owned()
            } else {
                "The saved TikTok session is missing or expired. Sign in again through the isolated window."
                    .to_owned()
            }
        }
        AppError::Blocked { barrier, .. } => match barrier {
            Barrier::WafChallenge => {
                if vi {
                    "TikTok trả về thử thách WAF (B1); client không giải thử thách.".to_owned()
                } else {
                    "TikTok returned a WAF challenge (B1); the client does not solve it.".to_owned()
                }
            }
            Barrier::Attestation => {
                if vi {
                    "Yêu cầu ký của TikTok không được chấp nhận (B2).".to_owned()
                } else {
                    "TikTok rejected the signed request (B2).".to_owned()
                }
            }
            Barrier::Captcha => {
                if vi {
                    "TikTok yêu cầu CAPTCHA (B3); client không giải CAPTCHA.".to_owned()
                } else {
                    "TikTok requires a CAPTCHA (B3); the client does not solve it.".to_owned()
                }
            }
            Barrier::RateControl => {
                if vi {
                    "TikTok đang giới hạn tần suất thao tác (B5).".to_owned()
                } else {
                    "TikTok is rate limiting this action (B5).".to_owned()
                }
            }
            Barrier::Drm => {
                if vi {
                    "Nội dung được bảo vệ DRM (B6) và không khả dụng.".to_owned()
                } else {
                    "The content is DRM protected (B6) and unavailable.".to_owned()
                }
            }
            Barrier::GeoAge => {
                if vi {
                    "Nội dung bị giới hạn theo khu vực hoặc độ tuổi (B7).".to_owned()
                } else {
                    "The content is restricted by region or age (B7).".to_owned()
                }
            }
            Barrier::Authentication => unreachable!("handled above"),
        },
        AppError::RateLimited { retry_after } => {
            let hint = retry_after
                .map(|seconds| format!(" Retry-After={seconds}s."))
                .unwrap_or_default();
            if vi {
                format!("TikTok đang giới hạn tần suất (HTTP 429).{hint}")
            } else {
                format!("TikTok rate limited the action (HTTP 429).{hint}")
            }
        }
        AppError::Network { .. } => {
            if vi {
                "Lỗi kết nối mạng: không thể gửi thao tác tới TikTok (không thử lại).".to_owned()
            } else {
                "Network error: the action could not reach TikTok (no retry).".to_owned()
            }
        }
        AppError::Policy(_) => {
            if vi {
                "Yêu cầu bị từ chối theo chính sách. Kiểm tra phiên đăng nhập và dữ liệu nhập rồi thử lại."
                    .to_owned()
            } else {
                "The request was rejected by policy. Check the session and input, then try again."
                    .to_owned()
            }
        }
        AppError::Io(_) => {
            if vi {
                "Lỗi cục bộ khi mở cửa sổ hoặc lưu dữ liệu.".to_owned()
            } else {
                "A local error occurred while opening the window or saving data.".to_owned()
            }
        }
        AppError::Parse(_) => {
            if vi {
                "Phản hồi từ TikTok không hợp lệ.".to_owned()
            } else {
                "TikTok returned an invalid response.".to_owned()
            }
        }
        AppError::Transport { status } => {
            if vi {
                format!("TikTok trả về lỗi HTTP {status}.")
            } else {
                format!("TikTok returned HTTP {status}.")
            }
        }
        AppError::Gated { capability, .. } => {
            if vi {
                format!("Tính năng {capability:?} chưa khả dụng trong bản này.")
            } else {
                format!("{capability:?} is not available in this build.")
            }
        }
        AppError::Empty => {
            if vi {
                "TikTok trả về phản hồi rỗng.".to_owned()
            } else {
                "TikTok returned an empty response.".to_owned()
            }
        }
        AppError::TooLarge { .. } => {
            if vi {
                "Phản hồi từ TikTok quá lớn.".to_owned()
            } else {
                "The TikTok response was too large.".to_owned()
            }
        }
        _ => {
            if vi {
                "Không hoàn tất được thao tác với TikTok.".to_owned()
            } else {
                "The TikTok action could not be completed.".to_owned()
            }
        }
    }
}

#[cfg(any(feature = "window", test))]
fn describe_login_error(error: &AppError, language: Language) -> String {
    let vi = matches!(language, Language::Vi);
    match error {
        AppError::Policy(_) => {
            if vi {
                "Cửa sổ đăng nhập không trả về phiên TikTok hợp lệ.".to_owned()
            } else {
                "The sign-in window did not return a valid TikTok session.".to_owned()
            }
        }
        AppError::Io(_) => {
            if vi {
                "Không mở được cửa sổ đăng nhập hoặc không lưu được phiên đăng nhập.".to_owned()
            } else {
                "Could not open the sign-in window or save the session.".to_owned()
            }
        }
        other => describe_action_error(other, language),
    }
}

/// Names of the authenticated session cookies the isolated WebView must expose
/// before the window closes itself and the session is persisted.
#[cfg(any(feature = "window", test))]
const SESSION_AUTH_COOKIE_NAMES: [&str; 3] = ["sessionid", "sid_tt", "uid_tt"];

#[cfg(any(feature = "window", test))]
const SESSION_COOKIE_NAME_MAX_BYTES: usize = 128;

#[cfg(any(feature = "window", test))]
const SESSION_COOKIE_VALUE_MAX_BYTES: usize = 4096;

#[cfg(any(feature = "window", test))]
const SESSION_COOKIE_PATH_MAX_BYTES: usize = 512;

#[cfg(any(feature = "window", test))]
fn valid_session_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= SESSION_COOKIE_NAME_MAX_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

#[cfg(any(feature = "window", test))]
fn valid_session_cookie_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= SESSION_COOKIE_VALUE_MAX_BYTES
        && value
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte) && byte != b';' && byte != b',')
}

/// Keep only `tiktok.com` and its subdomains. A missing/empty domain (a
/// host-only cookie from the WebView) maps to `tiktok.com`. The stored value
/// is lowercase and has no leading dot.
#[cfg(any(feature = "window", test))]
fn normalize_session_cookie_domain(domain: Option<&str>) -> Option<String> {
    let raw = domain.unwrap_or("tiktok.com").trim();
    let raw = raw.trim_start_matches('.').to_ascii_lowercase();
    let raw = raw.trim_end_matches('.');
    if raw.is_empty() {
        return Some("tiktok.com".to_owned());
    }
    if raw != "tiktok.com" && !raw.ends_with(".tiktok.com") {
        return None;
    }
    if raw.len() > 253 {
        return None;
    }
    if !raw.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        return None;
    }
    Some(raw.to_owned())
}

#[cfg(any(feature = "window", test))]
fn session_cookie_path(path: Option<&str>) -> String {
    let value = path.unwrap_or("/").trim();
    if !value.is_empty()
        && value.len() <= SESSION_COOKIE_PATH_MAX_BYTES
        && value.starts_with('/')
        && value
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte) && byte != b';' && byte != b',')
    {
        value.to_owned()
    } else {
        "/".to_owned()
    }
}

#[cfg(any(feature = "window", test))]
#[allow(clippy::too_many_arguments)]
fn session_cookie_from_parts(
    name: &str,
    value: &str,
    domain: Option<&str>,
    path: Option<&str>,
    secure: bool,
    http_only: bool,
    expires_at: Option<u64>,
    now: u64,
) -> Option<SessionCookie> {
    if !valid_session_cookie_name(name) || !valid_session_cookie_value(value) {
        return None;
    }
    let domain = normalize_session_cookie_domain(domain)?;
    if expires_at.is_some_and(|expires| expires <= now) {
        return None;
    }
    Some(SessionCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain,
        path: session_cookie_path(path),
        secure,
        http_only,
        expires_at,
    })
}

#[cfg(any(feature = "window", test))]
fn session_cookies_signed_in(cookies: &[SessionCookie]) -> bool {
    cookies.iter().any(|cookie| {
        !cookie.value.is_empty() && SESSION_AUTH_COOKIE_NAMES.contains(&cookie.name.as_str())
    })
}

#[cfg(feature = "window")]
fn session_cookies_from_wry(
    cookies: &[wry::cookie::Cookie<'static>],
    now: u64,
) -> Vec<SessionCookie> {
    let mut out: Vec<SessionCookie> = Vec::with_capacity(cookies.len());
    for cookie in cookies {
        let expires_at = match cookie.expires_datetime() {
            Some(expires) => {
                let timestamp = expires.unix_timestamp();
                if timestamp <= 0 {
                    continue;
                }
                Some(timestamp as u64)
            }
            None => None,
        };
        let Some(session) = session_cookie_from_parts(
            cookie.name(),
            cookie.value(),
            cookie.domain(),
            cookie.path(),
            cookie.secure().unwrap_or(false),
            cookie.http_only().unwrap_or(false),
            expires_at,
            now,
        ) else {
            continue;
        };
        if let Some(existing) = out
            .iter_mut()
            .find(|existing| existing.name == session.name)
        {
            *existing = session;
        } else {
            out.push(session);
        }
    }
    out
}

fn load_fixture_page(path: &Path) -> Result<FeedPage, AppError> {
    let service = FeedService::new(
        Box::new(FixtureFeed::new(path)),
        Box::new(DefaultCapabilityMap),
    );
    service.load()
}

#[cfg(feature = "window")]
fn describe_offline_comments(language: Language) -> String {
    match language {
        Language::Vi => {
            "Chế độ ngoại tuyến không tải bình luận từ mạng; chỉ hiển thị bình luận đã có trên thiết bị."
                .to_owned()
        }
        Language::En => {
            "Offline mode does not fetch comments from the network; only locally available comments are shown."
                .to_owned()
        }
    }
}

fn comment_thread_from_page(item_id: &str, page: &CommentPage) -> CommentThread {
    let comments = page
        .comments
        .iter()
        .map(|comment| {
            let author = if !comment.user.unique_id.trim().is_empty() {
                comment.user.unique_id.trim().to_owned()
            } else if !comment.user.nickname.trim().is_empty() {
                comment.user.nickname.trim().to_owned()
            } else {
                "unknown".to_owned()
            };
            CommentView {
                author: keep_glyphs(&author, true),
                text: keep_glyphs(&comment.text, true),
                likes: comment.digg_count,
                replies: comment.reply_comment_total,
            }
        })
        .collect();
    CommentThread {
        item_id: item_id.to_owned(),
        total: page.total,
        comments,
    }
}

fn profile_view_from_header(header: ProfileHeader, fallback_handle: &str) -> ProfileView {
    let author = header.author;
    let user_id = author.id.trim().to_owned();
    let sec_uid = author.sec_uid.as_deref().unwrap_or("").trim().to_owned();
    let handle = {
        let value = author.unique_id.trim().trim_start_matches('@');
        if value.is_empty() {
            fallback_handle.to_owned()
        } else {
            value.to_owned()
        }
    };
    ProfileView {
        handle,
        user_id,
        sec_uid,
        nickname: keep_glyphs(author.nickname.trim(), true),
        verified: author.verified,
        signature: keep_glyphs(author.signature.trim(), true),
        followers: header.follower_count,
        following: header.following_count,
        likes: header.likes_count,
        videos: header.video_count,
    }
}

fn suggestion_views(page: tiktok_parser::SuggestionPage) -> Vec<SuggestionView> {
    page.suggestions
        .into_iter()
        .filter_map(|suggestion| {
            let word = keep_glyphs(suggestion.word.trim(), true);
            if word.is_empty() {
                None
            } else {
                Some(SuggestionView {
                    word,
                    group_id: suggestion.group_id,
                })
            }
        })
        .collect()
}

fn load_offline_profile() -> Option<ProfileView> {
    let html = std::fs::read_to_string(fixture_file("profile_tiktok.body.txt")).ok()?;
    let header = parse_profile_html(&html).ok()?;
    Some(profile_view_from_header(header, "tiktok"))
}

fn load_offline_suggestions() -> Result<Vec<SuggestionView>, AppError> {
    let body = std::fs::read_to_string(fixture_file("api/suggest_cat.json"))
        .map_err(|_| AppError::Io("suggestion fixture unavailable".to_owned()))?;
    let page = parse_suggestions(&body)?;
    Ok(suggestion_views(page))
}

fn load_offline_poster() -> Option<DecodedPoster> {
    let bytes = std::fs::read(fixture_file("thumb_sample.png")).ok()?;
    decode_cover(&bytes).ok()
}

fn cover_url(item: &Item) -> Option<&str> {
    item.video
        .origin_cover
        .as_deref()
        .or(item.video.cover.as_deref())
        .or(item.video.dynamic_cover.as_deref())
        .or(item.video.share_cover.as_deref())
}

/// Selected progressive media URL for one item: highest H.264 variant within
/// the 1080 cap from `bitrateInfo`, else the item's `play_addr`. Returns none
/// when the item carries no URL; never synthesizes or signs one.
fn selected_media_url(item: &Item) -> Option<String> {
    let variants: Vec<Variant> = item
        .video
        .bitrate_info
        .iter()
        .filter_map(|info| {
            let url = info.first_url()?;
            let address = info.play_addr.as_ref();
            Some(Variant::new(
                url,
                address.map_or(item.video.width, |addr| addr.width),
                address.map_or(item.video.height, |addr| addr.height),
                info.bitrate,
                info.codec_type
                    .as_deref()
                    .map(Codec::from_wire)
                    .unwrap_or(Codec::Unknown),
                info.gear_name.clone(),
            ))
        })
        .collect();
    if let Some(best) = select_variant(&variants, 1080) {
        return Some(best.url.clone());
    }
    item.video
        .play_addr
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
}

/// Item id → selected progressive media URL for the whole page.
#[cfg(feature = "window")]
fn media_urls(page: &FeedPage) -> HashMap<String, String> {
    page.items
        .iter()
        .filter_map(|item| selected_media_url(item).map(|url| (item.id.clone(), url)))
        .collect()
}

/// Item id → cover URL for the whole page.
#[cfg(feature = "window")]
fn cover_urls(page: &FeedPage) -> HashMap<String, String> {
    page.items
        .iter()
        .filter_map(|item| cover_url(item).map(|url| (item.id.clone(), url.to_owned())))
        .collect()
}

/// Load the deterministic fixture session. This never opens a socket and
/// never touches the on-disk store.
fn load_offline_data(options: &Options) -> Loaded {
    let path = fixture_path(options);
    let mut loaded = Loaded {
        source_note: Some("fixtures (offline; no network)".to_owned()),
        ..Default::default()
    };
    let page = match load_fixture_page(&path) {
        Ok(page) => page,
        Err(error) => {
            loaded.feed_error = Some(error.to_string());
            return loaded;
        }
    };
    loaded.cards = page.items.iter().map(card_from_item).collect();
    if let Some(first) = page.items.first() {
        if let Some(poster) = load_offline_poster() {
            loaded.posters.push((first.id.clone(), poster));
        }
        match std::fs::read_to_string(fixture_file("api/comment_list_1.json")) {
            Ok(body) => match parse_comments(&body) {
                Ok(comments) => {
                    loaded.comment_thread = Some(comment_thread_from_page(&first.id, &comments));
                }
                Err(error) => {
                    loaded.comments_error = Some(describe_error(
                        &AppError::Io(format!(
                            "comment fixture parse: {}",
                            error_category(&AppError::Parse(error))
                        )),
                        options.language,
                    ));
                }
            },
            Err(_) => {
                loaded.comments_error = Some(describe_error(
                    &AppError::Io("comment fixture unavailable".to_owned()),
                    options.language,
                ));
            }
        }
    }
    loaded.profile = load_offline_profile();
    match load_offline_suggestions() {
        Ok(suggestions) if !suggestions.is_empty() => loaded.suggestions = suggestions,
        Ok(_) => {
            loaded.suggestions_error = Some(describe_error(&AppError::Empty, options.language));
        }
        Err(error) => {
            loaded.suggestions_error = Some(describe_error(&error, options.language));
        }
    }
    // The cache is opened by `run_window`; offline only ever reads from it.
    #[cfg(feature = "window")]
    {
        loaded.media = Some(LoadedMedia {
            client: None,
            feed_client: None,
            urls: media_urls(&page),
            covers: cover_urls(&page),
            allow_streaming: false,
        });
    }
    loaded
}

fn open_client_store() -> (Option<tiktok_app::Store>, &'static str) {
    #[cfg(feature = "window")]
    if let Ok(paths) = AppPaths::for_app("tiktok-rs") {
        if let Err(error) = paths.ensure_dirs() {
            eprintln!("warning: cannot create app-data directories: {error}");
        }
        match tiktok_app::open_store(paths.database()) {
            Ok(store) => return (Some(store), "sqlite"),
            Err(error) => {
                eprintln!(
                    "warning: persistent store unavailable: {}",
                    error_category(&error)
                );
            }
        }
    }
    match open_memory_store() {
        Ok(store) => (Some(store), "memory"),
        Err(error) => {
            eprintln!(
                "warning: memory store unavailable: {}",
                error_category(&error)
            );
            (None, "none")
        }
    }
}

/// Open the bounded on-disk media cache on its own SQLite connection to the
/// app-data database. A failure is not fatal: streaming still works uncached.
#[cfg(feature = "window")]
fn media_cache_budget_bytes(mib: u64) -> u64 {
    mib.saturating_mul(1024 * 1024)
}

#[cfg(feature = "window")]
fn open_media_cache(budget_mib: u64) -> Option<Arc<Mutex<MediaCache>>> {
    let paths = match AppPaths::for_app("tiktok-rs") {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("warning: media cache paths unavailable: {error}");
            return None;
        }
    };
    if let Err(error) = paths.ensure_dirs() {
        eprintln!("warning: cannot create app-data directories: {error}");
    }
    let root = paths.cache_dir.join("media");
    match MediaCache::open(
        paths.database(),
        &root,
        media_cache_budget_bytes(budget_mib),
    ) {
        Ok(cache) => Some(Arc::new(Mutex::new(cache))),
        Err(error) => {
            eprintln!("warning: media cache unavailable: {error}");
            None
        }
    }
}

/// Load the default anonymous session from the live edge. A connection or edge
/// failure returns an empty session with a localized feed error; it never
/// substitutes saved fixtures. The note records redacted per-surface
/// categories and is shown in Settings.
#[cfg(feature = "window")]
async fn load_live_data(options: &Options) -> Loaded {
    let (store, _) = open_client_store();
    match AnonymousClient::new(store) {
        Ok(client) => load_live_data_with_client(client, options).await,
        Err(error) => {
            let mut loaded = Loaded {
                source_note: Some(format!(
                    "live read: client=error({}); no fixture fallback",
                    error_category(&error)
                )),
                ..Default::default()
            };
            loaded.feed_error = Some(describe_error(&error, options.language));
            loaded
        }
    }
}

/// Live read with an injected client, so tests can verify offline behavior
/// against a closed loopback port without touching the external network.
#[cfg(feature = "window")]
async fn load_live_data_with_client(client: AnonymousClient, options: &Options) -> Loaded {
    let mut loaded = Loaded::default();
    let mut notes: Vec<String> = Vec::new();
    let map = || Box::new(DefaultCapabilityMap) as Box<dyn CapabilityMap>;

    let page = match LiveFeedService::new(client.clone(), map()).load().await {
        Ok(page) if !page.items.is_empty() => {
            notes.push("feed=live".to_owned());
            page
        }
        Ok(_) => {
            loaded.feed_error = Some(describe_empty_feed_error(options.language));
            loaded.source_note = Some("live read: feed=empty-live; no fixture fallback".to_owned());
            return loaded;
        }
        Err(error) => {
            loaded.feed_error = Some(describe_feed_error(&error, options.language));
            loaded.source_note = Some(format!(
                "live read: feed=error({}); no fixture fallback",
                error_category(&error)
            ));
            return loaded;
        }
    };
    loaded.cards = page.items.iter().map(card_from_item).collect();
    loaded.media = Some(LoadedMedia {
        client: Some(client.clone()),
        feed_client: Some(client.clone()),
        urls: media_urls(&page),
        covers: cover_urls(&page),
        allow_streaming: !options.no_media && options.media.is_none(),
    });

    let thumbnails = ThumbnailService::new(client.clone());
    let now = unix_now();
    let mut ok = 0usize;
    let mut attempted = 0usize;
    for item in page.items.iter().take(2) {
        let Some(url) = cover_url(item) else {
            continue;
        };
        attempted += 1;
        match thumbnails.fetch_cover(url, now).await {
            Ok(poster) => {
                loaded.posters.push((item.id.clone(), poster));
                ok += 1;
            }
            Err(error) => {
                notes.push(format!("cover=error({})", error_category(&error)));
            }
        }
    }
    notes.push(format!("covers={ok}/{attempted}"));
    if options.no_media {
        notes.push("media=disabled".to_owned());
    } else if options.media.is_some() {
        notes.push("media=explicit-local".to_owned());
    } else {
        notes.push("media=runtime".to_owned());
    }

    notes.push("comments=on-demand".to_owned());
    let profile_service = ProfileService::new(client.clone());
    let mut profile_header: Option<ProfileHeader> = None;
    if client.is_signed_in() {
        match profile_service.load_detail("tiktok").await {
            Ok(header) => {
                notes.push("profile=live-detail".to_owned());
                profile_header = Some(header);
            }
            Err(error) => {
                notes.push(format!("profile=detail-error({})", error_category(&error)));
            }
        }
    }
    if profile_header.is_none() {
        match profile_service.load_header("tiktok").await {
            Ok(header) => {
                notes.push("profile=live".to_owned());
                profile_header = Some(header);
            }
            Err(error) => {
                notes.push(format!("profile=fixture({})", error_category(&error)));
            }
        }
    }
    match profile_header {
        Some(header) => loaded.profile = Some(profile_view_from_header(header, "tiktok")),
        None => loaded.profile = load_offline_profile(),
    }

    match SuggestService::new(client.clone(), map())
        .load("tiktok")
        .await
    {
        Ok(page) if !page.suggestions.is_empty() => {
            loaded.suggestions = suggestion_views(page);
            notes.push("suggestions=live".to_owned());
        }
        Ok(_) => {
            notes.push("suggestions=fixture(empty-live)".to_owned());
            match load_offline_suggestions() {
                Ok(suggestions) => loaded.suggestions = suggestions,
                Err(error) => {
                    loaded.suggestions_error = Some(describe_error(&error, options.language));
                }
            }
        }
        Err(error) => {
            notes.push(format!("suggestions=fixture({})", error_category(&error)));
            match load_offline_suggestions() {
                Ok(suggestions) => loaded.suggestions = suggestions,
                Err(fallback) => {
                    loaded.suggestions_error = Some(describe_error(&fallback, options.language));
                }
            }
        }
    }
    if loaded.suggestions.is_empty() && loaded.suggestions_error.is_none() {
        loaded.suggestions_error = Some(describe_error(&AppError::Empty, options.language));
    }

    loaded.source_note = Some(format!("live read: {}", notes.join("; ")));
    loaded
}

#[cfg(feature = "window")]
fn load_data(options: &Options) -> Result<Loaded, CliError> {
    if options.offline || options.fixture.is_some() {
        return Ok(load_offline_data(options));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| CliError::Failed(format!("async runtime: {error}")))?;
    Ok(runtime.block_on(load_live_data(options)))
}

// ---------------------------------------------------------------------------
// Phase 2: bounded, redacted live probe
// ---------------------------------------------------------------------------

async fn live_probe_report(options: &Options) -> serde_json::Value {
    let mut report = serde_json::Map::new();
    let (store, store_kind) = open_client_store();
    report.insert("store".to_owned(), serde_json::json!(store_kind));
    let client = match AnonymousClient::new(store) {
        Ok(client) => client,
        Err(error) => {
            report.insert(
                "client".to_owned(),
                serde_json::json!(error_category(&error)),
            );
            return serde_json::Value::Object(report);
        }
    };
    report.insert("client".to_owned(), serde_json::json!("ok"));
    let map = || Box::new(DefaultCapabilityMap) as Box<dyn CapabilityMap>;

    let live_page = match LiveFeedService::new(client.clone(), map()).load().await {
        Ok(page) => {
            report.insert(
                "feed".to_owned(),
                serde_json::json!({
                    "state": "ok",
                    "items": page.items.len(),
                    "first_item_id": page.items.first().map(|item| item.id.clone()),
                }),
            );
            Some(page)
        }
        Err(error) => {
            report.insert(
                "feed".to_owned(),
                serde_json::json!({ "state": error_category(&error) }),
            );
            None
        }
    };

    let saved_identity = client
        .store()
        .map(|store| {
            let guard = store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tiktok_app::load_anonymous_identity(&guard).is_some()
        })
        .unwrap_or(false);
    report.insert(
        "identity".to_owned(),
        serde_json::json!({
            "captured": client.identity().is_some(),
            "saved": saved_identity,
        }),
    );

    let fixture_page = load_fixture_page(&fixture_path(options)).ok();
    let first_item = live_page
        .as_ref()
        .and_then(|page| page.items.first())
        .or_else(|| fixture_page.as_ref().and_then(|page| page.items.first()));
    let item_source = if live_page.is_some() {
        "live-feed"
    } else {
        "fixture-feed"
    };

    if let Some(item) = first_item {
        if let Some(url) = cover_url(item) {
            let thumbnails = ThumbnailService::new(client.clone());
            report.insert(
                "thumbnail".to_owned(),
                match thumbnails.fetch_cover(url, unix_now()).await {
                    Ok(poster) => serde_json::json!({
                        "state": "ok",
                        "source": item_source,
                        "width": poster.width,
                        "height": poster.height,
                    }),
                    Err(error) => serde_json::json!({
                        "state": error_category(&error),
                        "source": item_source,
                    }),
                },
            );
        } else {
            report.insert(
                "thumbnail".to_owned(),
                serde_json::json!({ "state": "no-cover-url", "source": item_source }),
            );
        }

        report.insert(
            "media".to_owned(),
            probe_media(&client, item, item_source).await,
        );

        report.insert(
            "comments".to_owned(),
            match CommentService::new(client.clone(), map())
                .load_page(&item.id, None)
                .await
            {
                Ok(page) => serde_json::json!({
                    "state": "ok",
                    "item_source": item_source,
                    "total": page.total,
                    "returned": page.comments.len(),
                    "has_more": page.has_more,
                }),
                Err(error) => serde_json::json!({
                    "state": error_category(&error),
                    "item_source": item_source,
                }),
            },
        );

        let handle = {
            let raw = item.author.unique_id.trim().trim_start_matches('@');
            if !raw.is_empty()
                && raw
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            {
                raw
            } else {
                "tiktok"
            }
        };
        let target = Url::parse(&format!(
            "https://www.tiktok.com/@{handle}/video/{}",
            item.id
        ));
        report.insert(
            "oembed".to_owned(),
            match target {
                Ok(target) => match OEmbedService::new(client.clone(), map())
                    .load(&target)
                    .await
                {
                    Ok(metadata) => serde_json::json!({
                        "state": "ok",
                        "width": metadata.width,
                        "height": metadata.height,
                        "has_embed_product_id": metadata.embed_product_id.is_some(),
                    }),
                    Err(error) => serde_json::json!({ "state": error_category(&error) }),
                },
                Err(_) => serde_json::json!({ "state": "bad-target-url" }),
            },
        );
    } else {
        for key in ["thumbnail", "comments", "oembed"] {
            report.insert(key.to_owned(), serde_json::json!({ "state": "no-item" }));
        }
    }

    report.insert(
        "profile".to_owned(),
        match ProfileService::new(client.clone())
            .load_header("tiktok")
            .await
        {
            Ok(header) => serde_json::json!({
                "state": "ok",
                "verified": header.author.verified,
                "followers": header.follower_count,
                "following": header.following_count,
                "likes": header.likes_count,
                "videos": header.video_count,
            }),
            Err(error) => serde_json::json!({ "state": error_category(&error) }),
        },
    );

    report.insert(
        "suggestions".to_owned(),
        match SuggestService::new(client.clone(), map())
            .load("tiktok")
            .await
        {
            Ok(page) => serde_json::json!({
                "state": "ok",
                "count": page.suggestions.len(),
            }),
            Err(error) => serde_json::json!({ "state": error_category(&error) }),
        },
    );

    serde_json::Value::Object(report)
}

/// Bounded media probe: stream the first item's selected variant through the
/// same allow-listed, byte-capped client the window uses. The report carries no
/// URL, host or query, only state, origin, bytes and latency.
async fn probe_media(
    client: &AnonymousClient,
    item: &Item,
    item_source: &str,
) -> serde_json::Value {
    let Some(url) = selected_media_url(item) else {
        return serde_json::json!({ "state": "no-media-url", "source": item_source });
    };
    let started = Instant::now();
    let outcome = MediaService::new(client.clone(), None)
        .load(&item.id, &url, unix_now(), &AtomicBool::new(false))
        .await;
    let ms = (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    match outcome {
        Ok(payload) => serde_json::json!({
            "state": "ok",
            "source": item_source,
            "origin": payload.source.tag(),
            "bytes": payload.len(),
            "ms": ms,
        }),
        Err(error) => serde_json::json!({
            "state": error_category(&error),
            "source": item_source,
            "ms": ms,
        }),
    }
}

fn live_probe_mode(language: Language, json: bool) -> Result<ExitCode, CliError> {
    let options = Options {
        language,
        ..Default::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| CliError::Failed(format!("async runtime: {error}")))?;
    let report = runtime.block_on(live_probe_report(&options));
    if json {
        let text = serde_json::to_string_pretty(&report)
            .map_err(|error| CliError::Failed(error.to_string()))?;
        println!("{text}");
    } else {
        println!("live-probe=anonymous (redacted: no URLs, queries or cookie values)");
        for key in [
            "store",
            "client",
            "feed",
            "identity",
            "thumbnail",
            "media",
            "comments",
            "oembed",
            "profile",
            "suggestions",
        ] {
            if let Some(value) = report.get(key) {
                let compact = serde_json::to_string(value)
                    .map_err(|error| CliError::Failed(error.to_string()))?;
                println!("{key}={compact}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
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

/// Window icon embedded at build time. The artwork is downscaled to 256 px so
/// the binary keeps a small frame; a decode failure simply leaves the platform
/// default icon in place.
#[cfg(feature = "window")]
fn app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../assets/icon/icon-256.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let pixels = &buffer[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        _ => return None,
    };
    Some(egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}

#[cfg(feature = "window")]
fn run_window(options: &Options, screenshot: Option<PathBuf>) -> Result<ExitCode, CliError> {
    let is_screenshot = screenshot.is_some();
    let local_media = local_media_candidate(options)?;
    let path = fixture_path(options);
    let loaded = load_data(options)?;
    // Keep a persistent client for sign-in, session persistence, signed reads,
    // mutations and upload. Live runs share the media/feed client (and its
    // auth-cookie slot); screenshots and offline/fixture runs use an in-memory
    // client so captures and fixture demos never mutate the real session.
    let memory_app_client = || {
        open_memory_store()
            .ok()
            .and_then(|store| AnonymousClient::new(Some(store)).ok())
    };
    let app_client = if is_screenshot || options.offline || options.fixture.is_some() {
        memory_app_client()
    } else {
        loaded
            .media
            .as_ref()
            .and_then(|media| media.feed_client.clone())
            .or_else(|| {
                let (store, _) = open_client_store();
                AnonymousClient::new(store).ok()
            })
            .or_else(memory_app_client)
    };
    let (media_service, feed_client, media_urls, media_covers, allow_streaming) = match loaded.media
    {
        Some(LoadedMedia {
            client,
            feed_client,
            urls,
            covers,
            allow_streaming,
        }) => {
            let cache = open_media_cache(options.cache_budget_mib);
            let service = match client {
                Some(client) => MediaService::new(client, cache),
                None => MediaService::cache_only(cache),
            };
            (service, feed_client, urls, covers, allow_streaming)
        }
        None => {
            let cache = open_media_cache(options.cache_budget_mib);
            (
                MediaService::cache_only(cache),
                None,
                HashMap::new(),
                HashMap::new(),
                false,
            )
        }
    };
    let media_setup = MediaSetup {
        service: media_service,
        feed_client,
        urls: media_urls,
        covers: media_covers,
        allow_streaming,
        allow_cached: !options.no_media
            && options.media.is_none()
            && (options.offline || options.fixture.is_none()),
    };
    let mut shell = Shell::new(loaded.cards);
    shell.feed_error = loaded.feed_error;
    for (id, poster) in &loaded.posters {
        shell.set_card_poster(id, poster.width, poster.height, poster.rgba.clone());
    }
    let mut comment_cache: HashMap<String, CommentThread> = HashMap::new();
    if let Some(thread) = loaded.comment_thread {
        comment_cache.insert(thread.item_id.clone(), thread.clone());
        shell.set_comment_thread(thread);
    }
    if let Some(error) = loaded.comments_error {
        shell.set_comments_error(error);
    }
    if let Some(profile) = loaded.profile {
        shell.set_profile(profile);
    }
    if !loaded.suggestions.is_empty() {
        shell.set_suggestions(loaded.suggestions);
    }
    if let Some(error) = loaded.suggestions_error {
        shell.set_suggestions_error(error);
    }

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
    apply_options(&mut shell, options, &path, instance, loaded.source_note);
    if options.open_comments {
        shell.comments_open = true;
    }
    if options.paused {
        shell.playing = false;
    }

    // The local library lives in the app-data SQLite database. Screenshots use
    // an in-memory store so capturing docs never mutates real saved items or
    // watch history; a persistent-store failure falls back to memory too.
    let library = if is_screenshot {
        open_memory_store().ok().map(LibraryService::new)
    } else {
        match AppPaths::for_app("tiktok-rs") {
            Ok(paths) => {
                if let Err(error) = paths.ensure_dirs() {
                    eprintln!("warning: cannot create app-data directories: {error}");
                }
                match tiktok_app::open_store(paths.database()) {
                    Ok(store) => Some(LibraryService::new(store)),
                    Err(error) => {
                        eprintln!(
                            "warning: local library store unavailable: {}",
                            error_category(&error)
                        );
                        open_memory_store().ok().map(LibraryService::new)
                    }
                }
            }
            Err(error) => {
                eprintln!("warning: local library paths unavailable: {error}");
                open_memory_store().ok().map(LibraryService::new)
            }
        }
    };

    let screenshot_job = screenshot.map(|path| ScreenshotJob {
        path,
        warmup: options.frames.max(2),
        frames: 0,
        requested: false,
        started: Instant::now(),
        wait_pts_ms: options
            .seek_s
            .map(|seconds| (seconds.max(0.0) * 1000.0).round() as i64),
        done: Arc::new(AtomicBool::new(false)),
        failed: Arc::new(AtomicBool::new(false)),
    });
    let failed = screenshot_job.as_ref().map(|job| Arc::clone(&job.failed));

    let signed_in = app_client
        .as_ref()
        .is_some_and(|client| client.is_signed_in());
    shell.set_signed_in(signed_in);
    let (app_tx, app_rx) = mpsc::channel();

    let mut app = WindowApp {
        shell,
        screenshot: screenshot_job,
        media: MediaRuntime::new(
            local_media,
            media_setup,
            options.seek_s,
            options.audio,
            options.language,
        ),
        library,
        last_search_query: None,
        marked_cached: HashSet::new(),
        app_client,
        app_tx,
        app_rx,
        session_epoch: 0,
        login_active: false,
        logout_active: false,
        following_active: false,
        following_more_active: false,
        profile_request_seq: 0,
        search_request_seq: 0,
        comments_request_seq: 0,
        comment_cache,
        offline_mode: options.offline || options.fixture.is_some(),
        social_queue: VecDeque::new(),
        social_active: false,
        upload_active: false,
    };
    app.refresh_library();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("tiktok-rs — Phase 8")
        .with_inner_size([options.size.0 as f32, options.size.1 as f32])
        .with_min_inner_size([960.0, 640.0])
        .with_decorations(false);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let native_options = eframe::NativeOptions {
        viewport,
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
    started: Instant,
    wait_pts_ms: Option<i64>,
    done: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

/// One background fetch results, delivered to the UI thread over a channel.
#[cfg(feature = "window")]
enum MediaMessage {
    Loaded {
        item_id: String,
        payload: MediaPayload,
        elapsed_ms: f64,
    },
    Failed {
        item_id: String,
        error: String,
        elapsed_ms: f64,
    },
    /// Metadata and the first chunk are ready; the UI can open the streaming
    /// playback engine on the shared growing buffer.
    StreamOpened {
        item_id: String,
        movie: Movie,
        buffer: Arc<tiktok_media::MediaBuffer>,
        source: MediaSource,
        total_len: Option<u64>,
        elapsed_ms: f64,
    },
    /// The whole clip is now contiguous in memory and was cached if enabled.
    StreamComplete {
        item_id: String,
        cache_path: Option<PathBuf>,
        elapsed_ms: f64,
    },
    StreamFailed {
        item_id: String,
        error: String,
        elapsed_ms: f64,
    },
    Cover {
        item_id: String,
        poster: DecodedPoster,
    },
    FeedMore {
        items: Vec<Item>,
        has_more: bool,
    },
    FeedMoreFailed {
        message: String,
    },
}

/// Maximum upcoming items prefetched in the background.
#[cfg(feature = "window")]
const PREFETCH_AHEAD: usize = 5;

#[cfg(feature = "window")]
struct MediaJob {
    item_id: String,
    cancel: Arc<AtomicBool>,
    /// Latest seek target requested by the UI; the worker consumes it before
    /// the next chunk fetch so the keyframe jump takes priority.
    pending_seek: Arc<Mutex<Option<u64>>>,
}

#[cfg(feature = "window")]
impl MediaJob {
    fn new(item_id: String) -> Self {
        Self {
            item_id,
            cancel: Arc::new(AtomicBool::new(false)),
            pending_seek: Arc::new(Mutex::new(None)),
        }
    }

    fn request_seek(&self, target_ms: u64) {
        *self
            .pending_seek
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(target_ms);
    }
}

/// One active progressive stream and a bounded queue of upcoming prefetches.
/// Switching the active item cancels its stream immediately; prefetches outside
/// the current window are cancelled and never retried once they fail.
#[cfg(feature = "window")]
struct MediaJobs {
    tx: mpsc::Sender<MediaMessage>,
    rx: mpsc::Receiver<MediaMessage>,
    active: Option<MediaJob>,
    prefetch: Vec<MediaJob>,
    prefetched: HashSet<String>,
    failed: HashSet<String>,
}

#[cfg(feature = "window")]
impl MediaJobs {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            active: None,
            prefetch: Vec::new(),
            prefetched: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    fn cancel_active(&mut self) {
        if let Some(job) = self.active.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn cancel_prefetch_item(&mut self, item_id: &str) {
        self.prefetch.retain(|job| {
            let keep = job.item_id != item_id;
            if !keep {
                job.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
    }

    fn cancel(&mut self) {
        self.cancel_active();
        for job in self.prefetch.drain(..) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(feature = "window")]
impl Drop for MediaJobs {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Fetch one clip on a dedicated current-thread runtime, then optionally fetch
/// the item's cover. Cancellation is checked before every network step.
#[cfg(feature = "window")]
fn spawn_media_job(
    tx: mpsc::Sender<MediaMessage>,
    service: MediaService,
    item_id: String,
    url: String,
    cover: Option<String>,
    cancel: Arc<AtomicBool>,
) {
    let fallback = tx.clone();
    let fallback_item = item_id.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-media".to_owned())
        .spawn(move || {
            let started = Instant::now();
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = tx.send(MediaMessage::Failed {
                        item_id,
                        error: format!("runtime: {error}"),
                        elapsed_ms: elapsed_ms(started),
                    });
                    return;
                }
            };
            if let Some(cover) = cover
                && !cancel.load(Ordering::Relaxed)
                && let Some(poster) = runtime.block_on(service.cover(&cover, unix_now()))
            {
                let _ = tx.send(MediaMessage::Cover {
                    item_id: item_id.clone(),
                    poster,
                });
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match runtime.block_on(service.load(&item_id, &url, unix_now(), &cancel)) {
                Ok(payload) => {
                    let _ = tx.send(MediaMessage::Loaded {
                        item_id,
                        payload,
                        elapsed_ms: elapsed_ms(started),
                    });
                }
                Err(AppError::Cancelled) => {}
                Err(error) => {
                    let _ = tx.send(MediaMessage::Failed {
                        item_id,
                        error: error_category(&error),
                        elapsed_ms: elapsed_ms(started),
                    });
                }
            }
        });
    if let Err(error) = spawned {
        let _ = fallback.send(MediaMessage::Failed {
            item_id: fallback_item,
            error: format!("spawn: {error}"),
            elapsed_ms: 0.0,
        });
    }
}

/// Open a progressive Range stream off the UI thread, then download it
/// continuously: sequential 1.5–2 MiB chunks are fetched back-to-back from the
/// first byte to the end of the file until the whole clip is buffered and
/// cached, never waiting for a playback-buffer threshold. An unbuffered seek
/// jumps directly to the target keyframe first and then resumes filling the
/// remaining gaps; item switches stop the worker immediately via `cancel`.
#[cfg(feature = "window")]
fn spawn_stream_job(
    tx: mpsc::Sender<MediaMessage>,
    service: MediaService,
    item_id: String,
    url: String,
    cancel: Arc<AtomicBool>,
    pending_seek: Arc<Mutex<Option<u64>>>,
) {
    let fallback = tx.clone();
    let fallback_item = item_id.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-media-stream".to_owned())
        .spawn(move || {
            let started = Instant::now();
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = tx.send(MediaMessage::StreamFailed {
                        item_id,
                        error: format!("runtime: {error}"),
                        elapsed_ms: elapsed_ms(started),
                    });
                    return;
                }
            };
            let mut stream =
                match runtime.block_on(service.open_stream(&item_id, &url, unix_now(), &cancel)) {
                    Ok(stream) => stream,
                    Err(AppError::Cancelled) => return,
                    Err(error) => {
                        let _ = tx.send(MediaMessage::StreamFailed {
                            item_id,
                            error: error_category(&error),
                            elapsed_ms: elapsed_ms(started),
                        });
                        return;
                    }
                };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let source = stream.source();
            let total_len = stream.total_len();
            let _ = tx.send(MediaMessage::StreamOpened {
                item_id: item_id.clone(),
                movie: stream.movie().clone(),
                buffer: stream.buffer(),
                source,
                total_len,
                elapsed_ms: elapsed_ms(started),
            });
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let pending = pending_seek
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(target) = pending {
                    match runtime.block_on(stream.seek(target, &cancel)) {
                        Ok(()) => {}
                        Err(AppError::Cancelled) => return,
                        Err(error) => {
                            let _ = tx.send(MediaMessage::StreamFailed {
                                item_id,
                                error: error_category(&error),
                                elapsed_ms: elapsed_ms(started),
                            });
                            return;
                        }
                    }
                }
                match runtime.block_on(stream.pump(&cancel)) {
                    Ok(StreamPump::Fetched) => continue,
                    Ok(StreamPump::Waiting) | Ok(StreamPump::EndOfStream) => {
                        for _ in 0..5 {
                            if cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    Ok(StreamPump::Complete { cache_path }) => {
                        let _ = tx.send(MediaMessage::StreamComplete {
                            item_id,
                            cache_path,
                            elapsed_ms: elapsed_ms(started),
                        });
                        return;
                    }
                    Err(AppError::Cancelled) => return,
                    Err(error) => {
                        let _ = tx.send(MediaMessage::StreamFailed {
                            item_id,
                            error: error_category(&error),
                            elapsed_ms: elapsed_ms(started),
                        });
                        return;
                    }
                }
            }
        });
    if let Err(error) = spawned {
        let _ = fallback.send(MediaMessage::StreamFailed {
            item_id: fallback_item,
            error: format!("spawn: {error}"),
            elapsed_ms: 0.0,
        });
    }
}

/// Fetch the next fresh `/foryou` items and their first covers off the UI
/// thread. The items are delivered before the covers are fetched so the feed
/// extends immediately; a WAF challenge or transport failure is reported as an
/// honest localized message and never retried.
#[cfg(feature = "window")]
fn spawn_feed_more_job(
    tx: mpsc::Sender<MediaMessage>,
    client: AnonymousClient,
    seen: HashSet<String>,
    language: Language,
) {
    let fallback = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-feed-more".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => {
                    let _ = tx.send(MediaMessage::FeedMoreFailed {
                        message: describe_feed_error(
                            &AppError::Io("feed load-more runtime unavailable".to_owned()),
                            language,
                        ),
                    });
                    return;
                }
            };
            let loaded = runtime.block_on(async {
                LiveFeedService::new(client.clone(), Box::new(DefaultCapabilityMap))
                    .load_more(&seen)
                    .await
            });
            match loaded {
                Ok(more) => {
                    let cover_targets: Vec<(String, String)> = more
                        .items
                        .iter()
                        .take(2)
                        .filter_map(|item| {
                            cover_url(item).map(|url| (item.id.clone(), url.to_owned()))
                        })
                        .collect();
                    let _ = tx.send(MediaMessage::FeedMore {
                        items: more.items,
                        has_more: more.has_more,
                    });
                    let thumbnails = ThumbnailService::new(client);
                    let now = unix_now();
                    for (item_id, url) in cover_targets {
                        if let Ok(poster) = runtime.block_on(thumbnails.fetch_cover(&url, now)) {
                            let _ = tx.send(MediaMessage::Cover { item_id, poster });
                        }
                    }
                }
                Err(error) => {
                    let _ = tx.send(MediaMessage::FeedMoreFailed {
                        message: describe_feed_error(&error, language),
                    });
                }
            }
        });
    if spawned.is_err() {
        let _ = fallback.send(MediaMessage::FeedMoreFailed {
            message: describe_feed_error(
                &AppError::Io("feed load-more thread unavailable".to_owned()),
                language,
            ),
        });
    }
}

// ---------------------------------------------------------------------------
// Phase 8 app jobs: isolated WebView sign-in, persisted session, Following,
// profile grid, signed social mutations and MP4 upload
// ---------------------------------------------------------------------------

#[cfg(feature = "window")]
const PROFILE_VIDEO_PAGE_COUNT: u32 = 12;

#[cfg(feature = "window")]
const SEARCH_PAGE_COUNT: u32 = 20;

#[cfg(feature = "window")]
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[cfg(feature = "window")]
const LOGIN_COOKIE_POLL_INTERVAL: Duration = Duration::from_millis(350);

/// Results of background app jobs, delivered to the UI thread over a channel.
#[cfg(feature = "window")]
enum AppJobMessage {
    Login(Result<bool, AppError>),
    Logout(Result<u64, AppError>),
    Following {
        epoch: u64,
        result: Result<FeedPage, AppError>,
    },
    FollowingMore {
        epoch: u64,
        result: Result<FeedMore, AppError>,
    },
    ProfileVideos {
        epoch: u64,
        seq: u64,
        handle: String,
        result: Result<Vec<FeedCard>, AppError>,
    },
    Search {
        epoch: u64,
        seq: u64,
        query: String,
        result: Result<SearchPage, AppError>,
    },
    Comments {
        epoch: u64,
        seq: u64,
        item_id: String,
        result: Result<CommentPage, AppError>,
    },
    Social {
        epoch: u64,
        intent: SocialIntent,
        result: Result<(), AppError>,
    },
    Upload {
        epoch: u64,
        result: Result<UploadResult, AppError>,
    },
}

#[cfg(feature = "window")]
fn remove_dir_best_effort(path: &Path) {
    for attempt in 0..5 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt < 4 => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return,
        }
    }
}

#[cfg(feature = "window")]
fn login_webview_profile_dir() -> Result<PathBuf, String> {
    let paths = AppPaths::for_app("tiktok-rs").map_err(|error| error.to_string())?;
    paths.ensure_dirs().map_err(|error| error.to_string())?;
    Ok(paths.login_profile("webview-login"))
}

#[cfg(feature = "window")]
fn reset_login_webview_profile() -> Result<PathBuf, String> {
    let dir = login_webview_profile_dir()?;
    remove_dir_best_effort(&dir);
    std::fs::create_dir_all(&dir).map_err(|error| format!("create sign-in profile: {error}"))?;
    Ok(dir)
}

#[cfg(feature = "window")]
fn clear_login_webview_profile() {
    if let Ok(paths) = AppPaths::for_app("tiktok-rs") {
        remove_dir_best_effort(&paths.login_profile("webview-login"));
    }
}

#[cfg(feature = "window")]
fn login_cookies_from_webview(webview: &wry::WebView, now: u64) -> Option<Vec<SessionCookie>> {
    let cookies = webview.cookies_for_url("https://www.tiktok.com").ok()?;
    let converted = session_cookies_from_wry(&cookies, now);
    if session_cookies_signed_in(&converted) {
        Some(converted)
    } else {
        None
    }
}

#[cfg(all(feature = "window", target_os = "windows"))]
fn run_login_window_windows(profile: PathBuf) -> Result<Option<Vec<SessionCookie>>, String> {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::platform::windows::{EventLoopBuilderExtWindows, WindowBuilderExtWindows};
    use tao::window::WindowBuilder;

    let mut event_loop: tao::event_loop::EventLoop<()> = EventLoopBuilder::<()>::with_user_event()
        .with_any_thread(true)
        .build();
    // winit (the main eframe window) registers the default "Window Class"
    // name with its own window procedure. tao defaults to the same name and
    // would then dispatch its WM_NCCREATE to winit's callback with tao's
    // InitData, crashing the process. Use a private class name for this
    // isolated sign-in window.
    let window = WindowBuilder::new()
        .with_title("TikTok — Đăng nhập | Sign in")
        .with_window_classname("tiktok-rs-sign-in")
        .with_inner_size(LogicalSize::new(1024.0_f64, 760.0_f64))
        .with_min_inner_size(LogicalSize::new(480.0_f64, 560.0_f64))
        .build(&event_loop)
        .map_err(|error| format!("create sign-in window: {error}"))?;
    let initial_size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let mut context = wry::WebContext::new(Some(profile));
    let webview = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_bounds(wry::Rect {
            position: wry::dpi::LogicalPosition::new(0.0_f64, 0.0_f64).into(),
            size: wry::dpi::LogicalSize::new(initial_size.width, initial_size.height).into(),
        })
        .with_url("https://www.tiktok.com/")
        .build_as_child(&window)
        .map_err(|error| format!("create sign-in webview: {error}"))?;

    let mut found: Option<Vec<SessionCookie>> = None;
    let mut timed_out = false;
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut last_poll: Option<Instant> = None;

    let exit_code = event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(120));
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                let logical = size.to_logical::<f64>(window.scale_factor());
                let _ = webview.set_bounds(wry::Rect {
                    position: wry::dpi::LogicalPosition::new(0.0_f64, 0.0_f64).into(),
                    size: wry::dpi::LogicalSize::new(logical.width, logical.height).into(),
                });
            }
            Event::MainEventsCleared
                if last_poll
                    .is_none_or(|at: Instant| at.elapsed() >= LOGIN_COOKIE_POLL_INTERVAL) =>
            {
                last_poll = Some(Instant::now());
                if let Some(cookies) = login_cookies_from_webview(&webview, unix_now()) {
                    found = Some(cookies);
                    *control_flow = ControlFlow::Exit;
                } else if Instant::now() >= deadline {
                    timed_out = true;
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });

    // Let the WebView/WebContext stop before the caller removes the profile.
    drop(webview);
    drop(context);
    drop(window);

    if let Some(cookies) = found {
        Ok(Some(cookies))
    } else if timed_out {
        Err("sign-in window timed out".to_owned())
    } else if exit_code != 0 {
        Err(format!("sign-in window closed unexpectedly ({exit_code})"))
    } else {
        Ok(None)
    }
}

#[cfg(all(feature = "window", target_os = "linux"))]
fn run_login_window_linux(profile: PathBuf) -> Result<Option<Vec<SessionCookie>>, String> {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::platform::unix::{EventLoopBuilderExtUnix, WindowExtUnix};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilderExtUnix;

    let mut event_loop: tao::event_loop::EventLoop<()> = EventLoopBuilder::<()>::with_user_event()
        .with_any_thread(true)
        .build();
    let window = WindowBuilder::new()
        .with_title("TikTok — Đăng nhập | Sign in")
        .with_inner_size(LogicalSize::new(1024.0_f64, 760.0_f64))
        .with_min_inner_size(LogicalSize::new(480.0_f64, 560.0_f64))
        .build(&event_loop)
        .map_err(|error| format!("create sign-in window: {error}"))?;
    let vbox = window
        .default_vbox()
        .ok_or_else(|| "sign-in window has no content container".to_owned())?;
    let mut context = wry::WebContext::new(Some(profile));
    let webview = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_url("https://www.tiktok.com/")
        .build_gtk(vbox)
        .map_err(|error| format!("create sign-in webview: {error}"))?;

    let mut found: Option<Vec<SessionCookie>> = None;
    let mut timed_out = false;
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut last_poll: Option<Instant> = None;

    let exit_code = event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(120));
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::MainEventsCleared
                if last_poll
                    .is_none_or(|at: Instant| at.elapsed() >= LOGIN_COOKIE_POLL_INTERVAL) =>
            {
                last_poll = Some(Instant::now());
                if let Some(cookies) = login_cookies_from_webview(&webview, unix_now()) {
                    found = Some(cookies);
                    *control_flow = ControlFlow::Exit;
                } else if Instant::now() >= deadline {
                    timed_out = true;
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });

    drop(webview);
    drop(context);
    drop(window);

    if let Some(cookies) = found {
        Ok(Some(cookies))
    } else if timed_out {
        Err("sign-in window timed out".to_owned())
    } else if exit_code != 0 {
        Err(format!("sign-in window closed unexpectedly ({exit_code})"))
    } else {
        Ok(None)
    }
}

#[cfg(feature = "window")]
fn run_login_window() -> Result<Option<Vec<SessionCookie>>, String> {
    let profile = reset_login_webview_profile()?;
    #[cfg(target_os = "windows")]
    {
        run_login_window_windows(profile)
    }
    #[cfg(target_os = "linux")]
    {
        run_login_window_linux(profile)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = profile;
        Err("the isolated sign-in window is available on Windows and Linux".to_owned())
    }
}

#[cfg(feature = "window")]
fn spawn_login_job(tx: mpsc::Sender<AppJobMessage>, client: AnonymousClient, ctx: egui::Context) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-login".to_owned())
        .spawn(move || {
            let window_result = run_login_window();
            clear_login_webview_profile();
            let outcome = match window_result {
                Ok(Some(cookies)) if session_cookies_signed_in(&cookies) => {
                    client.save_session_cookies(&cookies).map(|()| true)
                }
                Ok(Some(_)) => Err(AppError::Policy(
                    "sign-in window returned no authenticated cookie".to_owned(),
                )),
                Ok(None) => Ok(false),
                Err(message) => Err(AppError::Io(message)),
            };
            let _ = tx.send(AppJobMessage::Login(outcome));
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Login(Err(AppError::Io(
            "sign-in thread unavailable".to_owned(),
        ))));
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_logout_job(tx: mpsc::Sender<AppJobMessage>, client: AnonymousClient, ctx: egui::Context) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-logout".to_owned())
        .spawn(move || {
            let result = match client.sign_out() {
                Ok(count) => {
                    clear_login_webview_profile();
                    Ok(count)
                }
                Err(error) => Err(error),
            };
            let _ = tx.send(AppJobMessage::Logout(result));
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Logout(Err(AppError::Io(
            "sign-out thread unavailable".to_owned(),
        ))));
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_following_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-following".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
                        .load_following()
                        .await
                }),
                Err(error) => Err(AppError::Io(format!("following runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::Following { epoch, result });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Following {
            epoch,
            result: Err(AppError::Io("following thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_following_more_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    seen: HashSet<String>,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-following-more".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
                        .load_following_more(&seen)
                        .await
                }),
                Err(error) => Err(AppError::Io(format!("following runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::FollowingMore { epoch, result });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::FollowingMore {
            epoch,
            result: Err(AppError::Io("following thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_profile_videos_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    seq: u64,
    handle: String,
    sec_uid: String,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let fallback_handle = handle.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-profile-videos".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    ProfileService::new(client)
                        .load_videos(&sec_uid, None, PROFILE_VIDEO_PAGE_COUNT)
                        .await
                        .map(|page| page.items.iter().map(card_from_item).collect())
                }),
                Err(error) => Err(AppError::Io(format!("profile runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::ProfileVideos {
                epoch,
                seq,
                handle,
                result,
            });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::ProfileVideos {
            epoch,
            seq,
            handle: fallback_handle,
            result: Err(AppError::Io("profile thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_search_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    seq: u64,
    query: String,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let fallback_query = query.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-search".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    SearchService::new(client, Box::new(DefaultCapabilityMap))
                        .load(&query, None, SEARCH_PAGE_COUNT)
                        .await
                }),
                Err(error) => Err(AppError::Io(format!("search runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::Search {
                epoch,
                seq,
                query,
                result,
            });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Search {
            epoch,
            seq,
            query: fallback_query,
            result: Err(AppError::Io("search thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_comments_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    seq: u64,
    item_id: String,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let fallback_item = item_id.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-comments".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    CommentService::new(client, Box::new(DefaultCapabilityMap))
                        .load_page(&item_id, None)
                        .await
                }),
                Err(error) => Err(AppError::Io(format!("comments runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::Comments {
                epoch,
                seq,
                item_id,
                result,
            });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Comments {
            epoch,
            seq,
            item_id: fallback_item,
            result: Err(AppError::Io("comments thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
async fn perform_social_intent(
    client: AnonymousClient,
    intent: &SocialIntent,
) -> Result<(), AppError> {
    let service = SocialService::new(client, Box::new(DefaultCapabilityMap));
    match intent {
        SocialIntent::Like { aweme_id, liked } => service.set_liked(aweme_id, *liked).await,
        SocialIntent::Bookmark {
            aweme_id,
            bookmarked,
        } => service.set_bookmarked(aweme_id, *bookmarked).await,
        SocialIntent::Follow {
            user_id,
            sec_uid,
            follow,
        } => service.set_followed(user_id, sec_uid, *follow).await,
        SocialIntent::CommentPublish { aweme_id, text } => {
            service.publish_comment(aweme_id, text).await.map(|_| ())
        }
    }
}

#[cfg(feature = "window")]
fn spawn_social_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    intent: SocialIntent,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let fallback_intent = intent.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-social".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(perform_social_intent(client, &intent)),
                Err(error) => Err(AppError::Io(format!("social runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::Social {
                epoch,
                intent,
                result,
            });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Social {
            epoch,
            intent: fallback_intent,
            result: Err(AppError::Io("social thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn spawn_upload_job(
    tx: mpsc::Sender<AppJobMessage>,
    client: AnonymousClient,
    ctx: egui::Context,
    epoch: u64,
    path: String,
    caption: String,
) {
    let fallback = tx.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("tiktok-upload".to_owned())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    UploadService::new(client, Box::new(DefaultCapabilityMap))
                        .upload(Path::new(&path), &caption)
                        .await
                }),
                Err(error) => Err(AppError::Io(format!("upload runtime: {error}"))),
            };
            let _ = tx.send(AppJobMessage::Upload { epoch, result });
            ctx.request_repaint();
        });
    if spawned.is_err() {
        let _ = fallback.send(AppJobMessage::Upload {
            epoch,
            result: Err(AppError::Io("upload thread unavailable".to_owned())),
        });
        repaint.request_repaint();
    }
}

#[cfg(feature = "window")]
fn social_success_message(intent: &SocialIntent, language: Language) -> String {
    match (language, intent) {
        (Language::Vi, SocialIntent::Like { liked: true, .. }) => "Đã thích video".to_owned(),
        (Language::Vi, SocialIntent::Like { liked: false, .. }) => "Đã bỏ thích video".to_owned(),
        (
            Language::Vi,
            SocialIntent::Bookmark {
                bookmarked: true, ..
            },
        ) => "Đã lưu video".to_owned(),
        (
            Language::Vi,
            SocialIntent::Bookmark {
                bookmarked: false, ..
            },
        ) => "Đã bỏ lưu video".to_owned(),
        (Language::Vi, SocialIntent::Follow { follow: true, .. }) => {
            "Đã theo dõi tài khoản".to_owned()
        }
        (Language::Vi, SocialIntent::Follow { follow: false, .. }) => {
            "Đã bỏ theo dõi tài khoản".to_owned()
        }
        (Language::Vi, SocialIntent::CommentPublish { .. }) => "Đã đăng bình luận".to_owned(),
        (Language::En, SocialIntent::Like { liked: true, .. }) => "Liked the video".to_owned(),
        (Language::En, SocialIntent::Like { liked: false, .. }) => "Removed the like".to_owned(),
        (
            Language::En,
            SocialIntent::Bookmark {
                bookmarked: true, ..
            },
        ) => "Saved the video".to_owned(),
        (
            Language::En,
            SocialIntent::Bookmark {
                bookmarked: false, ..
            },
        ) => "Removed the saved video".to_owned(),
        (Language::En, SocialIntent::Follow { follow: true, .. }) => {
            "Following the account".to_owned()
        }
        (Language::En, SocialIntent::Follow { follow: false, .. }) => {
            "Unfollowed the account".to_owned()
        }
        (Language::En, SocialIntent::CommentPublish { .. }) => "Comment published".to_owned(),
    }
}

/// Everything the runtime needs to source media, resolved once the window
/// exists. `allow_cached` is false for `--media`/`--no-media`/`--fixture` so an
/// explicit local choice always wins over a stale cache entry.
#[cfg(feature = "window")]
struct MediaSetup {
    service: MediaService,
    feed_client: Option<AnonymousClient>,
    urls: HashMap<String, String>,
    covers: HashMap<String, String>,
    allow_streaming: bool,
    allow_cached: bool,
}

/// Owns the media engine for the active feed item and bridges it to the UI
/// shell: shell controls drive the engine, the engine snapshot drives the
/// progress/timestamps, and decoded RGBA frames are handed to the shell for
/// texture upload. Torn down and rebuilt when the active item changes.
///
/// Media is cached-first; on a miss the active clip streams progressively in
/// the background (metadata first, then continuous sequential 1.5-2 MiB chunks
/// from start to end until the whole clip is cached, with unbuffered seeks
/// prioritizing their keyframe chunk and then filling the remaining gaps)
/// while up to five upcoming items prefetch covers and media. Switching the
/// active item cancels the previous stream immediately. A 403, challenge,
/// malformed container or disabled/cancelled fetch replays the cached clip
/// when one exists, otherwise it reports a localized media error and shows the
/// poster (no automatic local clip). Only an explicit `--media` opens a local
/// MP4, labeled as a local file.
#[cfg(feature = "window")]
struct MediaRuntime {
    engine: Option<PlaybackEngine>,
    item_id: Option<String>,
    local_media: Option<PathBuf>,
    service: MediaService,
    feed_client: Option<AnonymousClient>,
    urls: HashMap<String, String>,
    covers: HashMap<String, String>,
    allow_streaming: bool,
    allow_cached: bool,
    feed_more_active: bool,
    audio: AudioOutputMode,
    language: Language,
    error: Option<String>,
    source: Option<PlaybackSourceUi>,
    last_playing: Option<bool>,
    last_speed: Option<f32>,
    last_volume: Option<f32>,
    last_muted: Option<bool>,
    last_auto_advance: Option<bool>,
    initial_seek_s: Option<f64>,
    seek_applied: bool,
    /// Seek request received before the streaming engine is installed.
    pending_seek_ms: Option<u64>,
    jobs: MediaJobs,
    cache_checked: Option<Instant>,
    /// Active item ids whose bytes are now in the local disk cache. Consumed
    /// by `WindowApp`, which marks the local library row cached.
    pending_cached: Vec<String>,
}

#[cfg(feature = "window")]
impl MediaRuntime {
    fn new(
        local_media: Option<PathBuf>,
        setup: MediaSetup,
        initial_seek_s: Option<f64>,
        audio: AudioOutputMode,
        language: Language,
    ) -> Self {
        Self {
            engine: None,
            item_id: None,
            local_media,
            service: setup.service,
            feed_client: setup.feed_client,
            urls: setup.urls,
            covers: setup.covers,
            allow_streaming: setup.allow_streaming,
            allow_cached: setup.allow_cached,
            feed_more_active: false,
            audio,
            language,
            error: None,
            source: None,
            last_playing: None,
            last_speed: None,
            last_volume: None,
            last_muted: None,
            last_auto_advance: None,
            initial_seek_s,
            seek_applied: false,
            pending_seek_ms: None,
            jobs: MediaJobs::new(),
            cache_checked: None,
            pending_cached: Vec::new(),
        }
    }

    fn take_cached_item(&mut self) -> Option<String> {
        self.pending_cached.pop()
    }

    fn expects_video(&self) -> bool {
        self.engine.is_some()
            || (self.error.is_none() && (self.local_media.is_some() || self.allow_streaming))
    }

    fn player_options(&self, shell: &Shell) -> PlayerOptions {
        PlayerOptions {
            loop_enabled: !shell.auto_advance,
            max_queue: DEFAULT_READY_FRAMES,
            audio: self.audio,
        }
    }

    fn drop_engine(&mut self, shell: &mut Shell) {
        if let Some(mut engine) = self.engine.take() {
            engine.close();
        }
        if let Some(old) = &self.item_id {
            shell.clear_video_frame(old);
        }
        shell.set_playback_ui(None);
        self.last_playing = None;
        self.last_speed = None;
        self.last_volume = None;
        self.last_muted = None;
        self.last_auto_advance = None;
    }

    fn teardown(&mut self, shell: &mut Shell) {
        self.drop_engine(shell);
        self.item_id = None;
        self.error = None;
        self.source = None;
        self.pending_seek_ms = None;
    }

    /// Install an opened engine and sync controls; returns any initial seek
    /// target so a progressive stream can fetch the matching keyframe.
    fn install_engine(&mut self, shell: &mut Shell, engine: PlaybackEngine) -> Option<u64> {
        engine.set_playing(shell.playing);
        let mut seek_target = None;
        if !self.seek_applied {
            if let Some(seconds) = self.initial_seek_s {
                let ms = (seconds.max(0.0) * 1000.0).round() as u64;
                engine.seek_ms(ms);
                seek_target = Some(ms);
            } else if !shell.playing {
                // A paused engine decodes no frames on its own; request the
                // position-0 preview so the stage shows a real frame instead of
                // waiting on the poster.
                engine.seek_ms(0);
                seek_target = Some(0);
            }
            self.seek_applied = true;
        }
        engine.set_speed(shell.speed);
        engine.set_volume(shell.volume);
        engine.set_muted(shell.muted);
        self.last_playing = Some(shell.playing);
        self.last_speed = Some(shell.speed);
        self.last_volume = Some(shell.volume);
        self.last_muted = Some(shell.muted);
        self.last_auto_advance = Some(shell.auto_advance);
        self.engine = Some(engine);
        seek_target
    }

    fn open_bytes(&mut self, shell: &mut Shell, bytes: Vec<u8>, source: PlaybackSourceUi) {
        let options = self.player_options(shell);
        match PlaybackEngine::open_bytes(bytes, options) {
            Ok(engine) => {
                let _ = self.install_engine(shell, engine);
                self.error = None;
                self.source = Some(source);
            }
            Err(error) => {
                self.error = Some(error.to_string());
                self.source = Some(source);
            }
        }
    }

    /// Open the explicitly requested local clip (`--media`). Returns false when
    /// no clip was requested or it fails to open; the caller then shows the
    /// poster instead of a false source chip.
    fn open_local(&mut self, shell: &mut Shell) -> bool {
        let Some(path) = self.local_media.clone() else {
            return false;
        };
        self.source = Some(PlaybackSourceUi::LocalFile);
        let options = self.player_options(shell);
        match PlaybackEngine::open(&path, options) {
            Ok(engine) => {
                let _ = self.install_engine(shell, engine);
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn source_ui(source: MediaSource) -> PlaybackSourceUi {
        match source {
            MediaSource::Streaming => PlaybackSourceUi::Streaming,
            MediaSource::Cached => PlaybackSourceUi::Cached,
        }
    }

    /// Localized error when media cannot be streamed and no cached copy exists.
    fn media_unavailable(&self, detail: &str) -> String {
        match self.language {
            Language::Vi => format!("Không tải được media: {detail}"),
            Language::En => format!("Media unavailable: {detail}"),
        }
    }

    /// Cached-first start for the active item. A cache hit paints immediately;
    /// otherwise the progressive background stream opens while the poster
    /// stands in.
    fn start_active(&mut self, shell: &mut Shell, item_id: &str) {
        let url = self.urls.get(item_id).cloned();
        if self.allow_cached
            && let Some(url) = &url
            && let Some(payload) = self.service.cached(item_id, url, unix_now())
        {
            println!("media=cache-hit bytes={}", payload.len());
            self.jobs.prefetched.insert(item_id.to_owned());
            self.open_bytes(shell, payload.bytes, Self::source_ui(payload.source));
            self.pending_cached.push(item_id.to_owned());
            return;
        }
        if self.allow_streaming
            && let Some(url) = url
        {
            let job = MediaJob::new(item_id.to_owned());
            spawn_stream_job(
                self.jobs.tx.clone(),
                self.service.clone(),
                item_id.to_owned(),
                url,
                Arc::clone(&job.cancel),
                Arc::clone(&job.pending_seek),
            );
            self.jobs.active = Some(job);
            self.source = Some(PlaybackSourceUi::Streaming);
            self.error = None;
            return;
        }
        // Only an explicit `--media` opens a local clip here. Without one,
        // there is nothing to play yet; the poster stands in.
        if !self.open_local(shell) {
            self.source = None;
        }
    }

    /// Keep a bounded window of upcoming items warm: each is fetched fully
    /// into the cache once (cover first), never retried after failure, and
    /// jobs outside the window are cancelled.
    fn sync_prefetch(&mut self, shell: &Shell) {
        let active_index = shell.pager.nearest_index();
        let desired: Vec<(String, String)> = if self.allow_streaming {
            shell
                .feed
                .iter()
                .skip(active_index + 1)
                .filter_map(|card| {
                    self.urls
                        .get(&card.id)
                        .map(|url| (card.id.clone(), url.clone()))
                })
                .take(PREFETCH_AHEAD)
                .collect()
        } else {
            Vec::new()
        };
        let desired_ids: HashSet<&str> = desired.iter().map(|(id, _)| id.as_str()).collect();
        self.jobs.prefetch.retain(|job| {
            let keep = desired_ids.contains(job.item_id.as_str());
            if !keep {
                job.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
        let feed_ids: HashSet<&str> = shell.feed.iter().map(|card| card.id.as_str()).collect();
        self.jobs
            .prefetched
            .retain(|id| feed_ids.contains(id.as_str()));
        self.jobs.failed.retain(|id| feed_ids.contains(id.as_str()));
        for (item_id, url) in desired {
            if self.item_id.as_deref() == Some(item_id.as_str())
                || self
                    .jobs
                    .active
                    .as_ref()
                    .is_some_and(|job| job.item_id == item_id)
                || self.jobs.prefetch.iter().any(|job| job.item_id == item_id)
                || self.jobs.prefetched.contains(&item_id)
                || self.jobs.failed.contains(&item_id)
            {
                continue;
            }
            let cover = self.covers.get(&item_id).cloned();
            let job = MediaJob::new(item_id.clone());
            spawn_media_job(
                self.jobs.tx.clone(),
                self.service.clone(),
                item_id,
                url,
                cover,
                Arc::clone(&job.cancel),
            );
            self.jobs.prefetch.push(job);
        }
    }

    fn handle_stream_failure(&mut self, shell: &mut Shell, item_id: &str, error: &str) {
        // The key ignores the expiring query, so a refreshed URL may still hit
        // an entry written earlier.
        let cached = self
            .urls
            .get(item_id)
            .and_then(|url| self.service.cached(item_id, url, unix_now()));
        if let Some(payload) = cached {
            self.jobs.prefetched.insert(item_id.to_owned());
            self.pending_cached.push(item_id.to_owned());
            self.open_bytes(shell, payload.bytes, PlaybackSourceUi::Cached);
        } else {
            self.drop_engine(shell);
            self.source = None;
            self.error = Some(self.media_unavailable(error));
        }
        self.cache_checked = None;
    }

    fn poll_messages(&mut self, shell: &mut Shell) {
        while let Ok(message) = self.jobs.rx.try_recv() {
            match message {
                MediaMessage::Loaded {
                    item_id,
                    payload,
                    elapsed_ms,
                } => {
                    if let Some(index) = self
                        .jobs
                        .prefetch
                        .iter()
                        .position(|job| job.item_id == item_id)
                    {
                        self.jobs.prefetch.swap_remove(index);
                        self.jobs.prefetched.insert(item_id);
                        println!(
                            "media=prefetched bytes={} ms={elapsed_ms:.1}",
                            payload.len()
                        );
                        self.cache_checked = None;
                    }
                }
                MediaMessage::Failed {
                    item_id,
                    error,
                    elapsed_ms,
                } => {
                    if let Some(index) = self
                        .jobs
                        .prefetch
                        .iter()
                        .position(|job| job.item_id == item_id)
                    {
                        self.jobs.prefetch.swap_remove(index);
                        self.jobs.failed.insert(item_id);
                        println!("media=prefetch-failed({error}) ms={elapsed_ms:.1}");
                    }
                }
                MediaMessage::StreamOpened {
                    item_id,
                    movie,
                    buffer,
                    source,
                    total_len,
                    elapsed_ms,
                } => {
                    if self
                        .jobs
                        .active
                        .as_ref()
                        .is_some_and(|job| job.item_id == item_id)
                        && self.item_id.as_deref() == Some(item_id.as_str())
                    {
                        let options = self.player_options(shell);
                        match PlaybackEngine::open_stream(movie, buffer, options) {
                            Ok(engine) => {
                                let applied = self.install_engine(shell, engine);
                                let target = self.pending_seek_ms.take().or(applied);
                                if let Some(target) = target {
                                    if let Some(engine) = &self.engine {
                                        engine.seek_ms(target);
                                    }
                                    if let Some(job) = &self.jobs.active {
                                        job.request_seek(target);
                                    }
                                }
                                self.error = None;
                                self.source = Some(Self::source_ui(source));
                                if source == MediaSource::Cached {
                                    self.jobs.prefetched.insert(item_id.clone());
                                    self.pending_cached.push(item_id.clone());
                                }
                                println!(
                                    "media=stream-open total={} ms={elapsed_ms:.1} source={}",
                                    total_len.map_or_else(
                                        || "unknown".to_owned(),
                                        |total| total.to_string()
                                    ),
                                    source.tag()
                                );
                                self.cache_checked = None;
                            }
                            Err(error) => {
                                if let Some(job) = self.jobs.active.take() {
                                    job.cancel.store(true, Ordering::Relaxed);
                                }
                                let detail = error.to_string();
                                println!("media=unavailable({detail}) ms={elapsed_ms:.1}");
                                self.handle_stream_failure(shell, &item_id, &detail);
                            }
                        }
                    }
                }
                MediaMessage::StreamComplete {
                    item_id,
                    cache_path,
                    elapsed_ms,
                } => {
                    if self
                        .jobs
                        .active
                        .as_ref()
                        .is_some_and(|job| job.item_id == item_id)
                    {
                        self.jobs.active = None;
                        if cache_path.is_some() {
                            self.jobs.prefetched.insert(item_id.clone());
                            if self.item_id.as_deref() == Some(item_id.as_str()) {
                                self.pending_cached.push(item_id);
                            }
                        }
                        println!(
                            "media=stream-complete cached={} ms={elapsed_ms:.1}",
                            cache_path.is_some()
                        );
                        self.cache_checked = None;
                    }
                }
                MediaMessage::StreamFailed {
                    item_id,
                    error,
                    elapsed_ms,
                } => {
                    if self
                        .jobs
                        .active
                        .as_ref()
                        .is_some_and(|job| job.item_id == item_id)
                    {
                        self.jobs.active = None;
                        if self.item_id.as_deref() == Some(item_id.as_str()) {
                            println!("media=unavailable({error}) ms={elapsed_ms:.1}");
                            self.handle_stream_failure(shell, &item_id, &error);
                        }
                    }
                }
                MediaMessage::Cover { item_id, poster } => {
                    shell.set_card_poster(&item_id, poster.width, poster.height, poster.rgba);
                }
                MediaMessage::FeedMore { items, has_more } => {
                    if !self.feed_more_active {
                        continue;
                    }
                    self.feed_more_active = false;
                    let mut cards = Vec::with_capacity(items.len());
                    for item in &items {
                        if item.id.is_empty() {
                            continue;
                        }
                        if let Some(url) = selected_media_url(item) {
                            self.urls.insert(item.id.clone(), url);
                        }
                        if let Some(url) = cover_url(item) {
                            self.covers.insert(item.id.clone(), url.to_owned());
                        }
                        cards.push(card_from_item(item));
                    }
                    let added = shell.append_feed(cards);
                    let status = if added > 0 && has_more {
                        Some(match self.language {
                            Language::Vi => format!("Đã tải thêm {added} video"),
                            Language::En => format!(
                                "Loaded {added} more video{}",
                                if added == 1 { "" } else { "s" }
                            ),
                        })
                    } else {
                        None
                    };
                    let has_more = has_more && added > 0;
                    shell.finish_feed_more(has_more, status);
                }
                MediaMessage::FeedMoreFailed { message } => {
                    if !self.feed_more_active {
                        continue;
                    }
                    self.feed_more_active = false;
                    shell.fail_feed_more(message);
                }
            }
        }
    }

    fn refresh_cache_status(&mut self, shell: &mut Shell) {
        self.cache_checked = Some(Instant::now());
        shell.set_cache_status(self.service.cache_usage().map(|usage| CacheStatusUi {
            entries: usage.entries,
            bytes: usage.bytes,
            budget: usage.budget,
        }));
    }

    fn update(&mut self, shell: &mut Shell) {
        let active = shell
            .feed
            .get(shell.pager.nearest_index())
            .map(|card| (card.id.clone(), card.duration_s, card.width, card.height));
        let active_id = active.as_ref().map(|(id, ..)| id.clone());

        if active_id != self.item_id {
            self.teardown(shell);
            self.jobs.cancel_active();
            self.item_id = active_id.clone();
            if let Some(id) = &active_id {
                // The new active item streams (or replays a cache hit) on its
                // own; stop any prefetch duplicate for it.
                self.jobs.cancel_prefetch_item(id);
            }
            if let Some((id, ..)) = &active {
                self.start_active(shell, id);
            }
        }

        self.poll_messages(shell);
        self.sync_prefetch(shell);

        let want_more = shell.take_feed_more_request();
        if want_more && !self.feed_more_active {
            if let Some(client) = self.feed_client.clone() {
                let seen: HashSet<String> = shell.feed.iter().map(|card| card.id.clone()).collect();
                self.feed_more_active = true;
                shell.set_feed_loading_more(true);
                spawn_feed_more_job(self.jobs.tx.clone(), client, seen, self.language);
            } else {
                let message = match self.language {
                    Language::Vi => "Chế độ ngoại tuyến không tải thêm video trực tuyến",
                    Language::En => "Offline mode cannot load more live videos",
                };
                shell.finish_feed_more(false, Some(message.to_owned()));
            }
        }

        if let Some(engine) = &self.engine {
            if self.last_auto_advance != Some(shell.auto_advance) {
                engine.set_loop(!shell.auto_advance);
                self.last_auto_advance = Some(shell.auto_advance);
            }
            if self.last_playing != Some(shell.playing) {
                engine.set_playing(shell.playing);
                self.last_playing = Some(shell.playing);
            }
            if self.last_speed != Some(shell.speed) {
                engine.set_speed(shell.speed);
                self.last_speed = Some(shell.speed);
            }
            if self.last_volume != Some(shell.volume) {
                engine.set_volume(shell.volume);
                self.last_volume = Some(shell.volume);
            }
            if self.last_muted != Some(shell.muted) {
                engine.set_muted(shell.muted);
                self.last_muted = Some(shell.muted);
            }
            if let Some(seconds) = shell.take_seek_request()
                && seconds.is_finite()
            {
                let target_ms = (seconds.max(0.0) * 1000.0).round() as u64;
                engine.seek_ms(target_ms);
                if let Some(job) = &self.jobs.active {
                    job.request_seek(target_ms);
                }
                self.pending_seek_ms = None;
            }
            if let Some(frame) = engine.take_frame()
                && frame.format == tiktok_media::PixelFormat::Rgba
                && frame.width > 0
                && frame.height > 0
                && (frame.width as usize)
                    .checked_mul(frame.height as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                    == Some(frame.data.len())
                && let Some(id) = &self.item_id
            {
                shell.set_card_video_frame(
                    id,
                    frame.width as usize,
                    frame.height as usize,
                    frame.data,
                    frame.pts_ms,
                );
            }
            let snapshot = engine.snapshot();
            if let Some(id) = &self.item_id {
                let audio = snapshot.audio.as_ref().map(|audio| {
                    let status = snapshot.audio_status.as_ref();
                    PlaybackAudioUi {
                        codec: audio.codec.to_owned(),
                        sample_rate_hz: audio.sample_rate,
                        channels: audio.channels,
                        output: status
                            .map(|status| status.output.label().to_owned())
                            .unwrap_or_else(|| "off".to_owned()),
                        master_clock: status.is_some_and(|status| status.master_clock),
                        latency_ms: status.map_or(0.0, |status| status.latency_ms),
                        underruns: status.map_or(0, |status| status.underruns),
                        pcm_frames: status.map_or(0, |status| status.pcm_frames),
                        error: status.and_then(|status| status.error.clone()),
                    }
                });
                shell.set_playback_ui(Some(PlaybackUiSnapshot {
                    item_id: id.clone(),
                    position_s: snapshot.position_ms as f64 / 1000.0,
                    duration_s: snapshot.duration_ms as f64 / 1000.0,
                    playing: snapshot.playing,
                    ended: snapshot.ended,
                    buffering: snapshot.buffering,
                    width: snapshot.width,
                    height: snapshot.height,
                    decoded_frames: snapshot.decoded_frames,
                    dropped_frames: snapshot.dropped_frames,
                    queue_len: snapshot.queue_len,
                    max_queue: snapshot.max_queue,
                    audio,
                    source: self.source,
                    audio_error: snapshot.audio_error.clone(),
                    error: snapshot.error.clone(),
                    preview_pending: snapshot.preview_pending,
                    background_pending: self.jobs.active.is_some()
                        || !self.jobs.prefetch.is_empty()
                        || self.feed_more_active,
                }));
            }
        } else {
            if let Some(seconds) = shell.take_seek_request()
                && seconds.is_finite()
            {
                self.pending_seek_ms = Some((seconds.max(0.0) * 1000.0).round() as u64);
            }
            if let Some((id, duration_s, width, height)) = active {
                shell.set_playback_ui(Some(PlaybackUiSnapshot {
                    item_id: id,
                    position_s: 0.0,
                    duration_s: f64::from(duration_s.max(1)),
                    playing: shell.playing,
                    ended: false,
                    buffering: self.jobs.active.is_some(),
                    width,
                    height,
                    decoded_frames: 0,
                    dropped_frames: 0,
                    queue_len: 0,
                    max_queue: DEFAULT_READY_FRAMES,
                    audio: None,
                    source: self.source,
                    audio_error: None,
                    error: self.error.clone(),
                    preview_pending: false,
                    background_pending: self.jobs.active.is_some()
                        || !self.jobs.prefetch.is_empty()
                        || self.feed_more_active,
                }));
            } else {
                shell.set_playback_ui(None);
            }
        }

        if shell.take_cache_clear_request() {
            match self.service.clear_cache() {
                Ok(rows) => println!("cache=cleared rows={rows}"),
                Err(error) => println!("cache=clear-failed({})", error_category(&error)),
            }
            self.refresh_cache_status(shell);
        } else if self.cache_checked.is_none() {
            // Refresh occupancy once at startup and after job completion/clear;
            // idle frames do not poll the cache on a timer.
            self.refresh_cache_status(shell);
        }
    }
}

#[cfg(feature = "window")]
struct WindowApp {
    shell: Shell,
    screenshot: Option<ScreenshotJob>,
    media: MediaRuntime,
    /// Persistent SQLite-backed local library (in-memory for screenshots so a
    /// capture never mutates the user's saved items or watch history).
    library: Option<LibraryService>,
    /// The route query whose local search results are currently installed.
    last_search_query: Option<String>,
    /// Items already marked cached in this session's library row.
    marked_cached: HashSet<String>,
    /// Persistent client used for sign-in/out, authenticated reads, social
    /// mutations and upload.
    app_client: Option<AnonymousClient>,
    app_tx: mpsc::Sender<AppJobMessage>,
    app_rx: mpsc::Receiver<AppJobMessage>,
    /// Incremented on every session transition so stale background results are
    /// dropped instead of mutating the new session's state.
    session_epoch: u64,
    login_active: bool,
    logout_active: bool,
    following_active: bool,
    following_more_active: bool,
    profile_request_seq: u64,
    search_request_seq: u64,
    comments_request_seq: u64,
    /// Per-item successful comment threads kept for the current session.
    comment_cache: HashMap<String, CommentThread>,
    /// Offline/fixture runs never hit the network for comments.
    offline_mode: bool,
    social_queue: VecDeque<SocialIntent>,
    social_active: bool,
    upload_active: bool,
}

#[cfg(feature = "window")]
impl WindowApp {
    fn refresh_library(&mut self) {
        let query = match &self.shell.route {
            Route::Search(query) => Some(query.clone()),
            _ => None,
        };
        if let Some(library) = &self.library {
            refresh_library_shell(&mut self.shell, library, query.as_deref());
        }
        self.last_search_query = query;
    }

    /// Re-run the local-only library search when the active search route query
    /// changes. Other routes keep no search query installed.
    fn sync_local_search(&mut self) {
        let Route::Search(query) = &self.shell.route else {
            self.last_search_query = None;
            return;
        };
        if self.last_search_query.as_deref() == Some(query.as_str()) {
            return;
        }
        let query = query.clone();
        let results = match &self.library {
            Some(library) => match library.search(&query) {
                Ok(records) => records.into_iter().map(library_view_from_record).collect(),
                Err(error) => {
                    eprintln!(
                        "warning: local library search failed: {}",
                        error_category(&error)
                    );
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        self.shell.set_local_search_results(query.clone(), results);
        self.last_search_query = Some(query);
    }

    fn apply_library_intents(&mut self) {
        let intents = self.shell.take_library_intents();
        if intents.is_empty() {
            return;
        }
        let now = unix_now();
        let mut changed = false;
        let mut failed = false;
        if let Some(library) = &self.library {
            for intent in intents {
                match apply_library_intent(library, intent, now) {
                    Ok(()) => changed = true,
                    Err(error) => {
                        failed = true;
                        eprintln!(
                            "warning: local library write failed: {}",
                            error_category(&error)
                        );
                    }
                }
            }
        }
        if changed {
            self.refresh_library();
        }
        if failed {
            let language = self.shell.language;
            self.shell.status_message = Some(match language {
                Language::Vi => "Không ghi được thư viện cục bộ".to_owned(),
                Language::En => "Could not write the local library".to_owned(),
            });
        }
    }

    fn apply_cached_media(&mut self) {
        let mut fresh = Vec::new();
        while let Some(id) = self.media.take_cached_item() {
            if self.marked_cached.insert(id.clone()) {
                fresh.push(id);
            }
        }
        if fresh.is_empty() {
            return;
        }
        let records: Vec<LibraryItemRecord> = fresh
            .iter()
            .filter_map(|id| self.shell.feed.iter().find(|card| &card.id == id))
            .map(library_record_from_card)
            .collect();
        let mut changed = false;
        let mut failed = Vec::new();
        if let Some(library) = &self.library {
            let now = unix_now();
            for record in &records {
                match library.mark_cached(record, now) {
                    Ok(()) => changed = true,
                    Err(error) => {
                        failed.push(record.id.clone());
                        eprintln!(
                            "warning: local library cache marker failed: {}",
                            error_category(&error)
                        );
                    }
                }
            }
        }
        for id in failed {
            self.marked_cached.remove(&id);
        }
        if changed {
            self.refresh_library();
        }
    }

    /// Apply completed background app jobs before drawing the next frame.
    fn poll_app_jobs(&mut self) {
        while let Ok(message) = self.app_rx.try_recv() {
            match message {
                AppJobMessage::Login(result) => {
                    if !self.login_active {
                        continue;
                    }
                    self.login_active = false;
                    let language = self.shell.language;
                    match result {
                        Ok(true) => {
                            self.session_epoch = self.session_epoch.wrapping_add(1);
                            self.reset_session_state();
                            self.shell.set_signed_in(true);
                            self.shell.status_message = Some(match language {
                                Language::Vi => {
                                    "Đã đăng nhập TikTok. Phiên đã được lưu trên thiết bị."
                                        .to_owned()
                                }
                                Language::En => {
                                    "Signed in to TikTok. The session is saved on this device."
                                        .to_owned()
                                }
                            });
                        }
                        Ok(false) => {
                            self.shell.status_message = Some(match language {
                                Language::Vi => "Đã hủy đăng nhập.".to_owned(),
                                Language::En => "Sign-in cancelled.".to_owned(),
                            });
                        }
                        Err(error) => {
                            self.shell.status_message =
                                Some(describe_login_error(&error, language));
                        }
                    }
                }
                AppJobMessage::Logout(result) => {
                    if !self.logout_active {
                        continue;
                    }
                    self.logout_active = false;
                    let language = self.shell.language;
                    match result {
                        Ok(_cleared) => {
                            self.session_epoch = self.session_epoch.wrapping_add(1);
                            self.reset_session_state();
                            self.shell.set_signed_in(false);
                            self.shell.status_message = Some(match language {
                                Language::Vi => "Đã đăng xuất. Chế độ ẩn danh đang bật.".to_owned(),
                                Language::En => "Signed out. Anonymous mode is active.".to_owned(),
                            });
                        }
                        Err(error) => {
                            self.shell.status_message =
                                Some(describe_action_error(&error, language));
                        }
                    }
                }
                AppJobMessage::Following { epoch, result } => {
                    if epoch != self.session_epoch {
                        continue;
                    }
                    self.following_active = false;
                    let language = self.shell.language;
                    match result {
                        Ok(page) => {
                            let cards: Vec<FeedCard> =
                                page.items.iter().map(card_from_item).collect();
                            let has_more = page.has_more.unwrap_or(false);
                            self.shell.set_following_feed(cards, has_more);
                        }
                        Err(error) => {
                            self.shell
                                .fail_following(describe_action_error(&error, language));
                        }
                    }
                }
                AppJobMessage::FollowingMore { epoch, result } => {
                    if epoch != self.session_epoch {
                        continue;
                    }
                    self.following_more_active = false;
                    let language = self.shell.language;
                    match result {
                        Ok(more) => {
                            let cards: Vec<FeedCard> =
                                more.items.iter().map(card_from_item).collect();
                            self.shell.append_following_feed(cards, more.has_more);
                        }
                        Err(error) => {
                            self.shell
                                .fail_following(describe_action_error(&error, language));
                        }
                    }
                }
                AppJobMessage::ProfileVideos {
                    epoch,
                    seq,
                    handle,
                    result,
                } => {
                    if epoch != self.session_epoch || seq != self.profile_request_seq {
                        continue;
                    }
                    let language = self.shell.language;
                    match result {
                        Ok(cards) => self.shell.set_profile_videos(&handle, cards),
                        Err(error) => self
                            .shell
                            .fail_profile_videos(&handle, describe_action_error(&error, language)),
                    }
                }
                AppJobMessage::Search {
                    epoch,
                    seq,
                    query,
                    result,
                } => {
                    if epoch != self.session_epoch || seq != self.search_request_seq {
                        continue;
                    }
                    let language = self.shell.language;
                    match result {
                        Ok(page) => {
                            let cards: Vec<FeedCard> =
                                page.items.iter().map(card_from_item).collect();
                            let users: Vec<SearchUserView> = page
                                .users
                                .into_iter()
                                .map(|user| SearchUserView {
                                    user_id: user.id,
                                    unique_id: user.unique_id,
                                    nickname: user.nickname,
                                    signature: user.signature,
                                    verified: user.verified,
                                    sec_uid: user.sec_uid,
                                })
                                .collect();
                            self.shell.set_search_results(&query, cards, users);
                        }
                        Err(error) => self
                            .shell
                            .fail_search(&query, describe_action_error(&error, language)),
                    }
                }
                AppJobMessage::Comments {
                    epoch,
                    seq,
                    item_id,
                    result,
                } => {
                    if epoch != self.session_epoch {
                        continue;
                    }
                    let language = self.shell.language;
                    match result {
                        Ok(page) => {
                            let thread = comment_thread_from_page(&item_id, &page);
                            self.comment_cache.insert(item_id, thread.clone());
                            if seq == self.comments_request_seq {
                                self.shell.set_comment_thread(thread);
                            }
                        }
                        Err(error) => {
                            if seq == self.comments_request_seq {
                                self.shell
                                    .fail_comments_for(&item_id, describe_error(&error, language));
                            }
                        }
                    }
                }
                AppJobMessage::Social {
                    epoch,
                    intent,
                    result,
                } => {
                    if epoch != self.session_epoch {
                        continue;
                    }
                    self.social_active = false;
                    let language = self.shell.language;
                    self.shell.status_message = Some(match result {
                        Ok(()) => social_success_message(&intent, language),
                        Err(error) => describe_action_error(&error, language),
                    });
                }
                AppJobMessage::Upload { epoch, result } => {
                    if epoch != self.session_epoch {
                        continue;
                    }
                    self.upload_active = false;
                    let language = self.shell.language;
                    match result {
                        Ok(upload) => {
                            self.shell.set_upload_status(match language {
                                Language::Vi => format!(
                                    "Đã đăng video (project {}, video {})",
                                    upload.project_id, upload.video_id
                                ),
                                Language::En => format!(
                                    "Video uploaded (project {}, video {})",
                                    upload.project_id, upload.video_id
                                ),
                            });
                        }
                        Err(error) => {
                            self.shell
                                .set_upload_error(describe_action_error(&error, language));
                        }
                    }
                }
            }
        }
    }

    fn reset_session_state(&mut self) {
        self.following_active = false;
        self.following_more_active = false;
        self.profile_request_seq = self.profile_request_seq.wrapping_add(1);
        self.search_request_seq = self.search_request_seq.wrapping_add(1);
        self.comments_request_seq = self.comments_request_seq.wrapping_add(1);
        self.comment_cache.clear();
        self.shell.reset_comments();
        self.shell.reset_search();
        self.social_queue.clear();
        self.social_active = false;
        self.upload_active = false;
    }

    /// Consume one-shot shell intents and dispatch background workers.
    fn handle_app_requests(&mut self, ctx: egui::Context) {
        let login_requested = self.shell.take_login_request();
        let logout_requested = self.shell.take_logout_request();
        let signed_in = self.shell.is_signed_in();

        if let Some(item_id) = self.shell.take_comment_request() {
            let language = self.shell.language;
            if let Some(thread) = self.comment_cache.get(&item_id).cloned() {
                self.shell.set_comment_thread(thread);
            } else if self.offline_mode {
                self.shell
                    .fail_comments_for(&item_id, describe_offline_comments(language));
            } else if let Some(client) = self.app_client.clone() {
                self.comments_request_seq = self.comments_request_seq.wrapping_add(1);
                spawn_comments_job(
                    self.app_tx.clone(),
                    client,
                    ctx.clone(),
                    self.session_epoch,
                    self.comments_request_seq,
                    item_id,
                );
            } else {
                self.shell.fail_comments_for(
                    &item_id,
                    describe_action_error(
                        &AppError::Io("comment client unavailable".to_owned()),
                        language,
                    ),
                );
            }
        }

        if self.login_active || self.logout_active {
            let _ = self.shell.take_social_intents();
            let _ = self.shell.take_following_request();
            let _ = self.shell.take_following_more_request();
            let _ = self.shell.take_profile_videos_request();
            let _ = self.shell.take_upload_intents();
            let _ = self.shell.take_search_request();
            return;
        }

        if login_requested && !signed_in {
            let Some(client) = self.app_client.clone() else {
                return;
            };
            self.login_active = true;
            spawn_login_job(self.app_tx.clone(), client, ctx);
            return;
        }
        if logout_requested && signed_in {
            let Some(client) = self.app_client.clone() else {
                return;
            };
            self.logout_active = true;
            spawn_logout_job(self.app_tx.clone(), client, ctx);
            return;
        }

        let following_request = self.shell.take_following_request();
        let following_more_request = self.shell.take_following_more_request();
        let profile_request = self.shell.take_profile_videos_request();
        let social_intents = self.shell.take_social_intents();
        let upload_intents = self.shell.take_upload_intents();
        let search_request = self.shell.take_search_request();

        if let Some(query) = search_request {
            let language = self.shell.language;
            let client = if signed_in {
                self.app_client
                    .clone()
                    .filter(|client| client.is_signed_in())
            } else {
                None
            };
            match client {
                Some(client) => {
                    self.search_request_seq = self.search_request_seq.wrapping_add(1);
                    spawn_search_job(
                        self.app_tx.clone(),
                        client,
                        ctx.clone(),
                        self.session_epoch,
                        self.search_request_seq,
                        query,
                    );
                }
                None => self.shell.fail_search(
                    &query,
                    describe_action_error(
                        &AppError::Blocked {
                            barrier: Barrier::Authentication,
                            note: "sign in to search",
                        },
                        language,
                    ),
                ),
            }
        }

        if signed_in && !social_intents.is_empty() {
            self.social_queue.extend(social_intents);
        }

        if !signed_in {
            return;
        }
        let Some(client) = self.app_client.clone() else {
            return;
        };
        if !client.is_signed_in() {
            return;
        }

        if following_request && !self.following_active && !self.following_more_active {
            self.following_active = true;
            self.shell.set_following_loading(true);
            spawn_following_job(
                self.app_tx.clone(),
                client.clone(),
                ctx.clone(),
                self.session_epoch,
            );
        }
        if following_more_request && !self.following_active && !self.following_more_active {
            let seen: HashSet<String> = self
                .shell
                .following_feed()
                .iter()
                .filter(|card| !card.id.is_empty())
                .map(|card| card.id.clone())
                .collect();
            self.following_more_active = true;
            self.shell.set_following_loading(true);
            spawn_following_more_job(
                self.app_tx.clone(),
                client.clone(),
                ctx.clone(),
                self.session_epoch,
                seen,
            );
        }
        if let Some((handle, sec_uid)) = profile_request {
            self.profile_request_seq = self.profile_request_seq.wrapping_add(1);
            spawn_profile_videos_job(
                self.app_tx.clone(),
                client.clone(),
                ctx.clone(),
                self.session_epoch,
                self.profile_request_seq,
                handle,
                sec_uid,
            );
        }
        for intent in upload_intents {
            match intent {
                UploadIntent::PickFile => {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("MP4 video", &["mp4"])
                        .pick_file()
                    {
                        self.shell
                            .set_upload_path(path.to_string_lossy().into_owned());
                    }
                }
                UploadIntent::Upload { path, caption } => {
                    if !self.upload_active {
                        self.upload_active = true;
                        self.shell.set_upload_busy(true);
                        spawn_upload_job(
                            self.app_tx.clone(),
                            client.clone(),
                            ctx.clone(),
                            self.session_epoch,
                            path,
                            caption,
                        );
                    }
                }
            }
        }
        if self.social_active {
            return;
        }
        let Some(intent) = self.social_queue.pop_front() else {
            return;
        };
        self.social_active = true;
        spawn_social_job(self.app_tx.clone(), client, ctx, self.session_epoch, intent);
    }
}

#[cfg(feature = "window")]
impl eframe::App for WindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.media.update(&mut self.shell);
        self.poll_app_jobs();
        self.sync_local_search();
        self.shell.ui(ui);
        self.apply_library_intents();
        self.apply_cached_media();
        self.handle_app_requests(ui.ctx().clone());

        if let Some(job) = &mut self.screenshot {
            job.frames += 1;
            let active_id = self
                .shell
                .feed
                .get(self.shell.pager.nearest_index())
                .map(|card| card.id.clone());
            let error_shown = self
                .shell
                .playback_ui()
                .and_then(|snapshot| snapshot.error.as_ref())
                .is_some();
            // Only the For You route paints the video stage; on Settings and
            // other routes a missing frame must not hold the capture until the
            // timeout.
            let video_ready = if self.shell.route != Route::ForYou {
                true
            } else {
                match &active_id {
                    Some(id) if self.media.expects_video() && !error_shown => {
                        match self.shell.video_frame_pts_ms(id) {
                            Some(pts) => job.wait_pts_ms.is_none_or(|target| pts >= target - 100),
                            None => false,
                        }
                    }
                    _ => true,
                }
            };
            if !job.requested && job.frames >= job.warmup && video_ready {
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
            if job.started.elapsed() > Duration::from_secs(10) {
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
// Headless media bench
// ---------------------------------------------------------------------------

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

fn wait_for_frame(engine: &PlaybackEngine, timeout: Duration) -> Option<tiktok_media::Frame> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(frame) = engine.take_frame() {
            return Some(frame);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

/// Decode every video sample synchronously (no wall-clock pacing) to report the
/// real H.264 decode + RGBA conversion throughput of this build.
fn decode_all_frames(movie: &Movie, bytes: &[u8]) -> Result<(usize, f64, f64), CliError> {
    let mut backend = OpenH264Backend::new(&movie.video.avc)
        .map_err(|error| CliError::Failed(format!("decoder init: {error}")))?;
    let started = Instant::now();
    let mut frames = 0usize;
    for index in 0..movie.video.samples.len() {
        let sample = movie
            .video_sample(bytes, index)
            .map_err(|error| CliError::Failed(format!("sample {index}: {error}")))?;
        let pts = movie.video_pts_ms(&movie.video.samples[index]);
        if backend
            .decode(sample, pts)
            .map_err(|error| CliError::Failed(format!("decode sample {index}: {error}")))?
            .is_some()
        {
            frames += 1;
        }
    }
    for _ in backend
        .flush()
        .map_err(|error| CliError::Failed(format!("decoder flush: {error}")))?
    {
        frames += 1;
    }
    let elapsed = started.elapsed().as_secs_f64();
    let fps = frames as f64 / elapsed.max(f64::EPSILON);
    Ok((frames, elapsed, fps))
}

fn media_bench_mode(options: &Options) -> Result<ExitCode, CliError> {
    let path = bench_media_candidate(options)?;
    // Headless benches stay deterministic: decode audio into the null sink
    // unless the operator explicitly asked for a device with --audio.
    let audio_mode = if options.audio_explicit {
        options.audio
    } else {
        AudioOutputMode::Silent
    };
    let read_started = Instant::now();
    let bytes = std::fs::read(&path)
        .map_err(|error| CliError::Failed(format!("read {}: {error}", path.display())))?;
    let read_ms = elapsed_ms(read_started);
    let parse_started = Instant::now();
    let movie = Movie::parse(&bytes)
        .map_err(|error| CliError::Failed(format!("parse {}: {error}", path.display())))?;
    let parse_ms = elapsed_ms(parse_started);
    let audio = movie
        .audio
        .as_ref()
        .map(|track| {
            format!(
                "{} {}Hz {}ch",
                track.codec, track.sample_rate, track.channels
            )
        })
        .unwrap_or_else(|| "none".to_owned());
    println!(
        "media-bench file={} bytes={} clip={}x{} duration_ms={} video_samples={} keyframes={} audio={} read_ms={read_ms:.2} parse_ms={parse_ms:.2}",
        path.display(),
        bytes.len(),
        movie.video.width,
        movie.video.height,
        movie.duration_ms,
        movie.video.samples.len(),
        movie
            .video
            .samples
            .iter()
            .filter(|sample| sample.keyframe)
            .count(),
        audio
    );

    let (decoded, decode_s, decode_fps) = decode_all_frames(&movie, &bytes)?;
    println!(
        "media-bench decode_frames={decoded} decode_s={decode_s:.3} decode_fps={decode_fps:.2} note=H.264 decode+RGBA conversion, no pacing"
    );

    let open_started = Instant::now();
    let mut engine = PlaybackEngine::open(
        &path,
        PlayerOptions {
            loop_enabled: true,
            max_queue: DEFAULT_READY_FRAMES,
            audio: audio_mode,
        },
    )
    .map_err(|error| CliError::Failed(format!("open {}: {error}", path.display())))?;
    let open_ms = elapsed_ms(open_started);
    let first_started = Instant::now();
    let first = wait_for_frame(&engine, Duration::from_secs(10))
        .ok_or_else(|| CliError::Failed("no decoded frame within 10 s".to_owned()))?;
    let first_frame_ms = elapsed_ms(first_started);
    println!(
        "media-bench open_ms={open_ms:.2} first_frame_ms={first_frame_ms:.2} first_frame_pts_ms={}",
        first.pts_ms
    );

    let duration_ms = engine.snapshot().duration_ms.max(1);
    let content_fps = movie.video.samples.len() as f64 / (duration_ms as f64 / 1000.0);
    let play_started = Instant::now();
    let mut presented = 0_u64;
    let mut first_present: Option<Instant> = None;
    let mut last_present: Option<Instant> = None;
    let mut max_gap_ms = 0.0_f64;
    let mut loops = 0_u64;
    let mut previous_position = engine.snapshot().position_ms;
    let mut max_drift_ms = 0.0_f64;
    let mut drift_sum_ms = 0.0_f64;
    let mut drift_samples = 0_u64;
    while play_started.elapsed() < Duration::from_secs(6) {
        let position = engine.snapshot().position_ms;
        let wrapped = position + duration_ms / 2 < previous_position;
        if let Some(frame) = engine.take_frame() {
            let now = Instant::now();
            if first_present.is_none() {
                first_present = Some(now);
            }
            if let Some(last) = last_present {
                let gap = now.saturating_duration_since(last).as_secs_f64() * 1000.0;
                max_gap_ms = max_gap_ms.max(gap);
            }
            last_present = Some(now);
            presented += 1;
            // Presentation drift: the engine clock minus the PTS of the frame
            // the stage is actually about to show. Loop-boundary samples are
            // skipped because the clock and frame belong to different cycles.
            if !wrapped {
                let drift = (position as i64 - frame.pts_ms).unsigned_abs() as f64;
                max_drift_ms = max_drift_ms.max(drift);
                drift_sum_ms += drift;
                drift_samples += 1;
            }
        }
        if wrapped {
            loops += 1;
        }
        previous_position = position;
        std::thread::sleep(Duration::from_millis(2));
    }
    let play_elapsed = play_started.elapsed().as_secs_f64();
    let interval_s = first_present
        .zip(last_present)
        .map(|(first, last)| last.saturating_duration_since(first).as_secs_f64())
        .unwrap_or(play_elapsed)
        .max(f64::EPSILON);
    let presented_fps = (presented.saturating_sub(1)) as f64 / interval_s;
    let played = engine.snapshot();
    let mean_drift_ms = if drift_samples > 0 {
        drift_sum_ms / drift_samples as f64
    } else {
        0.0
    };
    println!(
        "media-bench playback_s={play_elapsed:.3} presented_frames={presented} presented_fps={presented_fps:.2} content_fps={content_fps:.2} loops={loops} max_present_gap_ms={max_gap_ms:.2} decoded={} dropped={} queue={}/{}",
        played.decoded_frames, played.dropped_frames, played.queue_len, played.max_queue
    );
    match &played.audio_status {
        Some(status) => println!(
            "media-bench av_drift_max_ms={max_drift_ms:.2} av_drift_mean_ms={mean_drift_ms:.2} drift_samples={drift_samples} audio_sink={} audio_master={} audio_latency_ms={:.2} audio_underruns={} audio_decoded_s={:.3}",
            status.output.label(),
            status.master_clock,
            status.latency_ms,
            status.underruns,
            status.pcm_frames as f64 / f64::from(status.sink_sample_rate.max(1)),
        ),
        None => println!(
            "media-bench av_drift_max_ms=n/a av_drift_mean_ms=n/a drift_samples=0 audio_sink=off audio_error={}",
            played.audio_error.as_deref().unwrap_or("none")
        ),
    }

    // Warm 50% seek is the roadmap gate; 25% and 75% are reported for range.
    engine.set_playing(false);
    engine.set_loop(false);
    let warm_target = (duration_ms as f64 * 0.1).round() as u64;
    let warm_started = Instant::now();
    engine.seek_ms(warm_target);
    let _ = wait_for_seek_frame(&engine, warm_target, Duration::from_secs(10))
        .ok_or_else(|| CliError::Failed("warm-up seek produced no frame".to_owned()))?;
    let warmup_seek_ms = elapsed_ms(warm_started);
    let mut seeks = Vec::new();
    for (label, fraction) in [("50", 0.5_f64), ("25", 0.25), ("75", 0.75)] {
        let target = (duration_ms as f64 * fraction).round() as u64;
        engine.seek_ms(target);
        let (pts, latency_ms) = wait_for_seek_frame(&engine, target, Duration::from_secs(10))
            .ok_or_else(|| CliError::Failed(format!("{label}% seek produced no frame")))?;
        println!("media-bench seek_{label}pct_ms={latency_ms:.2} target_ms={target} pts_ms={pts}");
        seeks.push((label, latency_ms));
    }
    println!("media-bench warmup_seek_ms={warmup_seek_ms:.2}");

    let switch_started = Instant::now();
    engine.close();
    drop(engine);
    let mut switched = PlaybackEngine::open(
        &path,
        PlayerOptions {
            loop_enabled: true,
            max_queue: DEFAULT_READY_FRAMES,
            audio: audio_mode,
        },
    )
    .map_err(|error| CliError::Failed(format!("switch open: {error}")))?;
    let switch_open_ms = elapsed_ms(switch_started);
    let switch_first_started = Instant::now();
    let switched_first = wait_for_frame(&switched, Duration::from_secs(10))
        .ok_or_else(|| CliError::Failed("switched engine produced no frame".to_owned()))?;
    let switch_first_frame_ms = elapsed_ms(switch_first_started);
    switched.close();
    println!(
        "media-bench switch_open_ms={switch_open_ms:.2} switch_first_frame_ms={switch_first_frame_ms:.2} switch_first_frame_pts_ms={}",
        switched_first.pts_ms
    );

    let frame_bytes = u64::from(movie.video.width)
        .saturating_mul(u64::from(movie.video.height))
        .saturating_mul(4);
    let queue_bytes = frame_bytes.saturating_mul(DEFAULT_READY_FRAMES as u64);
    println!(
        "media-bench queue_frames={} frame_bytes={} queue_bytes={} queue_mib={:.1} note=bounded decoded-frame queue + one live texture per visible item; no per-item decoded video cache; process RSS is measured externally",
        DEFAULT_READY_FRAMES,
        frame_bytes,
        queue_bytes,
        queue_bytes as f64 / (1024.0 * 1024.0)
    );

    let mut failures = Vec::new();
    let seek_50 = seeks
        .iter()
        .find(|(label, _)| *label == "50")
        .map(|(_, latency)| *latency)
        .unwrap_or(f64::INFINITY);
    if seek_50 >= 300.0 {
        failures.push(format!(
            "warm 50% seek {seek_50:.1} ms exceeds the 300 ms gate"
        ));
    }
    if presented_fps + 1.5 < content_fps {
        failures.push(format!(
            "6 s playback presented {presented_fps:.2} fps against {content_fps:.2} fps content"
        ));
    }
    if switch_open_ms >= 150.0 {
        failures.push(format!(
            "engine switch blocked {switch_open_ms:.1} ms, above the 150 ms gate"
        ));
    }
    if let Some(status) = &played.audio_status
        && status.master_clock
        && max_drift_ms >= 50.0
    {
        failures.push(format!(
            "max A/V drift {max_drift_ms:.1} ms exceeds the 50 ms gate"
        ));
    }
    if failures.is_empty() {
        println!("media-bench verdict=PASS");
        Ok(ExitCode::SUCCESS)
    } else {
        for failure in &failures {
            eprintln!("media-bench FAIL: {failure}");
        }
        println!("media-bench verdict=FAIL");
        Ok(ExitCode::FAILURE)
    }
}

/// Process resident memory in bytes, or 0 when the platform probe fails.
fn rss_bytes() -> u64 {
    memory_stats::memory_stats()
        .map(|stats| stats.physical_mem as u64)
        .unwrap_or(0)
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Cycle through `--items` feed items, opening and fully closing a real engine
/// for each. Each iteration exercises the decoder, the bounded frame queue, the
/// audio producer/sink and the seek path, then proves they are torn down. RSS is
/// sampled after every item, so linear growth would be visible.
fn memory_bench_mode(options: &Options) -> Result<ExitCode, CliError> {
    let path = bench_media_candidate(options)?;
    let audio_mode = if options.audio_explicit {
        options.audio
    } else {
        AudioOutputMode::Silent
    };
    let items = options.items.max(1);
    let bytes = std::fs::read(&path)
        .map_err(|error| CliError::Failed(format!("read {}: {error}", path.display())))?;
    let movie = Movie::parse(&bytes)
        .map_err(|error| CliError::Failed(format!("parse {}: {error}", path.display())))?;
    println!(
        "memory-bench media={} items={items} audio={} clip={}x{} duration_ms={} build={}",
        path.display(),
        audio_mode.label(),
        movie.video.width,
        movie.video.height,
        movie.duration_ms,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
    );

    let baseline = rss_bytes();
    let mut samples: Vec<u64> = Vec::with_capacity(items);
    let mut decoded_total = 0_u64;
    let mut dropped_total = 0_u64;
    for index in 0..items {
        let started = Instant::now();
        let mut engine = PlaybackEngine::open_bytes(
            bytes.clone(),
            PlayerOptions {
                loop_enabled: false,
                max_queue: DEFAULT_READY_FRAMES,
                audio: audio_mode,
            },
        )
        .map_err(|error| CliError::Failed(format!("item {index} open: {error}")))?;
        let mut frames = 0_u64;
        let deadline = Instant::now() + Duration::from_millis(350);
        while Instant::now() < deadline {
            if engine.take_frame().is_some() {
                frames += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        engine.seek_ms(movie.duration_ms / 2);
        let _ = wait_for_frame(&engine, Duration::from_millis(300));
        let snapshot = engine.snapshot();
        decoded_total += snapshot.decoded_frames;
        dropped_total += snapshot.dropped_frames;
        let audio_master = snapshot
            .audio_status
            .as_ref()
            .is_some_and(|status| status.master_clock);
        engine.close();
        drop(engine);
        let rss = rss_bytes();
        samples.push(rss);
        println!(
            "memory-bench item={index} frames={frames} decoded={} dropped={} queue={}/{} audio_master={audio_master} rss_mib={:.1} elapsed_ms={:.0}",
            snapshot.decoded_frames,
            snapshot.dropped_frames,
            snapshot.queue_len,
            snapshot.max_queue,
            mib(rss),
            elapsed_ms(started),
        );
    }

    // Give the allocator a moment to release per-engine buffers before the
    // final sample, so the reported value is steady state rather than a spike.
    std::thread::sleep(Duration::from_millis(150));
    let final_rss = rss_bytes();
    let peak = samples.iter().copied().max().unwrap_or(final_rss);
    let first = samples.first().copied().unwrap_or(baseline);
    let growth = final_rss.saturating_sub(baseline);
    let peak_growth = peak.saturating_sub(baseline);
    let bounded_growth = final_rss.saturating_sub(first);
    let mut failures = Vec::new();
    // The decoded queue alone is max_queue × width × height × 4 (≈66 MiB for
    // this 1080×1920 fixture), so the peak is expected; the gate is that it
    // does not keep climbing with the number of items.
    if peak_growth >= 192 * 1024 * 1024 {
        failures.push(format!(
            "peak RSS grew {:.1} MiB above baseline (limit 192 MiB)",
            mib(peak_growth)
        ));
    }
    if items > 1 && bounded_growth >= 24 * 1024 * 1024 {
        failures.push(format!(
            "RSS grew {:.1} MiB from item 0 to item {} (limit 24 MiB), cache is not bounded",
            mib(bounded_growth),
            items - 1
        ));
    }
    println!(
        "memory-bench baseline_mib={:.1} peak_mib={:.1} final_mib={:.1} growth_mib={:.1} peak_growth_mib={:.1} slope_mib_per_item={:.3} decoded_total={decoded_total} dropped_total={dropped_total}",
        mib(baseline),
        mib(peak),
        mib(final_rss),
        mib(growth),
        mib(peak_growth),
        mib(bounded_growth) / (items.max(2) - 1) as f64,
    );
    if failures.is_empty() {
        println!("memory-bench verdict=PASS");
        Ok(ExitCode::SUCCESS)
    } else {
        for failure in &failures {
            eprintln!("memory-bench FAIL: {failure}");
        }
        println!("memory-bench verdict=FAIL");
        Ok(ExitCode::FAILURE)
    }
}

/// Seek while paused and wait for the preview frame at (or just before) the
/// target. Returns the frame PTS and the measured latency.
fn wait_for_seek_frame(
    engine: &PlaybackEngine,
    target_ms: u64,
    timeout: Duration,
) -> Option<(i64, f64)> {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if let Some(frame) = engine.take_frame()
            && frame.pts_ms >= target_ms as i64 - 80
        {
            return Some((frame.pts_ms, elapsed_ms(started)));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    None
}

// ---------------------------------------------------------------------------
// Headless egui bench
// ---------------------------------------------------------------------------

fn bench_mode(options: &Options) -> Result<ExitCode, CliError> {
    let path = fixture_path(options);
    let loaded = load_offline_data(options);
    let feed = loaded.cards;
    if feed.is_empty() {
        return Err(CliError::Failed(format!(
            "no feed items from {}: {}",
            path.display(),
            loaded
                .feed_error
                .unwrap_or_else(|| "unknown parse failure".to_owned())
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
    fn session_cookie_validation_normalizes_domains_and_rejects_bad_values() {
        assert_eq!(
            normalize_session_cookie_domain(None).as_deref(),
            Some("tiktok.com")
        );
        assert_eq!(
            normalize_session_cookie_domain(Some(".www.TikTok.com")).as_deref(),
            Some("www.tiktok.com")
        );
        assert_eq!(
            normalize_session_cookie_domain(Some("tiktok.com.")).as_deref(),
            Some("tiktok.com")
        );
        assert_eq!(
            normalize_session_cookie_domain(Some(".")).as_deref(),
            Some("tiktok.com")
        );
        assert_eq!(normalize_session_cookie_domain(Some("evil.com")), None);
        assert_eq!(normalize_session_cookie_domain(Some("badtiktok.com")), None);
        assert_eq!(
            normalize_session_cookie_domain(Some("tiktok.com.evil")),
            None
        );
        assert!(valid_session_cookie_name("sessionid"));
        assert!(valid_session_cookie_name("tt_csrf_token"));
        assert!(!valid_session_cookie_name(""));
        assert!(!valid_session_cookie_name("bad name"));
        assert!(!valid_session_cookie_name("bad;name"));
        assert!(valid_session_cookie_value("abc123-_.~"));
        assert!(!valid_session_cookie_value(""));
        assert!(!valid_session_cookie_value("has space"));
        assert!(!valid_session_cookie_value("bad;value"));
        assert!(!valid_session_cookie_value("bad,value"));
        assert!(!valid_session_cookie_value("line\nbreak"));
    }

    #[test]
    fn session_cookie_parts_normalize_and_detect_signed_in_cookies() {
        let cookie = session_cookie_from_parts(
            "sessionid",
            "abc123",
            Some(".tiktok.com"),
            Some(""),
            true,
            true,
            Some(2_000),
            1_000,
        )
        .expect("valid session cookie");
        assert_eq!(cookie.domain, "tiktok.com");
        assert_eq!(cookie.path, "/");
        assert!(cookie.secure);
        assert!(cookie.http_only);
        assert_eq!(cookie.expires_at, Some(2_000));

        assert!(
            session_cookie_from_parts(
                "sessionid",
                "abc123",
                Some(".tiktok.com"),
                None,
                true,
                true,
                Some(1_000),
                1_000,
            )
            .is_none(),
            "an expired cookie must be dropped"
        );
        assert!(
            session_cookie_from_parts(
                "sessionid",
                "abc123",
                Some("evil.example"),
                None,
                true,
                true,
                None,
                1_000,
            )
            .is_none(),
            "a third-party cookie must be dropped"
        );
        assert!(
            session_cookie_from_parts("bad name", "abc123", None, None, false, false, None, 1_000,)
                .is_none()
        );
        assert!(
            session_cookie_from_parts(
                "sessionid",
                "bad;value",
                None,
                None,
                false,
                false,
                None,
                1_000,
            )
            .is_none()
        );

        let ttwid =
            session_cookie_from_parts("ttwid", "device", None, None, false, false, None, 1_000)
                .expect("ttwid cookie");
        assert!(!session_cookies_signed_in(&[]));
        assert!(!session_cookies_signed_in(&[ttwid]));
        for name in SESSION_AUTH_COOKIE_NAMES {
            let cookie =
                session_cookie_from_parts(name, "value", None, None, true, true, None, 1_000)
                    .expect("auth cookie");
            assert!(session_cookies_signed_in(&[cookie]), "{name}");
        }
    }

    #[test]
    fn action_and_login_errors_are_localized_without_leaking_raw_text() {
        let auth = AppError::Blocked {
            barrier: Barrier::Authentication,
            note: "raw-auth-note",
        };
        let vi = describe_action_error(&auth, Language::Vi);
        let en = describe_action_error(&auth, Language::En);
        assert!(vi.contains("Phiên đăng nhập"), "{vi}");
        assert!(en.contains("session is missing"), "{en}");
        assert!(!vi.contains("raw-auth-note") && !en.contains("raw-auth-note"));

        let waf = AppError::Blocked {
            barrier: Barrier::WafChallenge,
            note: "raw-waf-note",
        };
        let vi = describe_action_error(&waf, Language::Vi);
        let en = describe_action_error(&waf, Language::En);
        assert!(vi.contains("WAF"), "{vi}");
        assert!(en.contains("WAF"), "{en}");
        assert!(!en.contains("raw-waf-note"));

        let limited = AppError::RateLimited {
            retry_after: Some(7),
        };
        let vi = describe_action_error(&limited, Language::Vi);
        let en = describe_action_error(&limited, Language::En);
        assert!(vi.contains("429") && vi.contains("Retry-After=7s."), "{vi}");
        assert!(en.contains("429") && en.contains("Retry-After=7s."), "{en}");

        let network = AppError::Network {
            message: "raw-network-detail",
        };
        let vi = describe_action_error(&network, Language::Vi);
        let en = describe_action_error(&network, Language::En);
        assert!(vi.contains("kết nối mạng"), "{vi}");
        assert!(en.contains("Network error"), "{en}");
        assert!(!en.contains("raw-network-detail"));

        let policy = AppError::Policy("raw-policy-detail".to_owned());
        let login_vi = describe_login_error(&policy, Language::Vi);
        let login_en = describe_login_error(&policy, Language::En);
        assert!(login_vi.contains("phiên TikTok hợp lệ"), "{login_vi}");
        assert!(login_en.contains("valid TikTok session"), "{login_en}");
        assert!(!login_en.contains("raw-policy-detail"));

        let io = AppError::Io("raw-io-detail".to_owned());
        let login_vi = describe_login_error(&io, Language::Vi);
        let login_en = describe_login_error(&io, Language::En);
        assert!(login_vi.contains("cửa sổ đăng nhập"), "{login_vi}");
        assert!(login_en.contains("sign-in window"), "{login_en}");
        assert!(!login_en.contains("raw-io-detail"));
    }

    #[test]
    fn the_fixture_maps_to_two_cards_with_real_dimensions() {
        let options = Options {
            fixture: Some(default_fixture()),
            ..Default::default()
        };
        let loaded = load_offline_data(&options);
        assert!(loaded.feed_error.is_none(), "{:?}", loaded.feed_error);
        assert_eq!(loaded.cards.len(), 2);
        assert_eq!(loaded.cards[0].id, "7697248772358769938");
        assert_eq!(loaded.cards[0].width, 576);
        assert_eq!(loaded.cards[0].height, 1024);
        assert!(!loaded.cards[0].author_handle.is_empty());
        assert!(loaded.cards.iter().all(|card| card.duration_s > 0));
        assert_eq!(loaded.posters.len(), 1);
        assert_eq!(loaded.posters[0].1.width, 4);
        assert!(loaded.comment_thread.is_some());
        assert!(loaded.comments_error.is_none());
        let profile = loaded.profile.expect("profile fixture");
        assert_eq!(profile.handle, "tiktok");
        assert!(profile.verified);
        assert!(!loaded.suggestions.is_empty());
    }

    fn media_fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/media/testh264_3s.mp4")
    }

    #[test]
    fn explicit_media_must_exist_and_default_has_no_local_clip() {
        let explicit = local_media_candidate(&Options {
            media: Some(media_fixture()),
            ..Default::default()
        })
        .expect("existing explicit media");
        assert_eq!(explicit, Some(media_fixture()));

        let missing = local_media_candidate(&Options {
            media: Some(PathBuf::from("definitely-not-a-clip.mp4")),
            ..Default::default()
        });
        assert!(matches!(missing, Err(CliError::Failed(_))));

        let disabled = local_media_candidate(&Options {
            no_media: true,
            ..Default::default()
        })
        .expect("no media is not an error");
        assert!(disabled.is_none());

        let default = local_media_candidate(&Options::default()).expect("default is not an error");
        assert!(
            default.is_none(),
            "default run must not select a local clip: {default:?}"
        );
    }

    #[cfg(feature = "window")]
    #[tokio::test]
    async fn offline_live_load_reports_connection_error_without_fixture_fallback() {
        for (language, expected) in [
            (Language::Vi, "kết nối mạng"),
            (Language::En, "No network connection"),
        ] {
            let base = Url::parse("http://127.0.0.1:9").expect("loopback url");
            let client = AnonymousClient::for_tests(base, None).expect("loopback client");
            let loaded = load_live_data_with_client(
                client,
                &Options {
                    language,
                    ..Default::default()
                },
            )
            .await;
            assert!(loaded.cards.is_empty());
            assert!(loaded.posters.is_empty());
            assert!(loaded.comment_thread.is_none());
            assert!(loaded.comments_error.is_none());
            assert!(loaded.profile.is_none());
            assert!(loaded.suggestions.is_empty());
            assert!(loaded.media.is_none());
            let error = loaded.feed_error.expect("feed error");
            assert!(error.contains(expected), "{error}");
            let note = loaded.source_note.expect("source note");
            assert!(note.contains("feed=error"), "{note}");
            assert!(note.contains("no fixture fallback"), "{note}");
        }
    }

    #[cfg(feature = "window")]
    #[test]
    fn offline_media_maps_carry_urls_but_no_client() {
        let options = Options {
            offline: true,
            fixture: Some(default_fixture()),
            ..Default::default()
        };
        let loaded = load_offline_data(&options);
        let media = loaded.media.expect("media maps");
        assert!(media.client.is_none());
        assert!(!media.allow_streaming);
        assert!(!media.urls.is_empty());
        assert!(!media.covers.is_empty());
        assert!(media.urls.values().all(|url| url.starts_with("https://")));
    }

    #[cfg(feature = "window")]
    #[test]
    fn media_cache_budget_is_mebibytes_and_saturates() {
        assert_eq!(media_cache_budget_bytes(384), 384 * 1024 * 1024);
        assert_eq!(media_cache_budget_bytes(0), 0);
        assert_eq!(media_cache_budget_bytes(u64::MAX), u64::MAX);
    }

    #[test]
    fn the_selected_variant_is_a_real_fixture_url() {
        let page = load_fixture_page(&default_fixture()).expect("fixture page");
        let item = page.items.first().expect("first item");
        let url = selected_media_url(item).expect("media url");
        assert!(url.starts_with("https://"), "{url}");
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

    #[test]
    fn probe_categories_and_messages_are_redacted_and_honest() {
        let blocked = AppError::Blocked {
            barrier: tiktok_core::Barrier::WafChallenge,
            note: "https://www.tiktok.com/foryou?secret=1",
        };
        assert_eq!(error_category(&blocked), "blocked:B1");
        let message = describe_error(&blocked, Language::En);
        assert!(message.contains("WAF"), "{message}");
        assert!(!message.contains("secret"), "{message}");
        assert!(!message.contains("http"), "{message}");

        let limited = AppError::RateLimited {
            retry_after: Some(60),
        };
        assert_eq!(error_category(&limited), "rate-limited:retry-after=60s");
        assert!(describe_error(&limited, Language::Vi).contains("429"));

        let network = AppError::Network {
            message: "connection failed",
        };
        assert_eq!(error_category(&network), "network:connection failed");
        assert!(describe_error(&network, Language::En).contains("Network error"));
        assert_eq!(
            error_category(&AppError::Transport { status: 503 }),
            "http:503"
        );
    }

    #[test]
    fn library_card_mapping_round_trips_metadata_and_local_flags() {
        let loaded = load_offline_data(&Options {
            fixture: Some(default_fixture()),
            ..Default::default()
        });
        let card = loaded.cards[0].clone();
        let record = library_record_from_card(&card);
        assert_eq!(record.id, card.id);
        assert_eq!(record.caption, card.caption);
        assert_eq!(record.author_handle, card.author_handle);
        assert_eq!(record.width, card.width);
        assert_eq!(record.height, card.height);
        assert!(!record.liked && !record.bookmarked);
        assert_eq!(record.view_count, 0);

        let mut stored = record;
        stored.liked = true;
        stored.bookmarked = true;
        stored.saved_at = Some(1_700_000_000);
        stored.last_viewed_at = Some(1_700_000_100);
        stored.cached_at = Some(1_700_000_200);
        stored.view_count = 3;
        let view = library_view_from_record(stored);
        assert_eq!(view.card.id, card.id);
        assert_eq!(view.card.caption, card.caption);
        assert_eq!(view.card.author_handle, card.author_handle);
        assert_eq!(view.card.published, card.published);
        assert!(view.liked && view.bookmarked);
        assert_eq!(view.saved_at, Some(1_700_000_000));
        assert_eq!(view.last_viewed_at, Some(1_700_000_100));
        assert_eq!(view.cached_at, Some(1_700_000_200));
        assert_eq!(view.view_count, 3);
    }

    #[test]
    fn library_intents_persist_to_sqlite_and_feed_local_search() {
        let store = open_memory_store().expect("store");
        let library = LibraryService::new(store);
        let loaded = load_offline_data(&Options {
            fixture: Some(default_fixture()),
            ..Default::default()
        });
        let first = loaded.cards[0].clone();
        let second = loaded.cards[1].clone();

        apply_library_intent(&library, LibraryIntent::Viewed(first.clone()), 100).expect("view");
        apply_library_intent(
            &library,
            LibraryIntent::SetLiked {
                card: first.clone(),
                liked: true,
            },
            110,
        )
        .expect("like");
        apply_library_intent(
            &library,
            LibraryIntent::SetBookmarked {
                card: second.clone(),
                bookmarked: true,
            },
            120,
        )
        .expect("bookmark");
        library
            .mark_cached(&library_record_from_card(&first), 130)
            .expect("cached");

        let history = library.history().expect("history");
        assert_eq!(history[0].id, first.id);
        assert_eq!(history[0].view_count, 1);
        assert!(history[0].liked);
        assert_eq!(history[0].cached_at, Some(130));
        let saved = library.saved().expect("saved");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, second.id);
        assert!(saved[0].bookmarked);
        assert_eq!(saved[0].saved_at, Some(120));
        let liked = library.liked().expect("liked");
        assert_eq!(liked.len(), 1);
        assert_eq!(liked[0].id, first.id);
        assert_eq!(liked[0].saved_at, Some(110));

        let token = first
            .caption
            .chars()
            .find(|ch| ch.is_alphanumeric())
            .map(|ch| ch.to_string())
            .unwrap_or_default();
        assert!(!token.is_empty());
        let found = library.search(&token).expect("search");
        assert!(found.iter().any(|record| record.id == first.id));

        apply_library_intent(&library, LibraryIntent::ClearHistory, 200).expect("clear");
        assert!(library.history().expect("history").is_empty());
        assert_eq!(library.saved().expect("saved").len(), 1);
        assert_eq!(library.liked().expect("liked").len(), 1);
    }

    #[cfg(feature = "window")]
    #[test]
    fn app_icon_decodes_the_embedded_256_png() {
        let icon = app_icon().expect("icon asset decodes");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] != 0)
        );
    }

    #[cfg(feature = "window")]
    fn feed_cards(count: usize) -> Vec<FeedCard> {
        let loaded = load_offline_data(&Options {
            fixture: Some(default_fixture()),
            ..Default::default()
        });
        let base = loaded.cards[0].clone();
        (0..count)
            .map(|index| {
                let mut card = base.clone();
                card.id = format!("item-{index}");
                card
            })
            .collect()
    }

    #[cfg(feature = "window")]
    fn offline_runtime(allow_streaming: bool, urls: HashMap<String, String>) -> MediaRuntime {
        MediaRuntime::new(
            None,
            MediaSetup {
                service: MediaService::cache_only(None),
                feed_client: None,
                urls,
                covers: HashMap::new(),
                allow_streaming,
                allow_cached: false,
            },
            None,
            AudioOutputMode::Off,
            Language::En,
        )
    }

    #[cfg(feature = "window")]
    #[test]
    fn media_jobs_cancel_active_prefetch_and_drop() {
        let mut jobs = MediaJobs::new();
        let active = MediaJob::new("active".to_owned());
        let active_flag = Arc::clone(&active.cancel);
        jobs.active = Some(active);
        let kept = MediaJob::new("kept".to_owned());
        let kept_flag = Arc::clone(&kept.cancel);
        let dropped = MediaJob::new("dropped".to_owned());
        let dropped_flag = Arc::clone(&dropped.cancel);
        jobs.prefetch.push(kept);
        jobs.prefetch.push(dropped);

        jobs.cancel_prefetch_item("dropped");
        assert!(dropped_flag.load(Ordering::Relaxed));
        assert!(!kept_flag.load(Ordering::Relaxed));
        assert_eq!(jobs.prefetch.len(), 1);
        assert_eq!(jobs.prefetch[0].item_id, "kept");

        jobs.cancel_active();
        assert!(active_flag.load(Ordering::Relaxed));
        assert!(jobs.active.is_none());
        assert!(!kept_flag.load(Ordering::Relaxed));

        let seek = MediaJob::new("seek".to_owned());
        seek.request_seek(2_500);
        assert_eq!(
            *seek
                .pending_seek
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Some(2_500)
        );
        let pending_flag = Arc::clone(&seek.cancel);
        jobs.active = Some(seek);
        let leftover = MediaJob::new("leftover".to_owned());
        let leftover_flag = Arc::clone(&leftover.cancel);
        jobs.prefetch.push(leftover);

        drop(jobs);
        assert!(pending_flag.load(Ordering::Relaxed));
        assert!(leftover_flag.load(Ordering::Relaxed));
    }

    #[cfg(feature = "window")]
    #[test]
    fn media_runtime_placeholder_snapshot_and_switch_cancellation() {
        let mut shell = Shell::new(feed_cards(2));
        shell.set_language(Language::En);
        let mut runtime = offline_runtime(false, HashMap::new());

        runtime.update(&mut shell);
        let snapshot = shell.playback_ui().expect("placeholder snapshot");
        assert_eq!(snapshot.item_id, "item-0");
        assert!(snapshot.playing);
        assert!(!snapshot.buffering);
        assert!(!snapshot.background_pending);
        assert!(snapshot.error.is_none());
        assert!(snapshot.source.is_none());

        // Paused with a background stream and a live feed-more job.
        shell.playing = false;
        let active = MediaJob::new("item-0".to_owned());
        let active_cancel = Arc::clone(&active.cancel);
        runtime.jobs.active = Some(active);
        runtime.feed_more_active = true;
        runtime.update(&mut shell);
        let snapshot = shell.playback_ui().expect("placeholder snapshot");
        assert!(!snapshot.playing);
        assert!(snapshot.buffering);
        assert!(snapshot.background_pending);

        // A failed item reports its localized error and claims no background work.
        runtime.jobs.cancel_active();
        assert!(active_cancel.load(Ordering::Relaxed));
        runtime.feed_more_active = false;
        runtime.error = Some("Media unavailable: http:403".to_owned());
        runtime.update(&mut shell);
        let snapshot = shell.playback_ui().expect("placeholder snapshot");
        assert!(!snapshot.buffering);
        assert!(!snapshot.background_pending);
        assert_eq!(
            snapshot.error.as_deref(),
            Some("Media unavailable: http:403")
        );

        // Switching the active item cancels both the previous active stream
        // and a prefetch that targeted the newly active item.
        runtime.error = None;
        runtime.item_id = Some("item-1".to_owned());
        let previous = MediaJob::new("item-1".to_owned());
        let previous_cancel = Arc::clone(&previous.cancel);
        runtime.jobs.active = Some(previous);
        let duplicate = MediaJob::new("item-0".to_owned());
        let duplicate_cancel = Arc::clone(&duplicate.cancel);
        runtime.jobs.prefetch.push(duplicate);
        runtime.update(&mut shell);
        assert!(previous_cancel.load(Ordering::Relaxed));
        assert!(duplicate_cancel.load(Ordering::Relaxed));
        assert!(runtime.jobs.active.is_none());
        assert!(runtime.jobs.prefetch.is_empty());
        assert_eq!(runtime.item_id.as_deref(), Some("item-0"));
        let snapshot = shell.playback_ui().expect("placeholder snapshot");
        assert_eq!(snapshot.item_id, "item-0");
        assert!(!snapshot.buffering);
        assert!(!snapshot.background_pending);
    }

    #[cfg(feature = "window")]
    #[test]
    fn sync_prefetch_bounds_the_window_cancels_outside_it_and_never_retries() {
        let mut shell = Shell::new(feed_cards(10));
        shell.pager.jump_to(0);
        let urls: HashMap<String, String> = (0..10)
            .map(|index| {
                (
                    format!("item-{index}"),
                    format!("https://example.invalid/item-{index}.mp4"),
                )
            })
            .collect();
        let mut runtime = offline_runtime(true, urls);
        runtime.item_id = Some("item-0".to_owned());

        runtime.sync_prefetch(&shell);
        let mut ids: Vec<String> = runtime
            .jobs
            .prefetch
            .iter()
            .map(|job| job.item_id.clone())
            .collect();
        ids.sort();
        assert_eq!(ids, ["item-1", "item-2", "item-3", "item-4", "item-5"]);
        let flags: HashMap<String, Arc<AtomicBool>> = runtime
            .jobs
            .prefetch
            .iter()
            .map(|job| (job.item_id.clone(), Arc::clone(&job.cancel)))
            .collect();

        // Moving forward three items cancels everything that fell behind the
        // window while items still inside it keep their jobs.
        shell.pager.jump_to(3);
        runtime.item_id = Some("item-3".to_owned());
        runtime.sync_prefetch(&shell);
        let mut ids: Vec<String> = runtime
            .jobs
            .prefetch
            .iter()
            .map(|job| job.item_id.clone())
            .collect();
        ids.sort();
        assert_eq!(ids, ["item-4", "item-5", "item-6", "item-7", "item-8"]);
        for index in 1..=3 {
            assert!(
                flags[&format!("item-{index}")].load(Ordering::Relaxed),
                "item-{index} should have been cancelled"
            );
        }
        for index in 4..=5 {
            assert!(
                !flags[&format!("item-{index}")].load(Ordering::Relaxed),
                "item-{index} is still inside the window"
            );
        }

        // A failed prefetch and an already prefetched item are never restarted.
        runtime.jobs.prefetch.retain(|job| job.item_id != "item-6");
        runtime.jobs.failed.insert("item-6".to_owned());
        runtime.jobs.prefetch.retain(|job| job.item_id != "item-7");
        runtime.jobs.prefetched.insert("item-7".to_owned());
        runtime.sync_prefetch(&shell);
        let mut ids: Vec<String> = runtime
            .jobs
            .prefetch
            .iter()
            .map(|job| job.item_id.clone())
            .collect();
        ids.sort();
        assert_eq!(ids, ["item-4", "item-5", "item-8"]);

        // At the end of the feed the prefetch window is empty again and the
        // remaining jobs are cancelled.
        let remaining: Vec<Arc<AtomicBool>> = runtime
            .jobs
            .prefetch
            .iter()
            .map(|job| Arc::clone(&job.cancel))
            .collect();
        shell.pager.jump_to(9);
        runtime.item_id = Some("item-9".to_owned());
        runtime.sync_prefetch(&shell);
        assert!(runtime.jobs.prefetch.is_empty());
        assert!(remaining.iter().all(|flag| flag.load(Ordering::Relaxed)));
    }
}
